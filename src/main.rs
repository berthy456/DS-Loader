//! ds-bridge — a drop-in replacement for the CricutDevice plugin.
//!
//! Speaks Design Space's PBCommonBridge protocol on stdin/stdout (the same
//! [u32 len][AES-ECB(protobuf)] the real plugin uses) and presents the Maker to
//! DS, so the opaque CricutDevice binary — and its -55 kInvalidStartInteractionStatus
//! wall — is bypassed. The Maker side (BLE GATT via the driver) is wired in below;
//! this first milestone answers DS correctly so the machine shows up and connects.
//!
//! Env:
//!   MAKER_SERIAL  serial to advertise   (default Q050621I0555)
//!   MAKER_MAC     bluetooth mac         (default 80:4B:50:A8:12:3E)
//!   MAKER_NAME    bluetooth name        (default Maker-123E)
//!   MAKER_KEY     device key            (default = MAKER_NAME)
//!   MAKER_TYPE    deviceTypeEnum        (default 11 = Maker)

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use link::Transport as _;

mod crypto;
mod dsproto;
mod driver;
mod events;
mod frame;
mod job;
mod link;
mod opcode;
mod session;

use dsproto::*;

fn log(line: &str) {
    eprintln!("{}", line);
    let _ = std::io::stderr().flush();
}

fn wire_path() -> String {
    // HOME on macOS/Linux, USERPROFILE on Windows; temp as last resort.
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    format!("{}/.cricut-design-space/ds-bridge-wire.log", home)
}

fn wirelog(line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(wire_path()) {
        let _ = writeln!(f, "{}", line);
    }
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push_str(&format!("{:02x}", x));
    }
    s
}

/// The 703 path-data wrapper (field 22) nests the SVG inside a small binary
/// envelope whose layout varies with the fiducial-id varint size. The
/// pathData itself is a length-delimited 0x12 field of printable ASCII that
/// starts with the first moveto — locate it by content, not by exact wrapper
/// layout.
fn extract_svg(content: &[u8]) -> Option<&[u8]> {
    let mut i = 0;
    while i + 1 < content.len() {
        if content[i] == 0x12 {
            // varint length at i+1
            let mut l = 0usize;
            let mut s = 0;
            let mut j = i + 1;
            while j < content.len() {
                let c = content[j];
                j += 1;
                l |= ((c & 0x7f) as usize) << s;
                if c & 0x80 == 0 {
                    break;
                }
                s += 7;
            }
            if l > 10 && j + l <= content.len() && content[j] == b'M' {
                let body = &content[j..j + l];
                let printable = body
                    .iter()
                    .filter(|b| b.is_ascii_graphic() || **b == b' ')
                    .count();
                if printable * 100 / l > 99 {
                    return Some(body);
                }
            }
        }
        i += 1;
    }
    None
}

