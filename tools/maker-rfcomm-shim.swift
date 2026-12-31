// maker-rfcomm-shim --addr 80:4B:50:A8:12:3E [--channel 5]
//
// Bridges the machine's RFCOMM data channel to this process's stdin/stdout,
// raw and unframed: the driver (session/link/runner) does the handshake and
// framing over the pipe. macOS has no C RFCOMM API and the /dev/cu.* nodes
// answer nothing, so the RFCOMM side lives here (IOBluetooth) — the same
// pattern maker-ble.swift uses for GATT.
//
//   stdout = machine RX (raw bytes)
//   stdin  = machine TX (writeSync gives natural backpressure)
//
// Logs to stderr and MAKER_SHIM_LOG (default /tmp/maker-shim.log).
// Exit: 2 = no device / channel failed, 3 = channel closed, 0 = stdin EOF.

import Foundation
import IOBluetooth

func opt(_ name: String, _ def: String) -> String {
    let a = CommandLine.arguments
    if let i = a.firstIndex(of: name), i + 1 < a.count { return a[i + 1] }
    return def
}

let ADDR = opt("--addr", "80:4B:50:A8:12:3E")
let CHANNEL = BluetoothRFCOMMChannelID(Int(opt("--channel", "5")) ?? 5)
let LOGPATH = ProcessInfo.processInfo.environment["MAKER_SHIM_LOG"] ?? "/tmp/maker-shim.log"

func say(_ s: String) {
    let ts = {
        let f = DateFormatter()
        f.dateFormat = "HH:mm:ss.SSS"
        return f.string(from: Date())
    }()
    let line = ts + "  " + s
    FileHandle.standardError.write((line + "\n").data(using: .utf8)!)
    if let h = FileHandle(forWritingAtPath: LOGPATH) {
        h.seekToEndOfFile(); h.write((line + "\n").data(using: .utf8)!); h.closeFile()
    } else {
        try? (line + "\n").write(toFile: LOGPATH, atomically: true, encoding: .utf8)
    }
}

final class Shim: NSObject, IOBluetoothRFCOMMChannelDelegate {
    func rfcommChannelData(_ c: IOBluetoothRFCOMMChannel!, data p: UnsafeMutableRawPointer!, length n: Int) {
        say("RX \(n)B")
        FileHandle.standardOutput.write(Data(bytes: p.assumingMemoryBound(to: UInt8.self), count: n))
    }
    func rfcommChannelClosed(_ c: IOBluetoothRFCOMMChannel!) { say("channelClosed"); exit(3) }
    func rfcommChannelOpenComplete(_ c: IOBluetoothRFCOMMChannel!, status e: IOReturn) {
        say("openComplete 0x\(String(format: "%08x", e))")
    }
    func rfcommChannelWriteComplete(_ c: IOBluetoothRFCOMMChannel!, refcon: UnsafeMutableRawPointer!, status e: IOReturn) {}
    func rfcommChannelFlowControlChanged(_ c: IOBluetoothRFCOMMChannel!) {}
}

guard let dev = IOBluetoothDevice(addressString: ADDR) else { say("no such device"); exit(2) }
say("target \(dev.name ?? "?") paired=\(dev.isPaired()) connected=\(dev.isConnected())")
if !dev.isConnected() {
    let o = dev.openConnection()
    say("openConnection 0x\(String(format: "%08x", o))")
}
let link = Shim()
var ch: IOBluetoothRFCOMMChannel?
let e = dev.openRFCOMMChannelSync(&ch, withChannelID: CHANNEL, delegate: link)
guard e == 0, let ch = ch else {
    say("openRFCOMM ch\(CHANNEL) = 0x\(String(format: "%08x", e))")
    exit(2)
}
say("OPEN ch=\(ch.getID()) mtu=\(ch.getMTU())")

if CommandLine.arguments.contains("--selftest") {
    var frame: [UInt8] = [0x00, 0x3e, 0xe5] + [UInt8](repeating: 0, count: 61)
    let st = ch.writeSync(&frame, length: UInt16(frame.count))
    say("selftest writeSync 0x\(String(format: "%08x", st))")
    RunLoop.main.run(until: Date().addingTimeInterval(3.0))
    say("selftest done")
    exit(0)
}

Thread {
    let inp = FileHandle.standardInput
    while true {
        // availableData returns as soon as ANY bytes arrive. readData(ofLength:)
        // instead waits for the FULL length or EOF — with 64B handshake frames
        // and a pipe the driver keeps open, it would never return and the whole
        // bridge would stall (verified: data in the pipe at call time was still
        // not returned until the writer closed its end).
        let d = inp.availableData
        if d.isEmpty { break }
        say("stdin \(d.count)B")
        // writeSync must run on the thread that opened the channel (the main
        // one, where the RunLoop delivers flow-control events) — a write from
        // this reader thread returns 0 but never reaches the machine.
        // Chunked: writeSync takes a UInt16 length, and a burst of frames can
        // coalesce past 64KB in one availableData chunk.
        DispatchQueue.main.async {
            var bytes = [UInt8](d)
            var off = 0
            while off < bytes.count {
                let n = min(65535, bytes.count - off)
                let st = bytes.withUnsafeMutableBufferPointer { p -> IOReturn in
                    ch.writeSync(p.baseAddress!.advanced(by: off), length: UInt16(n))
                }
                say("writeSync \(n)B 0x\(String(format: "%08x", st))")
                guard st == 0 else { break }
                off += n
            }
        }
    }
    say("stdin EOF")
    // Grace: the driver may have just sent a command whose answer is still in
    // flight over RFCOMM. Keep the channel (and stdout) alive briefly so the
    // tail of the RX stream reaches the pipe before we exit.
    DispatchQueue.main.asyncAfter(deadline: .now() + 5) {
        say("grace expired, exiting")
        exit(0)
    }
}.start()

Timer.scheduledTimer(withTimeInterval: 0.3, repeats: false) { _ in say("LOOPUP") }
RunLoop.main.run()