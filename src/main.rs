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

fn main() {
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
    let mut last_handle: Option<i64> = None;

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
                    // User pressed GO: start the cut immediately.
                    run_cut_sequence(&out, last_handle, &cut_started);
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