/// Parse an SVG path ("M x y L x y ... C x1 y1 x2 y2 x y ... Z", millimetres)
/// into machine job points. The Maker takes inches — same convention as
/// inkcut's wire.move_message (x/25.4, y/25.4, no axis flip). Cubics are
/// flattened to 8 line segments per curve (VECTOR_LINE only draws lines;
/// 8 segments is well below the blade resolution).
fn parse_svg_job(svg: &[u8], clamp: job::Clamp) -> job::Job {
    const MM: f32 = 25.4;
    let s = String::from_utf8_lossy(svg);
    let b: Vec<u8> = s.as_bytes().to_vec();
    let mut pts: Vec<job::Point> = Vec::new();
    let mut i = 0usize;
    let mut cur: (f32, f32) = (0.0, 0.0);
    let mut start: (f32, f32) = (0.0, 0.0);

    // Consume the next number at *i (skipping separators); None at end.
    fn next_num(b: &[u8], i: &mut usize) -> Option<f32> {
        while *i < b.len()
            && !matches!(b[*i], b'0'..=b'9' | b'.' | b'-' | b'+' | b'e' | b'E')
        {
            *i += 1;
        }
        let st = *i;
        while *i < b.len()
            && (b[*i].is_ascii_digit() || matches!(b[*i], b'.' | b'-' | b'+' | b'e' | b'E'))
        {
            *i += 1;
        }
        if *i == st {
            return None;
        }
        std::str::from_utf8(&b[st..*i]).ok()?.parse::<f32>().ok()
    }

    while i < b.len() {
        let c = b[i];
        if !matches!(c, b'M' | b'm' | b'L' | b'l' | b'C' | b'c' | b'Z' | b'z') {
            i += 1;
            continue;
        }
        i += 1;
        let rel = c.is_ascii_lowercase();
        match c.to_ascii_uppercase() {
            b'M' => {
                if let (Some(x), Some(y)) = (next_num(&b, &mut i), next_num(&b, &mut i)) {
                    let (x, y) = (x / MM, y / MM);
                    cur = if rel { (cur.0 + x, cur.1 + y) } else { (x, y) };
                    start = cur;
                    pts.push(job::Point { x: cur.0, y: cur.1, down: false });
                }
            }
            b'L' => {
                if let (Some(x), Some(y)) = (next_num(&b, &mut i), next_num(&b, &mut i)) {
                    let (x, y) = (x / MM, y / MM);
                    cur = if rel { (cur.0 + x, cur.1 + y) } else { (x, y) };
                    pts.push(job::Point { x: cur.0, y: cur.1, down: true });
                }
            }
            b'C' => {
                let mut v = [0f32; 6];
                let mut ok = true;
                for k in 0..6 {
                    match next_num(&b, &mut i) {
                        Some(x) => v[k] = x / MM,
                        None => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    let (p0, p1, p2, p3) =
                        (cur, (v[0], v[1]), (v[2], v[3]), (v[4], v[5]));
                    let end = if rel { (cur.0 + p3.0, cur.1 + p3.1) } else { p3 };
                    for k in 1..=8 {
                        let t = k as f32 / 8.0;
                        let u = 1.0 - t;
                        let x = u * u * u * p0.0 + 3.0 * u * u * t * p1.0
                            + 3.0 * u * t * t * p2.0 + t * t * t * end.0;
                        let y = u * u * u * p0.1 + 3.0 * u * u * t * p1.1
                            + 3.0 * u * t * t * p2.1 + t * t * t * end.1;
                        pts.push(job::Point { x, y, down: true });
                    }
                    cur = end;
                }
            }
            b'Z' => {
                pts.push(job::Point { x: start.0, y: start.1, down: true });
                cur = start;
            }
            _ => {}
        }
    }
    job::Job { clamp, pressure: 120, points: pts }
}

struct Identity {
    serial: String,
    mac: String,
    name: String,
    key: String,
    type_enum: i32,
}

impl Identity {
    fn from_env() -> Identity {
        let name = std::env::var("MAKER_NAME").unwrap_or_else(|_| "Maker-123E".to_string());
        Identity {
            serial: std::env::var("MAKER_SERIAL")
                .unwrap_or_else(|_| "Q050621I0555".to_string()),
            mac: std::env::var("MAKER_MAC")
                .unwrap_or_else(|_| "80:4B:50:A8:12:3E".to_string()),
            name,
            key: std::env::var("MAKER_KEY").unwrap_or_else(|_| {
                std::env::var("MAKER_NAME").unwrap_or_else(|_| "Maker-123E".to_string())
            }),
            type_enum: std::env::var("MAKER_TYPE")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(11),
        }
    }
    fn device(&self) -> Vec<u8> {
        maker_device(&self.serial, &self.mac, &self.name, &self.key, self.type_enum)
    }
}

fn send(stdout: &mut impl Write, pb: &[u8]) {
    let frame = response_frame(pb);
    wirelog(&format!("TX {} {}", frame.len(), hex(&frame)));
    if stdout.write_all(&frame).is_err() {
        log("ds-bridge: stdout write failed");
    }
    let _ = stdout.flush();
}

/// status + deviceList=[device]  ->  DEVICES_CONNECTED for the app.
fn respond_devices(stdout: &mut impl Write, id: &Identity, status: i32, ma: Option<i32>, h: Option<i64>) {
    let mut pb = Vec::new();
    put_status(&mut pb, status);
    put_len(&mut pb, F_DEVICE_LIST, &id.device());
    put_str(&mut pb, F_PLUGIN_VERSION, "ds-bridge 0.1");
    if let Some(ma) = ma {
        put_method_action(&mut pb, ma);
    }
    if let Some(h) = h {
        put_handle(&mut pb, h);
    }
    send(stdout, &pb);
}

/// status + device  ->  DEVICE_OPEN_SUCCESS for the app.
fn respond_open_success(stdout: &mut impl Write, id: &Identity, ma: Option<i32>, h: Option<i64>) {
    let mut pb = Vec::new();
    put_status(&mut pb, RI_DEVICE_OPEN_SUCCESS);
    put_len(&mut pb, F_DEVICE, &id.device());
    put_str(&mut pb, F_PLUGIN_VERSION, "ds-bridge 0.1");
    if let Some(ma) = ma {
        put_method_action(&mut pb, ma);
    }
    if let Some(h) = h {
        put_handle(&mut pb, h);
    }
    send(stdout, &pb);
}

fn respond_status_only(stdout: &mut impl Write, status: i32, ma: Option<i32>, h: Option<i64>) {
    let mut pb = Vec::new();
    put_status(&mut pb, status);
    if let Some(ma) = ma {
        put_method_action(&mut pb, ma);
    }
    if let Some(h) = h {
        put_handle(&mut pb, h);
    }
    send(stdout, &pb);
}

/// Machine-side mat events the real bridge pushes after open: the set step
/// spins on "Chargement des outils et du matériau" until matLoaded.
fn push_mat_events(stdout: &mut impl Write, h: Option<i64>) {
    respond_status_only(stdout, RI_WAIT_ON_MAT_LOAD, None, h);
    std::thread::sleep(std::time::Duration::from_millis(500));
    respond_status_only(stdout, RI_MAT_LOADED, None, h);
}

/// Drive the simulated machine through the mat-cut interaction:
/// 133 (material) -> 135 (tool array) -> 110/111 (mat) -> 115 (wait GO)
/// -> 117 + 701/704/705 + 710 progress + 727 (cut).
/// REACTIVE: the flow waits for the app's answers (134 material, 136 tool
/// info, 719 load press, 720 GO press) before advancing; the timeouts are
/// only a fallback so an unattended run still completes.
///
/// One long-lived thread per device: it loops forever, waiting on `arm`.
/// `flow_active` = thread alive (set once, never cleared); `flow_idle` =
/// the thread is between cycles (waiting on arm). The main loop uses
/// flow_idle to decide whether an app message (134/ma37) can wake the
/// flow — a cycle already in progress consumes the message itself.
fn spawn_interaction_flow(
    out: Arc<Mutex<std::io::Stdout>>,
    h: Option<i64>,
    mat_selected: Arc<AtomicBool>,
    tool_info: Arc<AtomicBool>,
    load_pressed: Arc<AtomicBool>,
    cut_started: Arc<AtomicBool>,
    flow_active: Arc<AtomicBool>,
    flow_idle: Arc<AtomicBool>,
    arm: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        flow_active.store(true, Ordering::SeqCst);
        let sleep = |ms: u64| std::thread::sleep(std::time::Duration::from_millis(ms));
        let push = |st: i32| {
            let mut o = out.lock().unwrap();
            respond_status_only(&mut *o, st, None, h);
        };
        let wait_for = |flag: &AtomicBool, secs: u64| -> bool {
            for _ in 0..secs {
                if flag.load(Ordering::SeqCst) {
                    return true;
                }
                sleep(1000);
            }
            false
        };
        // Cycles are user-driven: the machine idles between cuts and only
        // starts a cycle when the app opens the device again (user pressing
        // Make It -> ma40), or when a 134 arrives with no flow running.
        // The 133 push arms the app's _selectMaterial callback
        // (waitingOnMaterial interaction callback), so every cycle re-arms it.
        loop {
            flow_idle.store(true, Ordering::SeqCst);
            while !arm.swap(false, Ordering::SeqCst) {
                sleep(250);
            }
            flow_idle.store(false, Ordering::SeqCst);
            log("cycle: pushing 133");
            push(RI_WAITING_ON_MATERIAL); // 133
            // The user picks the material in the dialog; the app answers 134.
            // Long wait — this is where a live user spends their time. Re-push
            // 133 early and every 30s: the app only arms its _selectMaterial
            // callback while the interaction is live, and the interaction may
            // start a moment after this push.
            let mut got_mat = false;
            for t in 0..300u32 {
                if mat_selected.load(Ordering::SeqCst) {
                    got_mat = true;
                    break;
                }
                if t == 5 || t % 30 == 29 {
                    push(RI_WAITING_ON_MATERIAL);
                }
                sleep(1000);
            }
            log(&format!("sim: material step done (134 received: {})", got_mat));
            if !got_mat {
                // Nobody picked a material: go idle instead of cutting alone.
                log("sim: idle — no material selected, waiting for next Make It");
                continue;
            }
            mat_selected.store(false, Ordering::SeqCst);
            push(RI_SEND_TOOL_ARRAY); // 135
            wait_for(&tool_info, 90); // app answers 136 on its own
            tool_info.store(false, Ordering::SeqCst);
            push(RI_WAIT_ON_MAT_LOAD); // 110
            // The user presses the (virtual) LOAD button -> app sends 719.
            let got_load = wait_for(&load_pressed, 45);
            log(&format!("sim: load step done (719 received: {})", got_load));
            load_pressed.store(false, Ordering::SeqCst);
            sleep(500);
            push(RI_MAT_LOADED); // 111
            sleep(500);
            push(RI_WAIT_ON_GO); // 115 -> WAITING_ON_GO UI (flashing GO button)
            // The user presses GO -> app sends 720 (main loop starts the cut
            // immediately); otherwise auto-cut after the fallback window.
            let mut cut = false;
            for _ in 0..60 {
                if cut_started.load(Ordering::SeqCst) {
                    cut = true;
                    break;
                }
                sleep(1000);
            }
            if !cut {
                run_cut_sequence(&out, h, &cut_started);
            }
            cut_started.store(false, Ordering::SeqCst);
            sleep(2000);
            push(RI_WAIT_ON_MAT_UNLOAD); // 113 -> WAITING_ON_UNLOAD UI
            sleep(3000);
            push(RI_MAT_UNLOADED); // 112 -> MAT_UNLOADED, cut done
            log("sim: cut sequence done (727+113+112); idle until next Make It");
            arm.store(false, Ordering::SeqCst);
            sleep(1000);
        }
    });
}

