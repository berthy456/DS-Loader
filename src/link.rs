use std::collections::VecDeque;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crate::frame;

pub struct Conn {
    tx: Sender<Vec<u8>>,
    bytes: Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pending: VecDeque<(u16, Vec<u8>)>,
}

impl Conn {
    pub fn new(tx: Sender<Vec<u8>>, bytes: Receiver<Vec<u8>>) -> Conn {
        Conn {
            tx,
            bytes,
            buf: Vec::new(),
            pending: VecDeque::new(),
        }
    }

    pub fn send(&self, data: &[u8]) -> Result<(), String> {
        self.tx
            .send(data.to_vec())
            .map_err(|_| "transport writer closed".to_string())
    }

    pub fn recv_frame(&mut self, timeout: Duration) -> Option<(u16, Vec<u8>)> {
        if let Some(f) = self.pending.pop_front() {
            return Some(f);
        }
        let deadline = Instant::now() + timeout;
        loop {
            for f in frame::take_frames(&mut self.buf) {
                self.pending.push_back(f);
            }
            if let Some(f) = self.pending.pop_front() {
                return Some(f);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            match self.bytes.recv_timeout(left) {
                Ok(chunk) => self.buf.extend_from_slice(&chunk),
                Err(_) => return None,
            }
        }
    }
}

/// A transport that yields a connected `Conn`.
pub trait Transport {
    fn open(&mut self) -> Result<Conn, String>;
}

/// Bridges a byte stream to a `Conn`, framing inbound bytes on a reader thread.
pub fn spawn_stream<R, W>(reader: R, writer: W) -> Conn
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let (btx, brx) = mpsc::channel::<Vec<u8>>();
    let mut reader = reader;
    let mut writer = writer;

    thread::spawn(move || {
        let mut buf = vec![0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if btx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    thread::spawn(move || {
        while let Ok(chunk) = rx.recv() {
            if writer.write_all(&chunk).is_err() {
                break;
            }
            let _ = writer.flush();
        }
    });

    Conn {
        tx,
        bytes: brx,
        buf: Vec::new(),
        pending: VecDeque::new(),
    }
}

/// Talks to a byte pipe: how the macOS RFCOMM shim is attached.
pub struct PipeTransport {
    pub path: Option<String>,
}

impl Transport for PipeTransport {
    fn open(&mut self) -> Result<Conn, String> {
        if let Some(p) = &self.path {
            // O_RDWR on a FIFO returns without waiting for the other end.
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(p)
                .map_err(|e| format!("cannot open {}: {}", p, e))?;
            let reader = file.try_clone().map_err(|e| e.to_string())?;
            return Ok(spawn_stream(reader, file));
        }
        Ok(spawn_stream(PipeIn, PipeOut))
    }
}

struct PipeIn;
struct PipeOut;

impl Read for PipeIn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        std::io::stdin().read(buf)
    }
}

impl Write for PipeOut {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = std::io::stdout().write(buf)?;
        std::io::stdout().flush()?;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stdout().flush()
    }
}

/// Runs a helper program that turns the machine's GATT characteristics into a byte
/// pipe on its stdin/stdout. CoreBluetooth has no C API, so the BLE side is a Swift
/// program (`src/maker-ble.swift`) and this stays platform-neutral.
pub struct BleTransport {
    pub program: String,
    pub args: Vec<String>,
}

impl Transport for BleTransport {
    fn open(&mut self) -> Result<Conn, String> {
        let mut child = Command::new(&self.program)
            .args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {}: {}", self.program, e))?;
        let out = child
            .stdout
            .take()
            .ok_or("the ble helper gave no stdout")?;
        let inp = child.stdin.take().ok_or("the ble helper gave no stdin")?;
        thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(spawn_stream(out, inp))
    }
}

/// Talks to a serial device directly: `/dev/rfcomm0` on Linux, `COM5` on Windows. macOS creates
/// `/dev/cu.Maker-XXXX` for the paired machine too, but that node answers nothing — see
/// `docs/bridge-protocol.md`.
#[cfg(feature = "serial")]
pub struct SerialTransport {
    pub path: String,
    pub baud: u32,
}

#[cfg(feature = "serial")]
impl Transport for SerialTransport {
    fn open(&mut self) -> Result<Conn, String> {
        let port = serialport::new(&self.path, self.baud)
            .timeout(Duration::from_millis(250))
            .open()
            .map_err(|e| format!("cannot open {}: {}", self.path, e))?;
        let reader = port.try_clone().map_err(|e| e.to_string())?;
        Ok(spawn_stream(reader, port))
    }
}

#[cfg(feature = "serial")]
pub fn port_names() -> Vec<String> {
    serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.port_name)
        .collect()
}
