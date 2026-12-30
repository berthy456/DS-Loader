#!/usr/bin/env python3
"""Decode a Wireshark btspp JSON export (air2btspp-*.json) into machine frames.

Reassembles the RFCOMM/SPP byte stream per direction, splits frames, recovers
the session key from the c7/NEW_AES reply (KEK-decryptable), decrypts the
AES-256-ECB encrypted frames, and prints one line per frame.

Wire format observed in this capture (u8 lengths, NOT the u16 the Rust driver
uses -- see docs/joy-dump-analysis.md):

  plaintext frame : [u8 len][len-byte body]                      (len <= 0x7f)
  encrypted frame : [u8 0x80|n][n-byte AES-256-ECB ciphertext]   (n multiple of 16)
  decrypted block : [u8 len][len-byte body][zero pad][u8 checksum]
                    checksum = (len + sum(body)) & 0xff, stored at byte 15

Usage: python3 tools/decode-dump.py file.json [--all]
"""
import json
import sys
import os

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import aes

KEK = bytes([
    0x18, 0x40, 0x86, 0xc9, 0xcb, 0xb2, 0xe5, 0x1e, 0x00, 0x2c, 0x87, 0x8a,
    0x8b, 0x05, 0x38, 0xd9, 0xaa, 0x60, 0x36, 0x94, 0xdb, 0xc3, 0xdd, 0x83,
    0x55, 0x16, 0x21, 0xe2, 0xad, 0x37, 0xcd, 0x4c,
])

OPCODES = {
    0x21: "BEGIN_DRAW", 0x22: "END_DRAW", 0x11: "LOAD", 0x30: "SET_MACHINE_STATE",
    0x31: "GEOMETRY", 0x3e: "SPEED_REGISTER", 0x43: "MULTI_DRAW_VECTOR",
    0x60: "MACHINE_STATUS", 0x68: "ABORT", 0x71: "CLEAR_BUTTONS",
    0x72: "SET_LIGHTS", 0x73: "INTERFACE_STATE", 0x76: "ORIENT_BLADE",
    0x84: "UNLOAD_MAT", 0xb9: "READ_POSITION", 0xcf: "SEED_RANDOM",
    0xc7: "NEW_AES", 0xe5: "PRE_HANDSHAKE", 0x0a: "CLEAR_ERRORS",
    0xee: "SPEED_REGISTER_2", 0x12: "REQ_12", 0x77: "REQ_77", 0x03: "REQ_03",
    0xa0: "REQ_A0", 0x74: "REQ_74",
}


def opname(op):
    return OPCODES.get(op, f"0x{op:02x}")


def derive_key(reply):
    """c7 reply body = 48 bytes KEK ciphertext -> [offset][32-byte key][tail]."""
    for skip in (0, 2):
        if len(reply) < skip + 48:
            continue
        pt = aes.ecb_decrypt(KEK, reply[skip:skip + 48])
        off = pt[0]
        if 0 < off and off + 32 <= len(pt):
            return pt[off:off + 32]
    return None


def streams(path):
    d = json.load(open(path))
    pc = bytearray()
    mk = bytearray()
    for p in d:
        L = p["_source"]["layers"]
        data = (L.get("btspp", {}) or {}).get("btspp.data") or ""
        if not data:
            continue
        raw = bytes.fromhex(data.replace(":", ""))
        src = (L.get("bluetooth", {}) or {}).get("bluetooth.src") or ""
        (pc if src.startswith("00:00") else mk).extend(raw)
    return bytes(pc), bytes(mk)


def parse_plain(b, start=0):
    """[u8 len][body] frames. Returns (frames, end_offset)."""
    out = []
    i = start
    while i < len(b):
        n = b[i]
        if n == 0:
            i += 1
            continue
        if i + 1 + n > len(b):
            out.append((i, n, b[i + 1:], True))
            break
        out.append((i, n, b[i + 1:i + 1 + n], False))
        i += 1 + n
    return out, i