/// Simulated cut: GO -> path data request -> processing -> progress -> done.
fn run_cut_sequence(out: &Arc<Mutex<std::io::Stdout>>, h: Option<i64>, started: &AtomicBool) {
    if started.swap(true, Ordering::SeqCst) {
        return;
    }
    log("sim: cut sequence start");
    let sleep = |ms: u64| std::thread::sleep(std::time::Duration::from_millis(ms));
    let push = |st: i32| {
        let mut o = out.lock().unwrap();
        respond_status_only(&mut *o, st, None, h);
    };
    push(RI_GO_PRESSED); // 117 -> GO_PRESSED
    sleep(800);
    push(RI_MATCUT_NEED_PATH_DATA); // 701 -> app uploads path data (captured)
    sleep(4000);
    push(RI_MATCUT_PROCESSING_PATH_DATA); // 704
    sleep(400);
    push(RI_MATCUT_PROCESSING_PATH_DATA_COMPLETE); // 705
    for (i, (pct, pass)) in [(10.0f64, 1i32), (55.0, 1), (90.0, 1)]
        .into_iter()
        .enumerate()
    {
        sleep(1500);
        let elapsed = 5.0 + 15.0 * i as f64;
        let mut pb = Vec::new();
        put_status(&mut pb, RI_MATCUT_SET_PROGRESS);
        put_progress(&mut pb, pct, pass, 1, 1, 60.0 - elapsed, elapsed);
        if let Some(h) = h {
            put_handle(&mut pb, h);
        }
        let mut o = out.lock().unwrap();
        send(&mut *o, &pb);
    }
    sleep(1000);
    push(RI_MATCUT_COMPLETE_SUCCESS); // 727 -> CUT_COMPLETE_SUCCESS
    // The machine now unloads the mat: wait-on-unload, then unloaded. Without
    // these the app stays on the last progress percent ("stuck at 90%").
    sleep(2000);
    push(RI_WAIT_ON_MAT_UNLOAD); // 113 -> WAITING_ON_UNLOAD UI
    sleep(3000);
    push(RI_MAT_UNLOADED); // 112 -> MAT_UNLOADED, cut done
    log("sim: cut sequence done (727+113+112)");
}

fn arg_after(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

/// Real-machine mode: the machine's classic MAC and the RFCOMM shim binary.
/// Enabled by `CRICUT_MAKER_ADDR` or by the existence of
/// `~/.cricut-design-space/real-maker` (file contents = MAC, or empty for the
/// identity default). The shim must exist (MAKER_SHIM or next to the exe).
#[derive(Clone)]
struct RealCfg {
    addr: String,
    shim: String,
}

impl RealCfg {
    fn detect() -> Option<RealCfg> {
        let (enabled, addr_opt) = if let Ok(a) = std::env::var("CRICUT_MAKER_ADDR") {
            (true, Some(a))
        } else {
            let home = std::env::var("HOME").ok()?;
            let p = std::path::Path::new(&home).join(".cricut-design-space/real-maker");
            match std::fs::read_to_string(&p) {
                Ok(s) => (true, Some(s.trim().to_string())),
                Err(_) => (false, None),
            }
        };
        if !enabled {
            return None;
        }
        let addr = match addr_opt {
            Some(a) if !a.is_empty() => a,
            _ => {
                std::env::var("MAKER_MAC")
                    .unwrap_or_else(|_| "80:4B:50:A8:12:3E".to_string())
            }
        };
        let shim = std::env::var("MAKER_SHIM").ok().or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("maker-rfcomm-shim").to_string_lossy().into_owned()))
        })?;
        if !std::path::Path::new(&shim).exists() {
            log(&format!("real mode: shim not found at {} — disabled", shim));
            return None;
        }
        Some(RealCfg { addr, shim })
    }
}

/// Connect to the machine through the shim: spawn, wait for the RFCOMM
/// channel, run the encrypted handshake. None = not usable.
fn machine_connect(cfg: &RealCfg) -> Option<driver::Runner> {
    let mut transport = link::BleTransport {
        program: cfg.shim.clone(),
        args: vec![
            "--addr".to_string(),
            cfg.addr.clone(),
            "--channel".to_string(),
            "5".to_string(),
        ],
    };
    let conn = match transport.open() {
        Ok(c) => c,
        Err(e) => {
            log(&format!("machine: cannot start shim: {}", e));
            return None;
        }
    };
    // The shim needs a few seconds to bring the device up and open the
    // channel; earlier writes just queue in the pipe.
    std::thread::sleep(Duration::from_secs(6));
    let mut on_event = |ev: events::Event| log(&format!("machine: {}", ev.to_json()));
    match driver::Runner::connect(conn, &mut on_event) {
        Ok(r) => {
            log("machine: session established");
            Some(r)
        }
        Err(e) => {
            log(&format!("machine: handshake failed: {}", e));
            None
        }
    }
}

/// Classify a machine status reply: bytes are
/// [60][mode][ready][0..][err]. Parent README: `68 00` no mat / not ready ·
/// `68 11` mat loaded, READY · `0a/8a/2a` drawing. `68 01` is undocumented:
/// the mat-present bit (0x01) is set but the ready bit (0x10) is clear — the
/// mat is DETECTED but NOT REGISTERED, and LOAD NAKs until it is (physically:
/// reseat the mat or press the machine's LOAD button). The last byte is the
/// latched error code (0x35 = 53 = XYMOTION_FAILED_X_ERROR_LIM).
fn status_kind(reply: &[u8]) -> String {
    if reply.len() < 9 {
        return "short".to_string();
    }
    let err = reply[8];
    if err != 0 {
        return format!("err{}", err);
    }
    match (reply[1], reply[2]) {
        (0x68, 0x00) => "no-mat".to_string(),
        (0x68, 0x01) => "mat-not-ready".to_string(),
        (0x68, 0x11) => "ready".to_string(),
        (0x0a, _) | (0x8a, _) | (0x2a, _) => "drawing".to_string(),
        (m, r) => format!("mode{:02x}/{:02x}", m, r),
    }
}

