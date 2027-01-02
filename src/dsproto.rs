//! Design Space bridge protocol (the app <-> CricutDevice-plugin side).
//!
//! Wire format, measured off the live app:
//!   request  (app -> bridge): [u32 LE len][AES-256-ECB(protobuf, zero-padded to 16B)]
//!   response (bridge -> app): [u32 LE len][plaintext protobuf]
//!
//! A request body is a `PBCommonBridge`; the app's minimal command frames are the
//! 3-byte sequence `e0 03 <methodAction>` (field 60 varint) zero-padded to one AES
//! block. Responses we emit are plain protobuf: field 6 `status`, field 9 `device`,
//! field 10 `deviceList` (repeated PBCricutDeviceSerialized), field 40 plugin version.
//!
//! PBCricutDeviceSerialized fields (from the app's own generated decoder):
//!   5 deviceType, 10 serial, 21 connectionType, 25 deviceTypeEnum, 27 key,
//!   47 macAddress, 79 bluetoothName.

use crate::crypto;

pub const DS_KEY: [u8; 32] = [
    0xcc, 0xc4, 0xe7, 0x01, 0xbd, 0x75, 0x57, 0xcd, 0xd4, 0xf0, 0x76, 0x1f, 0xaa, 0xa8, 0xef, 0x37,
    0xa7, 0x24, 0x77, 0x1f, 0xef, 0x42, 0xce, 0x3a, 0xb7, 0xf2, 0x73, 0xd6, 0x91, 0x0d, 0xe4, 0x4b,
];

// PBCommonBridge field tags.
pub const F_STATUS: u16 = 6 << 3; // varint
pub const F_DEVICE: u16 = 9 << 3 | 2; // length-delimited
pub const F_DEVICE_LIST: u16 = 10 << 3 | 2; // length-delimited (repeated)
pub const F_PLUGIN_VERSION: u16 = 40 << 3 | 2; // string
pub const F_SUCCESS: u16 = 53 << 3; // bool — the app's methodAction stream
                                  // filters on !!success; without it every
                                  // response is dropped as not-successful.
pub const F_HANDLE: u16 = 2 << 3 | 2; // PBInteractionHandle (length-delimited)
pub const F_BRIDGE_ERROR: u16 = 7 << 3; // PBBridgeApiError bridgeError — varint (kCriticalError = -45)
pub const F_REPORTED_BRIDGE_ERROR: u16 = 119 << 3; // machine-reported error code — varint
pub const HANDLE_ID: u16 = 4 << 3; // handle.id varint
pub const F_METHOD_ACTION: u16 = 60 << 3; // varint

// PBCricutDeviceSerialized field tags.
pub const D_SERIAL: u16 = 10 << 3 | 2;
pub const D_CONNECTION_TYPE: u16 = 21 << 3; // varint
pub const D_DEVICE_TYPE_ENUM: u16 = 25 << 3; // varint
pub const D_KEY: u16 = 27 << 3 | 2;
pub const D_MAC_ADDRESS: u16 = 47 << 3 | 2;
pub const D_BLUETOOTH_NAME: u16 = 79 << 3 | 2;
pub const D_ALLOWS_VIRTUAL_BUTTONS: u16 = 35 << 3; // varint bool — gates the
// virtual LOAD/GO buttons in the Set-Load-Go UI.
// PBProgress / PBCommonTool wire tags. NB: the bundle's encoders write full
// TAG values, so PBCommonTool pct=25 (field 3 wt 1), totalNumPasses=32
// (field 4), currentPass=40 (field 5); PBProgress currentOperation=48
// (field 6), estimatedSecondsLeft=89 (field 11 wt 1), elapsedSeconds=97
// (field 12 wt 1), currentProgress=138 (field 17 wt 2).
const PB_TOOL_PCT: u16 = 25; // double
const PB_TOOL_TOTAL_NUM_PASSES: u16 = 32; // int32
const PB_TOOL_CURRENT_PASS: u16 = 40; // int32
const PB_PROGRESS_CURRENT_OPERATION: u16 = 48; // int32
const PB_PROGRESS_ESTIMATED_SECONDS_LEFT: u16 = 89; // double
const PB_PROGRESS_ELAPSED_SECONDS: u16 = 97; // double
const PB_PROGRESS_CURRENT_PROGRESS: u16 = 17 << 3 | 2; // PBCommonTool
const F_PROGRESS: u16 = 16 << 3 | 2; // PBCommonBridge.progress (PBProgress)

