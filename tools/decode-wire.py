#!/usr/bin/env python3
"""Decode ds-bridge wire log (RX/RX-PT/TX lines) into readable protobuf trees.

Usage: python3 tools/decode-wire.py [wire.log]
Prints one line per frame: direction, len, and a compact field tree.
"""
import sys

METHOD_ACTIONS = {
    9: "GET_PLUGIN_VERSION", 10: "GET_OPEN_DEVICE", 12: "STARTUP_BRIDGE",
    13: "STOP_BRIDGE", 15: "ENUMERATE", 37: "ENUMERATE_START",
    38: "ENUMERATE_STOP", 39: "ENUMERATE", 40: "OPEN_DEVICE",
    41: "CLOSE_DEVICE", 42: "OPEN_STATUS", 43: "RESET_BT",
}
STATUS = {
    0: "riError", 1: "riComplete", 2: "riStartSuccess", 3: "riCloseInteraction",
    4: "riPing", 5: "riPingReply", 6: "riCloseInteractionSuccess",
    101: "riNoDeviceConnected", 102: "riMultipleDevices", 103: "riSingleDevice",
    104: "riOpeningDevice", 105: "riDeviceOpenSuccess", 106: "riDeviceOpenFail",
}


def rv(b, i):
    v = s = 0
    start = i
    while i < len(b):
        c = b[i]
        i += 1
        v |= (c & 0x7F) << s
        if not c & 0x80:
            return v, i - start
        s += 7
        if s > 63:
            raise ValueError("varint")
    raise ValueError("eof")


def tree(b, depth=0):
    out = []
    i = 0
    while i < len(b):
        try:
            tag, n = rv(b, i)
        except ValueError:
            out.append("  " * depth + f"<trunc {len(b)-i}b>")
            break
        i += n
        f, wt = tag >> 3, tag & 7
        if wt == 0:
            try:
                v, n = rv(b, i)
            except ValueError:
                out.append("  " * depth + f"f{f}<trunc-varint>")
                break
            i += n
            name = ""
            if f == 60:
                name = f"={METHOD_ACTIONS.get(v, '?')}"
            elif f == 6:
                name = f"={STATUS.get(v, '?')}"
            out.append("  " * depth + f"f{f}{name}={v}")
        elif wt == 2:
            try:
                l, n = rv(b, i)
            except ValueError:
                out.append("  " * depth + f"f{f}<trunc-len>")
                break
            i += n
            sub = b[i:i + l]
            i += l
            if f == 9 or f == 10:  # device / deviceList: try nested
                out.append("  " * depth + f"f{f}:[" + tree(sub, depth + 1).replace("\n", " ") + "]")
            else:
                try:
                    txt = sub.decode("utf-8")
                    out.append("  " * depth + f"f{f}={txt!r}")
                except UnicodeDecodeError:
                    out.append("  " * depth + f"f{f}<b {len(sub)}>")
        elif wt == 5:
            i += 4
            out.append("  " * depth + f"f{f}<f32>")
        elif wt == 1:
            i += 8
            out.append("  " * depth + f"f{f}<f64>")
        else:
            out.append("  " * depth + f"f{f}<wt{wt}>")
            break
    return "\n".join(out)


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "ds-bridge-wire.log"
    for line in open(path):
        line = line.strip()
        if not line or line.startswith("==="):
            continue
        parts = line.split(" ", 2)
        if len(parts) < 3:
            continue
        direction, n, hexs = parts
        body = hexs if direction == "RX-PT" else None
        if direction == "TX":
            # strip [u32 len] prefix
            data = bytes.fromhex(hexs)
            ln = int.from_bytes(data[:4], "little")
            body_hex = data[4:4 + ln].hex()
        elif direction == "RX":
            continue
        else:
            body_hex = body
        t = tree(bytes.fromhex(body_hex))
        print(f"--- {direction} {n}")
        print(t)


if __name__ == "__main__":
    main()