/// 154 riMachineReportingNonSuccessNotification carrying bridgeError = -45
/// (kCriticalError). The app's MessageConvertHelper turns it into a
/// CRITICAL_ERROR message (isCriticalBridgeError: bridgeError < 1) — the
/// honest failure signal the flow pushes when the machine drops the job
/// instead of the false CUT_COMPLETE_SUCCESS. `machine_error` (the latched
/// status code, e.g. 58 = mat not detected) goes in reportedBridgeError so
/// the error carries the machine's code when there is one.
fn respond_critical(stdout: &mut impl Write, machine_error: Option<i32>, h: Option<i64>) {
    let mut pb = Vec::new();
    put_status(&mut pb, RI_MACHINE_REPORTING_NON_SUCCESS); // 154
    put_tag(&mut pb, F_BRIDGE_ERROR);
    put_varint_i64(&mut pb, BRIDGE_ERROR_CRITICAL);
    if let Some(e) = machine_error {
        put_tag(&mut pb, F_REPORTED_BRIDGE_ERROR);
        put_varint_i64(&mut pb, e as i64);
    }
    if let Some(h) = h {
        put_handle(&mut pb, h);
    }
    send(stdout, &pb);
}

/// The latched machine error code from the current status reply, if any.
fn latched_error_code(r: &mut driver::Runner) -> Option<i32> {
    let reply = r.status(&mut |ev: events::Event| log_event(&ev))?;
    if reply.len() < 9 || reply[8] == 0 {
        None
    } else {
        Some(reply[8] as i32)
    }
}

fn log_event(ev: &events::Event) {
    let line = match ev {
        events::Event::Done => "done".to_string(),
        events::Event::Error(e) => format!("error {}", e),
        other => other.to_json().to_string(),
    };
    log(&format!("machine: {}", line));
}

/// Standalone verification against the real machine: connect through the
/// RFCOMM shim, run the encrypted handshake, poll status/interface/position,
/// then stream a small test job and log everything the machine reports.
/// Exits with the result code; no app-protocol traffic involved.
fn machine_test(shim: &str, mac: &str, channel: u16, probe: Option<&str>) -> i32 {
    log(&format!("machine test: shim={} addr={} ch={}", shim, mac, channel));
    let mut transport = link::BleTransport {
        program: shim.to_string(),
        args: vec![
            "--addr".to_string(),
            mac.to_string(),
            "--channel".to_string(),
            channel.to_string(),
        ],
    };
    let conn = match transport.open() {
        Ok(c) => c,
        Err(e) => {
            log(&format!("machine test: cannot start shim: {}", e));
            return 2;
        }
    };
    // The shim needs a few seconds to bring the device up and open the
    // RFCOMM channel (the machine sleeps and reconnects slowly); writes made
    // before that just queue in the pipe.
    log("machine test: shim spawned, waiting 6s for the RFCOMM channel");
    std::thread::sleep(Duration::from_secs(6));

    let mut on_event = |ev: events::Event| {
        let line = match &ev {
            events::Event::Done => "done".to_string(),
            events::Event::Error(e) => format!("error {}", e),
            other => other.to_json().to_string(),
        };
        log(&format!("MACHINE: {}", line));
    };

    let mut runner = match driver::Runner::connect(conn, &mut on_event) {
        Ok(r) => r,
        Err(e) => {
            log(&format!("machine test: handshake failed: {}", e));
            return 3;
        }
    };
    log("machine test: session established");

    // Probe mode: send comma-separated hex frames in this session, logging
    // each reply. Slow replies surface on the NEXT request's drain, so
    // interleaving status frames is informative.
    if let Some(spec) = probe {
        for frame_hex in spec.split(',') {
            // "~<ms>" tokens pause the probe (retry pacing).
            if let Some(ms) = frame_hex.strip_prefix('~') {
                let d = ms.trim().parse::<u64>().unwrap_or(500);
                std::thread::sleep(Duration::from_millis(d));
                continue;
            }
            let body: Vec<u8> = frame_hex
                .split_whitespace()
                .filter_map(|w| u8::from_str_radix(w, 16).ok())
                .collect();
            if body.is_empty() {
                continue;
            }
            log(&format!("probe >> {}", hex(&body)));
            match runner.request(&body, &mut on_event) {
                Some(reply) => log(&format!("probe << {} ({} B)", hex(&reply), reply.len())),
                None => log("probe << NO REPLY (3s)"),
            }
        }
        log("machine test: probe done");
        return 0;
    }

    for i in 1..=3 {
        match runner.status(&mut on_event) {
            Some(reply) => log(&format!(
                "machine test: status[{}] {} bytes: {}",
                i,
                reply.len(),
                hex(&reply)
            )),
            None => log(&format!("machine test: status[{}] no reply", i)),
        }
        if let Some((l, b)) = runner.interface(&mut on_event) {
            log(&format!("machine test: interface lights=0x{:02x} buttons=0x{:02x}", l, b));
        }
        if let Some((x, y)) = runner.position(&mut on_event) {
            log(&format!("machine test: position {:.2},{:.2} in", x, y));
        }
        std::thread::sleep(Duration::from_secs(2));
    }

    // A 1-inch square starting at (1, 1) inch — parse_svg_job takes mm.
    let job = parse_svg_job(
        b"M 25.4 25.4 L 50.8 25.4 L 50.8 50.8 L 25.4 50.8 Z",
        job::Clamp::Blade,
    );
    log(&format!(
        "machine test: streaming {}-point test job",
        job.points.len()
    ));
    match runner.run(&job, &mut on_event) {
        Ok(()) => log("machine test: job streamed, waiting for the machine"),
        Err(e) => {
            log(&format!("machine test: job failed: {}", e));
            return 4;
        }
    }
    // Give the machine time to cut; polling also drains unsolicited frames
    // (progress, state changes) the machine emits meanwhile.
    for _ in 0..10 {
        let _ = runner.status(&mut on_event);
        std::thread::sleep(Duration::from_secs(2));
    }
    log("machine test: finished");
    0
}

