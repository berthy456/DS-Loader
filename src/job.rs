use crate::opcode as op;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clamp {
    Pen,
    Blade,
}

#[derive(Clone, Debug)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub down: bool,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub clamp: Clamp,
    pub pressure: u16,
    pub points: Vec<Point>,
}

impl Default for Job {
    fn default() -> Self {
        Job {
            clamp: Clamp::Pen,
            pressure: 120,
            points: Vec::new(),
        }
    }
}

/// Mat-load frame from the real-bridge capture: 4.8 x 12.0 inches as two
/// big-endian f32s. The machine NAKs a bare `11 00 00 00` — the dimensions
/// are part of the command. (Design Space sends the material size in the
/// 703 frame's field 11; real-mode integration should derive these.)
pub fn load_mat() -> Vec<u8> {
    let mut v = vec![op::LOAD, 0];
    v.extend_from_slice(&4.8f32.to_be_bytes());
    v.extend_from_slice(&12.0f32.to_be_bytes());
    v.extend(std::iter::repeat(0u8).take(9));
    v
}

/// The machine state the real bridge used (from the Joy capture; accepted
/// and echoed by this Maker, unlike the f32 geometry form). The capture's
/// machine rewrote byte 4 (05 -> 04) in its echo, which is normal.
pub fn machine_state_proven() -> Vec<u8> {
    vec![
        op::SET_MACHINE_STATE, 0x88, 0x00, 0x00, 0x05, 0x0c, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00,
        0x00,
    ]
}

/// Speed register (`3e`): register 2, value 0 — from the capture.
pub fn speed_register() -> Vec<u8> {
    let mut v = vec![op::SPEED_REGISTER, 0x00, 0x02];
    v.extend(std::iter::repeat(0u8).take(18));
    v
}

/// Speed register 2 (`ee`): 3.0 as a big-endian f32 — from the capture.
pub fn speed_register2() -> Vec<u8> {
    let mut v = vec![op::SPEED_REGISTER_2];
    v.extend_from_slice(&3.0f32.to_be_bytes());
    v
}

pub fn clamp_name(c: &str) -> Result<Clamp, String> {
    match c {
        "pen" => Ok(Clamp::Pen),
        "blade" => Ok(Clamp::Blade),
        other => Err(format!("unknown clamp {}", other)),
    }
}

pub const GEOMETRY: &[u8] = &[
    0x31, 0x0f, 0x0f, 0x0f, 0x0f, 0x0f, 0x01, 0x2c, 0x01, 0x2c, 0x01, 0x90, 0x01, 0x90, 0x03, 0xe8,
    0x01, 0x2c, 0x01, 0x2c, 0x01, 0x90, 0x01, 0x90, 0x03, 0xe8, 0x03, 0xe8, 0x03, 0xe8, 0x07, 0xd0,
    0x07, 0xd0, 0x09, 0xc4, 0x03, 0xe8, 0x03, 0xe8, 0x0f, 0x14, 0x0f, 0x14, 0x61, 0xa8,
];

pub fn machine_state(clamp: Clamp, pressure: u16) -> Vec<u8> {
    let (sub, tool) = match clamp {
        Clamp::Pen => (0xa9u8, 0x02u8),
        Clamp::Blade => (0x28, 0x00),
    };
    let mut v = vec![op::SET_MACHINE_STATE, sub, 0, 0, 0x0d, 0x0c, 0x03, 0xe8, 0x03, 0xe8, tool];
    v.extend_from_slice(&pressure.to_be_bytes());
    v
}

/// Blade orientation move. NOT part of the job sequence: the parent driver's
/// README says 0x76 silences this Maker (no reply ever) — kept only for
/// reference. The X-error-limit (status trailing byte 0x35 = 53 =
/// XYMOTION_FAILED_X_ERROR_LIM) appeared around the first 0x76 probe.
pub fn orient_blade() -> Vec<u8> {
    vec![0x76, 0x32, 0x31, 0x0d, 0x23, 0x00, 0x00, 0x00, 0x3e]
}

pub fn vector_frame(points: &[&Point]) -> Vec<u8> {
    let mut v = vec![op::MULTI_DRAW_VECTOR];
    for p in points {
        let kind = if p.down { op::VECTOR_LINE } else { op::VECTOR_MOVE };
        v.extend_from_slice(&op::vector_entry(kind, p.x, p.y));
    }
    v
}

/// The frame sequence this Maker accepts, in order: the proven recipe from
/// the parent driver's README (mat load -> machine state -> geometry ->
/// speed registers -> begin -> vectors -> end). No 0x76: it silences the
/// machine. The machine must report `60 68 11` (mat loaded, ready) or the
/// load/vector frames NAK (`01 <op> 05 09 ...`).
pub fn frames(job: &Job) -> Vec<Vec<u8>> {
    let _ = job; // the proven recipe ignores clamp/pressure for now
    let mut out = vec![
        load_mat(),
        machine_state_proven(),
        GEOMETRY.to_vec(),
        speed_register(),
        speed_register2(),
        vec![op::BEGIN_DRAW, 0, 0, 0],
    ];
    for chunk in job.points.chunks(op::VECTORS_PER_FRAME) {
        let refs: Vec<&Point> = chunk.iter().collect();
        out.push(vector_frame(&refs));
    }
    out.push(vec![op::END_DRAW, 0, 0, 0]);
    out
}

/// Reads the newline-delimited job format shared with the inkcut plugin.
pub fn from_json_lines(text: &str) -> Result<Job, String> {
    let mut job = Job::default();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let v: Value = serde_json::from_str(line).map_err(|e| format!("line {}: {}", i + 1, e))?;
        let kind = v.get("t").and_then(Value::as_str).unwrap_or("");
        match kind {
            "job" => {
                if let Some(c) = v.get("clamp").and_then(Value::as_str) {
                    job.clamp = clamp_name(c).map_err(|e| format!("line {}: {}", i + 1, e))?;
                }
                if let Some(p) = v.get("pressure").and_then(Value::as_f64) {
                    job.pressure = p.clamp(0.0, 65535.0) as u16;
                }
            }
            "move" => {
                let x = v.get("x").and_then(Value::as_f64).ok_or("move needs x")? as f32;
                let y = v.get("y").and_then(Value::as_f64).ok_or("move needs y")? as f32;
                let down = v.get("down").and_then(Value::as_bool).unwrap_or(false);
                job.points.push(Point { x, y, down });
            }
            "end" => {}
            other => return Err(format!("line {}: unknown message {}", i + 1, other)),
        }
    }
    Ok(job)
}

/// Reads the hex frames files the Swift driver already runs, for A/B comparison.
pub fn from_hex_frames(text: &str) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut body = Vec::new();
        for part in line.split_whitespace() {
            let b = u8::from_str_radix(part, 16).map_err(|_| format!("line {}: bad byte {}", i + 1, part))?;
            body.push(b);
        }
        if body.is_empty() {
            return Err(format!("line {}: empty frame", i + 1));
        }
        out.push(body);
    }
    Ok(out)
}
