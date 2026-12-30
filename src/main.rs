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

mod crypto;
mod dsproto;

use dsproto::*;

fn log(line: &str) {
    eprintln!("{}", line);
    let _ = std::io::stderr().flush();
}

fn wire_path() -> String {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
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
fn respond_devices(stdout: &mut impl Write, id: &Identity, status: i32, ma: Option<i32>) {
    let mut pb = Vec::new();
    put_status(&mut pb, status);
    put_len(&mut pb, F_DEVICE_LIST, &id.device());
    put_str(&mut pb, F_PLUGIN_VERSION, "ds-bridge 0.1");
    if let Some(ma) = ma {
        put_method_action(&mut pb, ma);
    }
    send(stdout, &pb);
}

/// status + device  ->  DEVICE_OPEN_SUCCESS for the app.
fn respond_open_success(stdout: &mut impl Write, id: &Identity, ma: Option<i32>) {
    let mut pb = Vec::new();
    put_status(&mut pb, RI_DEVICE_OPEN_SUCCESS);
    put_len(&mut pb, F_DEVICE, &id.device());
    put_str(&mut pb, F_PLUGIN_VERSION, "ds-bridge 0.1");
    if let Some(ma) = ma {
        put_method_action(&mut pb, ma);
    }
    send(stdout, &pb);
}

fn respond_status_only(stdout: &mut impl Write, status: i32, ma: Option<i32>) {
    let mut pb = Vec::new();
    put_status(&mut pb, status);
    if let Some(ma) = ma {
        put_method_action(&mut pb, ma);
    }
    send(stdout, &pb);
}

fn main() {
    let id = Identity::from_env();
    log(&format!(
        "ds-bridge up: serial={} mac={} name={} type={}",
        id.serial, id.mac, id.name, id.type_enum
    ));

    let mut stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    // fresh capture for this run
    let _ = std::fs::File::create(wire_path());
    wirelog(&format!("=== ds-bridge start pid={} serial={}", std::process::id(), id.serial));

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
            match ma {
                Some(13) => {
                    // STOP_BRIDGE: the real bridge answers status 6 and exits.
                    log("ma13 STOP -> status 6");
                    respond_status_only(&mut stdout, RI_CLOSE_INTERACTION_SUCCESS, Some(13));
                }
                Some(15) | Some(37) | Some(39) => {
                    // ENUMERATE / DEVICES_ENUMERATE(_START): report the Maker.
                    // ma15 must answer with the list too: a NO_DEVICES reply here
                    // closes the enumeration empty and the later lists are dropped.
                    log(&format!("ma{} ENUMERATE -> devices [{}]", ma.unwrap(), id.serial));
                    respond_devices(&mut stdout, &id, RI_SINGLE_DEVICE_CONNECTED, ma);
                }
                Some(12) => {
                    // STARTUP_BRIDGE: riStartSuccess.
                    log("ma12 STARTUP -> riStartSuccess");
                    respond_status_only(&mut stdout, RI_START_SUCCESS, Some(12));
                }
                Some(40) => {
                    // DEVICES_OPEN_DEVICE: opening -> open success.
                    log(&format!("ma40 OPEN -> {} success", id.serial));
                    respond_status_only(&mut stdout, RI_OPENING_DEVICE, Some(40));
                    respond_open_success(&mut stdout, &id, Some(40));
                }
                Some(38) | Some(41) => {
                    // ENUMERATE_STOP / CLOSE_DEVICE: acknowledge.
                    log(&format!("ma{} stop/close -> status 6", ma.unwrap()));
                    respond_status_only(&mut stdout, RI_CLOSE_INTERACTION_SUCCESS, ma);
                }
                Some(other) => {
                    log(&format!("ma{} unhandled -> no device", other));
                    respond_status_only(&mut stdout, RI_NO_DEVICE_CONNECTED, Some(other));
                }
                None => {
                    // Frames without a parseable methodAction: the OPEN_DEVICE
                    // request carries device+authData and can lack field 60.
                    let plain = match crypto::ecb_decrypt(&DS_KEY, &payload) {
                        Some(p) => p,
                        None => {
                            log(&format!(
                                "frame undecryptable ({} bytes) ignored",
                                payload.len()
                            ));
                            continue;
                        }
                    };
                    if has_device_field(&plain) {
                        log(&format!(
                            "ma40-equivalent OPEN (device field, {} bytes) -> success",
                            payload.len()
                        ));
                        respond_status_only(&mut stdout, RI_OPENING_DEVICE, Some(40));
                        respond_open_success(&mut stdout, &id, Some(40));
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