def parse_enc(b, start, key):
    """[u8 0x80|n][n ct] frames; decrypt each 16-byte block. Returns (frames, end)."""
    out = []
    i = start
    while i < len(b):
        h = b[i]
        if not (h & 0x80):
            break
        n = h & 0x7f
        if n == 0 or i + 1 + n > len(b):
            break
        ct = b[i + 1:i + 1 + n]
        try:
            pt = aes.ecb_decrypt(key, ct)
        except ValueError:
            pt = None
        out.append((i, h, pt, False))
        i += 1 + n
    return out, i


def block_body(pt):
    """Split a decrypted 16-byte block into (len, body, pad, checksum, ok).

    Decrypted block layout: [u8 len][len-byte body][pad][u8 checksum@15].
    Checksum = (sum of bytes 0..14) & 0xff. Pad is zero for PC requests but
    random/non-zero for MK replies, so the checksum must cover the pad too.
    """
    if pt is None or len(pt) < 16:
        return None
    n = pt[0]
    if n == 0 or n + 2 > 16:
        return None
    body = pt[1:1 + n]
    cksum = sum(pt[:15]) & 0xFF
    ok = pt[15] == cksum
    return n, body, pt[1 + n:15], pt[15], ok


def main():
    path = sys.argv[1] if len(sys.argv) > 1 else "air2btspp-stripped.json"
    show_all = "--all" in sys.argv
    pc, mk = streams(path)

    # Recover session key from the c7 reply in the MK stream.
    key = None
    mkf, _ = parse_plain(mk)
    for off, n, body, trunc in mkf:
        if n >= 48 and body[0] == 0x8b:  # c7 reply candidate
            key = derive_key(body)
            if key:
                break
    if key is None:
        # fallback: any 48-byte plaintext body
        for off, n, body, trunc in mkf:
            if n >= 48:
                key = derive_key(body)
                if key:
                    break
    if key is None:
        print("no session key recovered")
        return

    print(f"# PC stream {len(pc)} bytes, MK stream {len(mk)} bytes")
    print(f"# session key: {key.hex()}")
    print()

    for name, b in (("PC>MK", pc), ("MK>PC", mk)):
        i = 0
        # skip leading zero padding
        while i < len(b) and b[i] == 0:
            i += 1
        if i:
            print(f"# {name}: {i} bytes of leading zero padding")
        while i < len(b):
            h = b[i]
            if h & 0x80:
                # encrypted frame
                n = h & 0x7f
                if n == 0:
                    i += 1  # skip odd marker, resync
                    continue
                if i + 1 + n > len(b):
                    print(f"{name} @{i}: trailing enc hdr 0x{h:02x} n={n}")
                    break
                if n % 16 != 0:
                    # non-block-aligned (e.g. 0x91 n=17): skip and resync
                    print(f"{name} @{i:5d} ENC 0x{h:02x} n={n} (non-block-aligned, skipped)")
                    i += 1 + n
                    continue
                ct = b[i + 1:i + 1 + n]
                pt = aes.ecb_decrypt(key, ct)
                info = block_body(pt)
                if info:
                    ln, body, pad, ck, ok = info
                    padnote = "" if all(x == 0 for x in pad) else f" PAD={pad.hex()}"
                    oknote = "" if ok else f" CKSUM?exp={(sum(pt[:15]))&0xff:02x}"
                    print(f"{name} @{i:5d} ENC 0x{h:02x} [{opname(body[0])}] "
                          f"len={ln} {body.hex()}{padnote}{oknote}")
                else:
                    print(f"{name} @{i:5d} ENC 0x{h:02x} n={n} pt={pt.hex() if pt else '?'}")
                i += 1 + n
            else:
                # plaintext frame
                if h == 0:
                    i += 1
                    continue
                if i + 1 + h > len(b):
                    print(f"{name} @{i}: trunc plain len={h}")
                    break
                body = b[i + 1:i + 1 + h]
                if show_all or len(body) <= 64:
                    print(f"{name} @{i:5d} PLN        [{opname(body[0])}] "
                          f"len={h} {body.hex()}")
                else:
                    print(f"{name} @{i:5d} PLN        [{opname(body[0])}] "
                          f"len={h} {body[:32].hex()}...")
                i += 1 + h


if __name__ == "__main__":
    main()