fn wait_flag(f: &AtomicBool, secs: u64) -> bool {
    for _ in 0..secs {
        if f.load(Ordering::SeqCst) {
            return true;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    false
}

/// Sim fallback cycle for when the machine is unavailable or not ready:
/// the validated sim behavior (110/719 -> 111 -> 115/720 -> sim cut ->
/// 113/112). Mirrors spawn_interaction_flow's cycle body.
fn sim_fallback_cycle(
    out: &Arc<Mutex<std::io::Stdout>>,
    h: Option<i64>,
    load_pressed: &AtomicBool,
    cut_started: &AtomicBool,
) {
    let sleep = |ms: u64| std::thread::sleep(Duration::from_millis(ms));
    let push = |st: i32| {
        let mut o = out.lock().unwrap();
        respond_status_only(&mut *o, st, None, h);
    };
    push(RI_WAIT_ON_MAT_LOAD); // 110
    wait_flag(load_pressed, 45);
    load_pressed.store(false, Ordering::SeqCst);
    sleep(500);
    push(RI_MAT_LOADED); // 111
    sleep(500);
    push(RI_WAIT_ON_GO); // 115
    wait_flag(cut_started, 60);
    cut_started.store(false, Ordering::SeqCst);
    run_cut_sequence(out, h, cut_started);
    sleep(2000);
    push(RI_WAIT_ON_MAT_UNLOAD); // 113
    sleep(3000);
    push(RI_MAT_UNLOADED); // 112
}

/// Machine-driven interaction flow — the drop-in replacement for
/// spawn_interaction_flow when real-machine mode is on. The app-side steps
/// (133/134/135/136) are identical to the sim flow; the machine then provides
/// the mat (110->111 via status — only 68 11, a REGISTERED mat, counts) and GO
/// (115->117 via the button latch) events, and the cut streams to the machine
/// from the 703 job. When the machine is down or latched in an error, a cycle
/// degrades to the validated sim behavior (sim_fallback_cycle); when the mat
/// never registers or the machine drops the job, the failure is reported
/// honestly (154 critical error + 113/112) instead of a false 727 success.
#[allow(clippy::too_many_arguments)]
fn spawn_machine_flow(
    out: Arc<Mutex<std::io::Stdout>>,
    h: Option<i64>,
    mat_selected: Arc<AtomicBool>,
    tool_info: Arc<AtomicBool>,
    load_pressed: Arc<AtomicBool>,
    cut_started: Arc<AtomicBool>,
    flow_active: Arc<AtomicBool>,
    flow_idle: Arc<AtomicBool>,
    arm: Arc<AtomicBool>,
    cfg: RealCfg,
    pending_job: Arc<Mutex<Option<job::Job>>>,
) {
    std::thread::spawn(move || {
        flow_active.store(true, Ordering::SeqCst);
        let sleep = |ms: u64| std::thread::sleep(Duration::from_millis(ms));
        let push = |st: i32| {
            let mut o = out.lock().unwrap();
            respond_status_only(&mut *o, st, None, h);
        };
        let push_critical = |machine_error: Option<i32>| {
            let mut o = out.lock().unwrap();
            respond_critical(&mut *o, machine_error, h);
        };
        let mut runner: Option<driver::Runner> = None;
        // Cycles are user-driven, exactly like the sim flow.
        loop {
            flow_idle.store(true, Ordering::SeqCst);
            while !arm.swap(false, Ordering::SeqCst) {
                sleep(250);
            }
            flow_idle.store(false, Ordering::SeqCst);
            *pending_job.lock().unwrap() = None;

            // --- ensure the machine session early: the ~7s connect overlaps
            // the user's material choice, and the machine state is logged at
            // device-open time. Readiness is re-checked before the cut.
            // The runner is only kept between cycles while its transport is
            // alive: a power-cycled machine kills the shim and the kept runner
            // then stops replying, so probe it and reconnect when dead. A dead
            // transport answers None within milliseconds, so the probe is cheap
            // and the reconnect is what the user expects after a reset. ---
            for attempt in 1..=3u32 {
                if runner.is_none() {
                    runner = machine_connect(&cfg);
                }
                let mut kind: Option<String> = None;
                if let Some(r) = runner.as_mut() {
                    kind = r
                        .status(&mut |ev: events::Event| log_event(&ev))
                        .map(|x| status_kind(&x));
                }
                if let Some(k) = kind {
                    // Report the machine state at open time: the monitoring
                    // hook — it says immediately whether the machine is ready,
                    // has a mat, or is latched in an error (e.g. err53).
                    log(&format!("machine-flow: machine state at open: {}", k));
                    break;
                }
                log(&format!(
                    "machine-flow: machine not replying — reconnect (attempt {}/3)",
                    attempt
                ));
                runner = None;
                sleep(2500);
            }

            // --- material + tool steps: identical to the sim flow ---
            log("machine-flow: pushing 133");
            push(RI_WAITING_ON_MATERIAL); // 133
            let mut got_mat = false;
            for t in 0..300u32 {
                if mat_selected.load(Ordering::SeqCst) {
                    got_mat = true;
                    break;
                }
                if t == 5 || t % 30 == 29 {
                    push(RI_WAITING_ON_MATERIAL);
                }
                sleep(1000);
            }
            log(&format!(
                "machine-flow: material step done (134 received: {})",
                got_mat
            ));
            if !got_mat {
                log("machine-flow: idle — no material selected, waiting for next Make It");
                continue;
            }
            mat_selected.store(false, Ordering::SeqCst);
            push(RI_SEND_TOOL_ARRAY); // 135
            wait_flag(&tool_info, 90);
            tool_info.store(false, Ordering::SeqCst);

            let machine_usable = match runner.as_mut() {
                Some(r) => {
                    let kind = r
                        .status(&mut |ev: events::Event| log_event(&ev))
                        .map(|x| status_kind(&x))
                        .unwrap_or_else(|| "no-reply".to_string());
                    log(&format!("machine-flow: machine state {}", kind));
                    // Any live mode-68 state lets the cycle proceed: the mat
                    // step (110) waits for registration (68 11) and fails the
                    // cycle honestly if it never arrives. Only a dead
                    // transport, a latched error, or an unknown mode degrades
                    // to the sim cycle.
                    kind == "ready"
                        || kind == "drawing"
                        || kind == "mat-not-ready"
                        || kind == "no-mat"
                }
                None => false,
            };
            if !machine_usable {
                log("machine-flow: machine not ready — sim cycle");
                sim_fallback_cycle(&out, h, &load_pressed, &cut_started);
                log("machine-flow: sim cycle done; idle until next Make It");
                arm.store(false, Ordering::SeqCst);
                sleep(1000);
                continue;
            }
            let r = runner.as_mut().unwrap();

            // --- mat load: the machine's status is the sensor. Only 68 11
            // (mat REGISTERED) counts as ready: 68 01 means the mat is
            // detected but not registered — LOAD NAKs until the user reseats
            // the mat or presses the machine's LOAD button. ---
            push(RI_WAIT_ON_MAT_LOAD); // 110
            let mut mat_ready = false;
            let mut last_kind = String::from("no-reply");
            for i in 0..120 {
                if let Some(reply) = r.status(&mut |ev: events::Event| log_event(&ev)) {
                    let k = status_kind(&reply);
                    if k == "ready" {
                        mat_ready = true;
                        break;
                    }
                    if k != last_kind {
                        log(&format!("machine-flow: mat step: {}", k));
                        last_kind = k;
                    }
                }
                if i == 59 {
                    log("machine-flow: still waiting for the mat to register (60s)");
                }
                sleep(1000);
            }
            if !mat_ready {
                // The mat never registered: report the failure honestly
                // (154 critical error, not a false 727), then return the
                // interaction to idle. Physical action required: reseat the
                // mat or press the machine's LOAD button, then Make It again.
                log(&format!(
                    "machine-flow: mat never registered (last state: {}) — reporting 154; reseat the mat or press the machine LOAD button",
                    last_kind
                ));
                push_critical(latched_error_code(r));
                sleep(2000);
                push(RI_WAIT_ON_MAT_UNLOAD); // 113
                sleep(3000);
                push(RI_MAT_UNLOADED); // 112
                log("machine-flow: mat failure reported; idle until next Make It");
                arm.store(false, Ordering::SeqCst);
                sleep(1000);
                continue;
            }
            sleep(500);
            push(RI_MAT_LOADED); // 111
            sleep(500);

            // --- GO: the physical button latch, or the app's 720 ---
            push(RI_WAIT_ON_GO); // 115
            let _ = r.request(&[opcode::CLEAR_BUTTONS, 0x0f], &mut |ev: events::Event| log_event(&ev));
            let mut go = false;
            for _ in 0..120 {
                if cut_started.load(Ordering::SeqCst) {
                    go = true;
                    break;
                }
                if let Some((_, buttons)) = r.interface(&mut |ev: events::Event| log_event(&ev)) {
                    if buttons & opcode::BUTTON_GO != 0 {
                        let _ = r.request(&[opcode::CLEAR_BUTTONS, 0x0f], &mut |ev: events::Event| log_event(&ev));
                        go = true;
                        break;
                    }
                }
                sleep(1000);
            }
            cut_started.store(false, Ordering::SeqCst);
            log(&format!("machine-flow: GO detected: {}", go));

            // --- cut ---
            push(RI_GO_PRESSED); // 117
            push(RI_MATCUT_NEED_PATH_DATA); // 701 — the app uploads the 703 job
            let job = {
                let mut j = None;
                for _ in 0..60 {
                    if let Some(x) = pending_job.lock().unwrap().take() {
                        j = Some(x);
                        break;
                    }
                    sleep(1000);
                }
                j
            };
            push(RI_MATCUT_PROCESSING_PATH_DATA); // 704
            let mut streamed = false;
            let mut failure: Option<String> = None;
            if let Some(j) = &job {
                log(&format!(
                    "machine-flow: streaming {}-point job",
                    j.points.len()
                ));
                match r.run(j, &mut |ev: events::Event| log_event(&ev)) {
                    Ok(()) => {
                        streamed = true;
                        log("machine-flow: job streamed to the machine");
                    }
                    Err(e) => {
                        log(&format!("machine-flow: job stream failed: {}", e));
                        failure = Some(e);
                    }
                }
            } else {
                log("machine-flow: no job received — nothing to stream");
                failure = Some("no job received".to_string());
            }
            push(RI_MATCUT_PROCESSING_PATH_DATA_COMPLETE); // 705

            if let Some(msg) = failure {
                // The machine dropped the job (or it never arrived): report
                // the failure — 154 critical error instead of the false 727 —
                // then return the interaction to idle via the unload steps.
                let code = latched_error_code(r);
                log(&format!(
                    "machine-flow: cut failed ({:?}, latched err {:?}) — reporting 154",
                    msg, code
                ));
                push_critical(code);
                sleep(2000);
                push(RI_WAIT_ON_MAT_UNLOAD); // 113
                sleep(3000);
                push(RI_MAT_UNLOADED); // 112
                log("machine-flow: failed cut reported; idle until next Make It");
                arm.store(false, Ordering::SeqCst);
                sleep(1000);
                continue;
            }

            // --- progress while the machine draws ---
            if streamed {
                let mut elapsed = 5.0f64;
                for i in 0..36 {
                    sleep(5000);
                    elapsed += 5.0;
                    let kind = r
                        .status(&mut |ev: events::Event| log_event(&ev))
                        .map(|x| status_kind(&x))
                        .unwrap_or_default();
                    let pct = (10.0 + 26.0 * i as f64).min(90.0);
                    let mut pb = Vec::new();
                    put_status(&mut pb, RI_MATCUT_SET_PROGRESS);
                    put_progress(&mut pb, pct, 1, 1, 1, 60.0 - elapsed, elapsed);
                    if let Some(h) = h {
                        put_handle(&mut pb, h);
                    }
                    let mut o = out.lock().unwrap();
                    send(&mut *o, &pb);
                    drop(o);
                    if (kind == "ready" || kind == "no-mat" || kind == "mat-not-ready") && i > 2 {
                        log("machine-flow: machine back to idle");
                        break;
                    }
                    if i % 6 == 5 {
                        log(&format!("machine-flow: cutting... status {}", kind));
                    }
                }
            }
            push(RI_MATCUT_COMPLETE_SUCCESS); // 727
            sleep(2000);
            push(RI_WAIT_ON_MAT_UNLOAD); // 113
            sleep(3000);
            push(RI_MAT_UNLOADED); // 112
            log("machine-flow: cut sequence done; idle until next Make It");
            arm.store(false, Ordering::SeqCst);
            sleep(1000);
        }
    });
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--machine-test") {
        let probe = Identity::from_env();
        let mac = arg_after(&args, "--machine-addr").unwrap_or_else(|| probe.mac.clone());
        let channel: u16 = arg_after(&args, "--machine-channel")
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);
        let shim = arg_after(&args, "--shim")
            .or_else(|| std::env::var("MAKER_SHIM").ok())
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| {
                        p.parent().map(|d| {
                            d.join("maker-rfcomm-shim")
                                .to_string_lossy()
                                .into_owned()
                        })
                    })
                    .unwrap_or_else(|| "maker-rfcomm-shim".to_string())
            });
        let probe = arg_after(&args, "--probe");
        std::process::exit(machine_test(&shim, &mac, channel, probe.as_deref()));
    }

    let id = Identity::from_env();
    log(&format!(
        "ds-bridge up: serial={} mac={} name={} type={}",
        id.serial, id.mac, id.name, id.type_enum
    ));

    let mut stdin = std::io::stdin();
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    // fresh capture for this run
    let _ = std::fs::File::create(wire_path());
    wirelog(&format!("=== ds-bridge start pid={} serial={}", std::process::id(), id.serial));

    let mat_selected = Arc::new(AtomicBool::new(false));
    let tool_info = Arc::new(AtomicBool::new(false));
    let load_pressed = Arc::new(AtomicBool::new(false));
    let cut_started = Arc::new(AtomicBool::new(false));
    let flow_active = Arc::new(AtomicBool::new(false));
    // idle = the (long-lived) flow thread is waiting between cycles; the flow
    // thread owns this flag. Starts true: the re-arm paths are additionally
    // gated on device_opened, which is only set once a flow thread exists.
    let flow_idle = Arc::new(AtomicBool::new(true));
    let arm = Arc::new(AtomicBool::new(false));
    let mut device_opened = false;
    // Clamp selection from the 136 job frame (tool name contains "blade").
    let mut blade_tool = true;
    let mut last_handle: Option<i64> = None;

    // Real-machine mode (opt-in): CRICUT_MAKER_ADDR or the existence of
    // ~/.cricut-design-space/real-maker. When enabled, device opens spawn
    // the machine-driven flow instead of the sim one.
    let real_cfg = RealCfg::detect();
    if let Some(c) = &real_cfg {
        log(&format!("real mode enabled: addr={} shim={}", c.addr, c.shim));
    }
    let pending_job: Arc<Mutex<Option<job::Job>>> = Arc::new(Mutex::new(None));

    loop {
        let n = match stdin.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&chunk[..n]);
        for payload in take_frames(&mut buf) {
            wirelog(&format!("RX {} {}", payload.len(), hex(&payload)));
            let plain = crypto::ecb_decrypt(&DS_KEY, &payload);
            if let Some(p) = &plain {
                wirelog(&format!("RX-PT {} {}", p.len(), hex(p)));
            }
            let ma = plain.as_ref().and_then(|p| parse_method_action(p));
            let handle = plain.as_ref().and_then(|p| parse_handle(p));
            if handle.is_some() {
                last_handle = handle;
            }

            // App -> bridge interaction messages carry a status field (6).
            if let Some(st) = plain.as_ref().and_then(|p| find_varint_field(p, 6)) {
                let st = st as i32;
                log(&format!(
                    "app interaction status {} (ma={:?}, {} bytes)",
                    st, ma, payload.len()
                ));
                if st == RI_MATERIAL_SELECTED {
                    mat_selected.store(true, Ordering::SeqCst);
                    // The app selected a material while the machine idles
                    // between cycles (e.g. it answered 134 after a navigation
                    // without a fresh device open): wake the idle flow so the
                    // cycle advances (133 re-arm, then straight on to 135 —
                    // mat_selected is kept true so the material step exits at
                    // once) instead of the cut page spinning forever. A cycle
                    // already in progress consumes the flag itself.
                    if device_opened && flow_idle.load(Ordering::SeqCst) {
                        log("134 re-arm (idle): waking interaction flow");
                        tool_info.store(false, Ordering::SeqCst);
                        load_pressed.store(false, Ordering::SeqCst);
                        cut_started.store(false, Ordering::SeqCst);
                        arm.store(true, Ordering::SeqCst);
                    }
                }
                if st == RI_TOOL_INFO_RECEIVED {
                    tool_info.store(true, Ordering::SeqCst);
                    // Pick the clamp from the tool name in the job frame.
                    if let Some(p) = plain.as_ref() {
                        let low: Vec<u8> =
                            p.iter().map(|x| x.to_ascii_lowercase()).collect();
                        blade_tool = low.windows(5).any(|w| w == b"blade");
                    }
                }
                if st == RI_MATCUT_PATH_DATA {
                    // Path-data upload: pull the SVG out of the field-22
                    // wrapper, parse it to machine points (mm -> inches) and
                    // log. Real mode will stream job::frames to the machine;
                    // the sim cut runs on its own timeline.
                    if let Some(p) = plain.as_ref() {
                        match find_len_field(p, 22) {
                            Some(content) => match extract_svg(&content) {
                                Some(svg) => {
                                    let clamp = if blade_tool {
                                        job::Clamp::Blade
                                    } else {
                                        job::Clamp::Pen
                                    };
                                    let j = parse_svg_job(svg, clamp);
                                    let (mut minx, mut miny) = (f32::MAX, f32::MAX);
                                    let (mut maxx, mut maxy) = (f32::MIN, f32::MIN);
                                    for pt in &j.points {
                                        minx = minx.min(pt.x);
                                        miny = miny.min(pt.y);
                                        maxx = maxx.max(pt.x);
                                        maxy = maxy.max(pt.y);
                                    }
                                    log(&format!(
                                        "703 path data: {} svg bytes -> {} points, {:.2}x{:.2} in, clamp={:?}",
                                        svg.len(),
                                        j.points.len(),
                                        maxx - minx,
                                        maxy - miny,
                                        j.clamp
                                    ));
                                    // Real mode: hand the parsed job to the
                                    // machine flow, which streams it on GO.
                                    *pending_job.lock().unwrap() = Some(j.clone());
                                }
                                None => log("703 path data: no SVG found in field 22"),
                            },
                            None => log("703 path data: no field 22"),
                        }
                    }
                }
                if st == RI_MATCUT_SIMULATE_LOAD {
                    // User pressed the (virtual) LOAD button: the flow moves
                    // on to the mat-loaded status.
                    load_pressed.store(true, Ordering::SeqCst);
                }
                let mut pb = Vec::new();
                put_tag(&mut pb, F_SUCCESS);
                pb.push(1);
                if let Some(m) = ma {
                    put_method_action(&mut pb, m);
                }
                if let Some(h) = handle {
                    put_handle(&mut pb, h);
                }
                let mut o = out.lock().unwrap();
                send(&mut *o, &pb);
                drop(o);
                if st == RI_MATCUT_SIMULATE_CRICUT {
                    // User pressed GO. Sim mode: start the sim cut immediately
                    // (it sets cut_started via its own guard). Real mode:
                    // flag the machine flow's GO wait, which streams the job
                    // to the machine instead.
                    if real_cfg.is_none() {
                        run_cut_sequence(&out, last_handle, &cut_started);
                    } else {
                        cut_started.store(true, Ordering::SeqCst);
                    }
                }
                continue;
            }

            let mut o = out.lock().unwrap();
            match ma {
                Some(13) => {
                    // STOP_BRIDGE: the real bridge answers status 6 and exits.
                    log("ma13 STOP -> status 6");
                    respond_status_only(&mut *o, RI_CLOSE_INTERACTION_SUCCESS, Some(13), handle);
                }
                Some(15) | Some(37) | Some(39) => {
                    // ENUMERATE / DEVICES_ENUMERATE(_START): report the Maker.
                    // ma15 must answer with the list too: a NO_DEVICES reply here
                    // closes the enumeration empty and the later lists are dropped.
                    log(&format!("ma{} ENUMERATE -> devices [{}]", ma.unwrap(), id.serial));
                    respond_devices(&mut *o, &id, RI_SINGLE_DEVICE_CONNECTED, ma, handle);
                    // ma37 after the device was opened and the flow idles:
                    // the app is (re)connecting — wake the flow for a fresh
                    // interaction. Without this a completed flow leaves the cut
                    // page spinning forever on "Chargement des outils et du
                    // matériau". A cycle in progress keeps running.
                    if matches!(ma, Some(37)) && device_opened && flow_idle.load(Ordering::SeqCst) {
                        log("ma37 re-arm (idle): waking interaction flow");
                        mat_selected.store(false, Ordering::SeqCst);
                        tool_info.store(false, Ordering::SeqCst);
                        load_pressed.store(false, Ordering::SeqCst);
                        cut_started.store(false, Ordering::SeqCst);
                        arm.store(true, Ordering::SeqCst);
                    }
                }
                Some(12) => {
                    // STARTUP_BRIDGE: riStartSuccess.
                    log("ma12 STARTUP -> riStartSuccess");
                    respond_status_only(&mut *o, RI_START_SUCCESS, Some(12), handle);
                }
                Some(40) => {
                    // DEVICES_OPEN_DEVICE: opening -> open success -> interaction flow.
                    log(&format!("ma40 OPEN -> {} success", id.serial));
                    respond_status_only(&mut *o, RI_OPENING_DEVICE, Some(40), handle);
                    respond_open_success(&mut *o, &id, Some(40), handle);
                    device_opened = true;
                    // The app opened the device: either the user started a cut
                    // (Make It) or the machine reconnected. Arm the flow; if a
                    // flow is already running, re-push 133 and reset the
                    // per-cut state so its material step restarts cleanly.
                    arm.store(true, Ordering::SeqCst);
                    log(&format!(
                        "ma40: flow_active={} flow_idle={} -> {}",
                        flow_active.load(Ordering::SeqCst),
                        flow_idle.load(Ordering::SeqCst),
                        if flow_active.load(Ordering::SeqCst) { "re-push 133" } else { "spawn flow" }
                    ));
                    if flow_active.load(Ordering::SeqCst) {
                        mat_selected.store(false, Ordering::SeqCst);
                        tool_info.store(false, Ordering::SeqCst);
                        load_pressed.store(false, Ordering::SeqCst);
                        cut_started.store(false, Ordering::SeqCst);
                        respond_status_only(&mut *o, RI_WAITING_ON_MATERIAL, None, handle);
                    } else {
                        mat_selected.store(false, Ordering::SeqCst);
                        tool_info.store(false, Ordering::SeqCst);
                        load_pressed.store(false, Ordering::SeqCst);
                        cut_started.store(false, Ordering::SeqCst);
                        if let Some(cfg) = real_cfg.clone() {
                            spawn_machine_flow(
                                out.clone(),
                                handle,
                                mat_selected.clone(),
                                tool_info.clone(),
                                load_pressed.clone(),
                                cut_started.clone(),
                                flow_active.clone(),
                                flow_idle.clone(),
                                arm.clone(),
                                cfg,
                                pending_job.clone(),
                            );
                        } else {
                            spawn_interaction_flow(
                                out.clone(),
                                handle,
                                mat_selected.clone(),
                                tool_info.clone(),
                                load_pressed.clone(),
                                cut_started.clone(),
                                flow_active.clone(),
                                flow_idle.clone(),
                                arm.clone(),
                            );
                        }
                    }
                }
                Some(38) | Some(41) => {
                    // ENUMERATE_STOP / CLOSE_DEVICE: acknowledge.
                    log(&format!("ma{} stop/close -> status 6", ma.unwrap()));
                    respond_status_only(&mut *o, RI_CLOSE_INTERACTION_SUCCESS, ma, handle);
                }
                Some(other) => {
                    log(&format!("ma{} unhandled -> no device", other));
                    respond_status_only(&mut *o, RI_NO_DEVICE_CONNECTED, Some(other), handle);
                }
                None => {
                    // Frames without a parseable methodAction: the OPEN_DEVICE
                    // request carries device+authData and can lack field 60.
                    let plain = match crypto::ecb_decrypt(&DS_KEY, &payload) {
                        Some(p) => p,
                        None => {
                            log(&format!("frame undecryptable ({} bytes) ignored", payload.len()));
                            continue;
                        }
                    };
                    if has_device_field(&plain) {
                        log(&format!(
                            "ma40-equivalent OPEN (device field, {} bytes); flow_active={} flow_idle={} -> {}",
                            payload.len(),
                            flow_active.load(Ordering::SeqCst),
                            flow_idle.load(Ordering::SeqCst),
                            if flow_active.load(Ordering::SeqCst) { "re-push 133" } else { "spawn flow" }
                        ));
                        respond_status_only(&mut *o, RI_OPENING_DEVICE, Some(40), handle);
                        respond_open_success(&mut *o, &id, Some(40), handle);
                        device_opened = true;
                        arm.store(true, Ordering::SeqCst);
                        if flow_active.load(Ordering::SeqCst) {
                            mat_selected.store(false, Ordering::SeqCst);
                            tool_info.store(false, Ordering::SeqCst);
                            load_pressed.store(false, Ordering::SeqCst);
                            cut_started.store(false, Ordering::SeqCst);
                            respond_status_only(&mut *o, RI_WAITING_ON_MATERIAL, None, handle);
                        } else {
                            mat_selected.store(false, Ordering::SeqCst);
                            tool_info.store(false, Ordering::SeqCst);
                            load_pressed.store(false, Ordering::SeqCst);
                            cut_started.store(false, Ordering::SeqCst);
                            if let Some(cfg) = real_cfg.clone() {
                                spawn_machine_flow(
                                    out.clone(),
                                    handle,
                                    mat_selected.clone(),
                                    tool_info.clone(),
                                    load_pressed.clone(),
                                    cut_started.clone(),
                                    flow_active.clone(),
                                    flow_idle.clone(),
                                    arm.clone(),
                                    cfg,
                                    pending_job.clone(),
                                );
                            } else {
                                spawn_interaction_flow(
                                    out.clone(),
                                    handle,
                                    mat_selected.clone(),
                                    tool_info.clone(),
                                    load_pressed.clone(),
                                    cut_started.clone(),
                                    flow_active.clone(),
                                    flow_idle.clone(),
                                    arm.clone(),
                                );
                            }
                        }
                    } else {
                        log(&format!(
                            "frame without methodAction ({} bytes) ignored",
                            payload.len()
                        ));
                    }
                }
            }
        }
    }
    log("ds-bridge: stdin closed, exiting");
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_svg_moves_lines_and_closes() {
        let j =
            parse_svg_job(b"M 0.0 58.175 L 10.0 58.175 L 10.0 10.0 Z", job::Clamp::Blade);
        assert_eq!(j.points.len(), 4); // move + 2 lines + close
        assert!(!j.points[0].down);
        assert!(j.points[1].down && j.points[2].down && j.points[3].down);
        assert!(j.points[0].x.abs() < 1e-6);
        assert!((j.points[0].y - 58.175 / 25.4).abs() < 1e-4);
        assert!((j.points[1].x - 10.0 / 25.4).abs() < 1e-4);
        // the close returns to the contour start
        assert!((j.points[3].x - j.points[0].x).abs() < 1e-6);
        assert!((j.points[3].y - j.points[0].y).abs() < 1e-6);
    }

    #[test]
    fn parse_svg_cubic_flattens_to_eight_segments() {
        let j = parse_svg_job(b"M 0.0 0.0 C 1.0 2.0 3.0 4.0 5.0 6.0", job::Clamp::Blade);
        assert_eq!(j.points.len(), 9); // move + 8 curve segments
        let last = &j.points[8];
        assert!(last.down);
        assert!((last.x - 5.0 / 25.4).abs() < 1e-4);
        assert!((last.y - 6.0 / 25.4).abs() < 1e-4);
    }

    #[test]
    fn extract_svg_finds_pathdata_in_wrapper() {
        // [17 52 b0 17 08 <varint -1>] 12 <len> <svg> 22 04 NONE
        let svg = b"M 0.0 58.175 L 1.0 2.0 Z";
        let mut content: Vec<u8> = vec![0x17, 0x52, 0xb0, 0x17, 0x08];
        content.extend_from_slice(&[0xff; 9]);
        content.push(0x01);
        content.push(0x12);
        content.push(svg.len() as u8);
        content.extend_from_slice(svg);
        content.extend_from_slice(b"\x22\x04NONE");
        let got = extract_svg(&content).expect("svg");
        assert_eq!(got, svg);
    }

    #[test]
    fn job_frames_encode_without_panic() {
        let j = parse_svg_job(b"M 0.0 0.0 L 25.4 0.0 Z", job::Clamp::Blade);
        let frames = job::frames(&j);
        assert!(frames.len() >= 4); // machine state, geometry, begin, vectors, end
        assert!(frames.iter().all(|f| !f.is_empty()));
    }
}