// Interaction statuses the app's convertMessageFromDevice acts on.
pub const RI_CLOSE_INTERACTION_SUCCESS: i32 = 6;
pub const RI_NO_DEVICE_CONNECTED: i32 = 101;
pub const RI_MULTIPLE_DEVICES_CONNECTED: i32 = 102;
pub const RI_SINGLE_DEVICE_CONNECTED: i32 = 103;
pub const RI_START_SUCCESS: i32 = 2;
pub const RI_OPENING_DEVICE: i32 = 104;
pub const RI_DEVICE_OPEN_SUCCESS: i32 = 105;
pub const RI_WAIT_ON_MAT_LOAD: i32 = 110;
pub const RI_MAT_LOADED: i32 = 111;
pub const RI_MAT_UNLOADED: i32 = 112;
pub const RI_WAIT_ON_MAT_UNLOAD: i32 = 113;
pub const RI_DEVICE_OPEN_FAIL: i32 = 106;
pub const RI_WAIT_ON_GO: i32 = 115;
pub const RI_GO_PRESSED: i32 = 117;
// Material/tool exchange (bridge -> app asks, app answers).
pub const RI_WAITING_ON_MATERIAL: i32 = 133;
pub const RI_MATERIAL_SELECTED: i32 = 134;
pub const RI_SEND_TOOL_ARRAY: i32 = 135;
pub const RI_TOOL_INFO_RECEIVED: i32 = 136;
// MATCUT interaction.
pub const RI_MATCUT: i32 = 700;
pub const RI_MATCUT_NEED_PATH_DATA: i32 = 701;
pub const RI_MATCUT_PATH_DATA: i32 = 703;
pub const RI_MATCUT_PROCESSING_PATH_DATA: i32 = 704;
pub const RI_MATCUT_PROCESSING_PATH_DATA_COMPLETE: i32 = 705;
pub const RI_MATCUT_SET_PROGRESS: i32 = 710;
pub const RI_MATCUT_SIMULATE_LOAD: i32 = 719;
pub const RI_MATCUT_SIMULATE_CRICUT: i32 = 720;
pub const RI_MATCUT_SIMULATE_PAUSE: i32 = 721;
pub const RI_MATCUT_COMPLETE_SUCCESS: i32 = 727;
// The app's MessageConvertHelper turns this into a CRITICAL_ERROR message when
// bridgeError < 1 (isCriticalBridgeError): the honest "the machine failed"
// signal — the replacement for pushing a false 727 on a failed cut.
pub const RI_MACHINE_REPORTING_NON_SUCCESS: i32 = 154;
pub const BRIDGE_ERROR_CRITICAL: i64 = -45; // kCriticalError

/// Append a varint to `out`.
pub fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}

/// Append a signed varint (two's complement, 64-bit) to `out`.
pub fn put_varint_i64(out: &mut Vec<u8>, v: i64) {
    put_varint(out, v as u64);
}

pub fn put_tag(out: &mut Vec<u8>, tag: u16) {
    put_varint(out, tag as u64);
}

/// Append a little-endian f64.
pub fn put_double(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub fn put_status(out: &mut Vec<u8>, status: i32) {
    put_tag(out, F_STATUS);
    put_varint_i64(out, status as i64);
    // success = true (field 53, bool)
    put_tag(out, F_SUCCESS);
    out.push(1);
}

/// Echo the request's methodAction (field 60): the renderer's
/// getMethodActionMessageStream() drops any message without it.
pub fn put_method_action(out: &mut Vec<u8>, ma: i32) {
    put_tag(out, F_METHOD_ACTION);
    put_varint_i64(out, ma as i64);
}

/// Read the request's interaction handle id (field 2 -> {field 4}), if any.
pub fn parse_handle(plain: &[u8]) -> Option<i64> {
    let mut i = 0;
    while i < plain.len() {
        let (tag, n) = match read_varint(plain, i) {
            Some(v) => v,
            None => return None,
        };
        i += n;
        match tag & 7 {
            0 => {
                let (_, n) = read_varint(plain, i)?;
                i += n;
            }
            2 => {
                let (l, n) = read_varint(plain, i)?;
                let body = &plain[i + n..i + n + l as usize];
                if (tag >> 3) as u16 == 2 {
                    // scan the handle message for field 4 (id)
                    let mut j = 0;
                    while j < body.len() {
                        let (t2, n2) = match read_varint(body, j) {
                            Some(v) => v,
                            None => break,
                        };
                        j += n2;
                        if t2 & 7 == 0 {
                            let (v, n2) = match read_varint(body, j) {
                                Some(v) => v,
                                None => break,
                            };
                            j += n2;
                            if (t2 >> 3) as u16 == 4 {
                                return Some(v as i64);
                            }
                        } else if t2 & 7 == 2 {
                            let (l2, n2) = match read_varint(body, j) {
                                Some(v) => v,
                                None => break,
                            };
                            j += n2 + l2 as usize;
                        } else {
                            break;
                        }
                    }
                    return None;
                }
                i += n + l as usize;
            }
            5 => i += 4,
            1 => i += 8,
            _ => return None,
        }
        if i > plain.len() {
            return None;
        }
    }
    None
}

/// Attach an interaction handle: field 2 = {field 4 = id}.
pub fn put_handle(out: &mut Vec<u8>, id: i64) {
    let mut inner = Vec::new();
    put_tag(&mut inner, HANDLE_ID);
    put_varint_i64(&mut inner, id);
    put_len(out, F_HANDLE, &inner);
}

pub fn put_str(out: &mut Vec<u8>, tag: u16, s: &str) {
    put_tag(out, tag);
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

pub fn put_varint_field(out: &mut Vec<u8>, tag: u16, v: i32) {
    put_tag(out, tag);
    put_varint_i64(out, v as i64);
}

/// Wrap `body` as a length-delimited field.
pub fn put_len(out: &mut Vec<u8>, tag: u16, body: &[u8]) {
    put_tag(out, tag);
    put_varint(out, body.len() as u64);
    out.extend_from_slice(body);
}

/// One PBCricutDeviceSerialized describing the Maker.
pub fn maker_device(serial: &str, mac: &str, bt_name: &str, key: &str, type_enum: i32) -> Vec<u8> {
    let mut d = Vec::new();
    put_str(&mut d, D_SERIAL, serial);
    put_varint_field(&mut d, D_CONNECTION_TYPE, 1); // 1 = bluetooth
    put_varint_field(&mut d, D_DEVICE_TYPE_ENUM, type_enum);
    put_str(&mut d, D_KEY, key);
    put_str(&mut d, D_MAC_ADDRESS, mac);
    put_str(&mut d, D_BLUETOOTH_NAME, bt_name);
    // The real bridge flags devices whose buttons DS can emulate.
    put_varint_field(&mut d, D_ALLOWS_VIRTUAL_BUTTONS, 1);
    d
}

/// riMATCUTSetProgress payload: progress{currentOperation, estimatedSecondsLeft,
/// elapsedSeconds, currentProgress{pct, totalNumPasses, currentPass}}. The
/// converter throws when progress.currentProgress is missing, so the whole
/// envelope (PBCommonBridge field 16) must be present and well-formed.
pub fn put_progress(
    out: &mut Vec<u8>,
    pct: f64,
    current_pass: i32,
    total_passes: i32,
    operation: i32,
    est_seconds_left: f64,
    elapsed_seconds: f64,
) {
    let mut tool = Vec::new();
    put_tag(&mut tool, PB_TOOL_PCT);
    put_double(&mut tool, pct);
    put_varint_field(&mut tool, PB_TOOL_TOTAL_NUM_PASSES, total_passes);
    put_varint_field(&mut tool, PB_TOOL_CURRENT_PASS, current_pass);
    let mut prog = Vec::new();
    put_varint_field(&mut prog, PB_PROGRESS_CURRENT_OPERATION, operation);
    put_tag(&mut prog, PB_PROGRESS_ESTIMATED_SECONDS_LEFT);
    put_double(&mut prog, est_seconds_left);
    put_tag(&mut prog, PB_PROGRESS_ELAPSED_SECONDS);
    put_double(&mut prog, elapsed_seconds);
    put_len(&mut prog, PB_PROGRESS_CURRENT_PROGRESS, &tool);
    put_len(out, F_PROGRESS, &prog);
}

/// Read a top-level varint field (e.g. field 6 = status) from a protobuf body.
pub fn find_varint_field(plain: &[u8], field: u16) -> Option<i64> {
    let mut i = 0;
    while i < plain.len() {
        let (tag, n) = read_varint(plain, i)?;
        i += n;
        match tag & 7 {
            0 => {
                let (v, n) = read_varint(plain, i)?;
                i += n;
                if (tag >> 3) as u16 == field {
                    return Some(v as i64);
                }
            }
            2 => {
                let (l, n) = read_varint(plain, i)?;
                i += n + l as usize;
            }
            5 => i += 4,
            1 => i += 8,
            _ => return None,
        }
        if i > plain.len() {
            return None;
        }
    }
    None
}

/// Read a top-level length-delimited field (e.g. field 22 = the 703
/// path-data wrapper) from a protobuf body. Returns the field's bytes.
pub fn find_len_field(plain: &[u8], field: u16) -> Option<Vec<u8>> {
    let mut i = 0;
    while i < plain.len() {
        let (tag, n) = read_varint(plain, i)?;
        i += n;
        match tag & 7 {
            0 => {
                let (_, n) = read_varint(plain, i)?;
                i += n;
            }
            2 => {
                let (l, n) = read_varint(plain, i)?;
                if (tag >> 3) as u16 == field && i + n + l as usize <= plain.len() {
                    return Some(plain[i + n..i + n + l as usize].to_vec());
                }
                i += n + l as usize;
            }
            5 => i += 4,
            1 => i += 8,
            _ => return None,
        }
        if i > plain.len() {
            return None;
        }
    }
    None
}

/// Decrypt a request payload (AES-ECB) and pull out the methodAction, if present.
pub fn parse_request(payload: &[u8]) -> Option<i32> {
    let plain = crypto::ecb_decrypt(&DS_KEY, payload)?;
    parse_method_action(&plain)
}

/// Scan a (possibly padded) protobuf body for field 60 (methodAction).
pub fn parse_method_action(plain: &[u8]) -> Option<i32> {
    let mut i = 0;
    while i < plain.len() {
        let (tag, n) = read_varint(plain, i)?;
        i += n;
        let field = (tag >> 3) as u16;
        let wt = tag & 7;
        match wt {
            0 => {
                let (v, n) = read_varint(plain, i)?;
                i += n;
                if field == 60 {
                    return Some(v as i32);
                }
            }
            2 => {
                let (l, n) = read_varint(plain, i)?;
                i += n + l as usize;
            }
            5 => i += 4,
            1 => i += 8,
            _ => return None,
        }
        if i > plain.len() {
            return None;
        }
    }
    None
}

fn read_varint(b: &[u8], mut i: usize) -> Option<(u64, usize)> {
    let mut v: u64 = 0;
    let mut shift = 0;
    let start = i;
    loop {
        if i >= b.len() || shift > 63 {
            return None;
        }
        let byte = b[i];
        i += 1;
        v |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    Some((v, i - start))
}

/// True if the (decrypted) body carries a length-delimited field 9 (device).
/// The OPEN_DEVICE request puts authData blobs around the device and can lack
/// a parseable field 60, so we use the device field as the OPEN signature.
pub fn has_device_field(plain: &[u8]) -> bool {
    let mut i = 0;
    while i < plain.len() {
        let (tag, n) = match read_varint(plain, i) {
            Some(v) => v,
            None => return false,
        };
        i += n;
        let wt = tag & 7;
        match wt {
            0 => {
                let (_, n) = match read_varint(plain, i) {
                    Some(v) => v,
                    None => return false,
                };
                i += n;
            }
            2 => {
                if (tag >> 3) as u16 == 9 && wt == 2 {
                    return true;
                }
                let (l, n) = match read_varint(plain, i) {
                    Some(v) => v,
                    None => return false,
                };
                i += n + l as usize;
            }
            5 => i += 4,
            1 => i += 8,
            _ => return false,
        }
        if i > plain.len() {
            return false;
        }
    }
    false
}

/// Frame a plaintext protobuf response: [u32 LE len][pb].
pub fn response_frame(pb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + pb.len());
    out.extend_from_slice(&(pb.len() as u32).to_le_bytes());
    out.extend_from_slice(pb);
    out
}

/// Pull complete [u32 LE len][payload] frames off a byte buffer.
pub fn take_frames(buf: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        if buf.len() < 4 {
            break;
        }
        let len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        if len > 1 << 20 {
            // desync: drop one byte and rescan
            buf.remove(0);
            continue;
        }
        if buf.len() < 4 + len {
            break;
        }
        out.push(buf[4..4 + len].to_vec());
        buf.drain(..4 + len);
    }
    out
}