# Cricut Joy Bluetooth Protocol — Capture Analysis

**Source:** `~/cricut-dumps/air2btspp-stripped.json` (714 packets, Wireshark btspp
export; serial/BT addresses stripped, PC = `00:00:00:00:00:00`).
**Tools:** `tools/decode-dump.py` (rewritten this session) + `tools/aes.py`
(pure-Python AES; the *decrypt* path had a bug, fixed and verified below).

The capture contains **two sessions**: a primary one (PC bytes 64–3900) with a
complete connect → material-config → cut sequence, and a secondary reconnection
(PC bytes 3906+) whose post-handshake frames are encrypted under a *second*
session key that this tooling does not yet extract. All analysis below is of the
first session.

---

## 1. Framing rules (established empirically, high confidence)

The SPP/RFCOMM byte stream (DLCI 2, UI control `0xef`) is reassembled per
direction, then parsed as a sequence of frames. **This capture uses 1-byte
lengths**, unlike the Rust reference driver (`frame.rs`) which uses `[u16 BE
len]` — see §7.

### Plaintext frame
```
[u8 length][ length bytes of body ]        (length ≤ 0x7f)
```
`body[0]` is the opcode. Used during the handshake and for the few frames the
firmware leaves in the clear.

### Encrypted frame
```
[u8 (0x80 | n)][ n bytes of AES-256-ECB ciphertext ]
```
- Bit 7 set ⇒ encrypted. `n = header & 0x7f` is the ciphertext length.
- This single rule explains every header seen: `0x90` (n=16, the normal case),
  `0x91` (n=17, anomaly), `0xb0` (n=48, the GEOMETRY frame), `0x80` (n=0).
- `n` is normally a multiple of 16 (1+ AES blocks).

### Decrypted block (payload inside each encrypted frame)
```
[u8 length][ length bytes of body ][ padding ][ u8 checksum ]
```
- `length` = body length; `body[0]` = opcode.
- `padding` fills the block: **all zero for PC→MK requests**, **random/non-zero
  for MK→PC replies**.
- `checksum` is the **last byte of the block** and equals
  `(sum of every preceding byte) & 0xff`.
  For a 16-byte block: `byte[15] == sum(bytes[0..14]) & 0xff`. Verified on
  PC requests (`04 60 00 00 00 … 64`, 0x04+0x60=0x64), MK replies (random pad
  included), and the 48-byte GEOMETRY block (`pt[47]=0x68 = sum(pt[0..46])`).
  *(Because the pad is inside the sum, this only reduces to `length + Σbody`
  when the pad is zero — i.e. for PC→MK.)*

---

## 2. Session-key recovery (NEW_AES / opcode `0xc7`)

1. PC→MK plaintext: `[0xc7][48 random bytes]`.
2. MK→PC plaintext: `[len=48][48-byte KEK ciphertext]`.
3. AES-256-**ECB**-decrypt those 48 bytes with the **KEK**
   `184086c9cbb2e51e002c878a8b0538d9aa603694dbc3dd83551621e2ad37cd4c`.
4. Plaintext layout is `[offset][32-byte session key][tail]`; the session key is
   bytes `offset .. offset+32`.

For this capture: `offset = 0x01`, and

```
session key = da7998bf744f7dae16aa75470900a261eda5a3de78d4b298ee7f7d0960d7c6bc
tail (unused) = a49ab977171f10251522e986355062
```

Validation: the first encrypted PC frame (MACHINE_STATUS) decrypts to
`04 60 00 00 00 | 00×10 | 64`, checksum `0x64 = 0x04+0x60` ✓.

> **AES note:** `tools/aes.py` passed FIPS-197 *encrypt* vectors but its
 *decrypt* path was wrong — `_dec_blk` dropped the `InvShiftRows` result
 (the function returns a new list; the old code called it without assigning the
 return value) and mis-ordered the final round. Fixed; round-trips for 16/24/32
 -byte keys and the SP 800-38A decrypt vectors now pass.

---

## 3. Connection / handshake (plaintext, PC→MK)

| # | Opcode | Bytes | Meaning |
|---|-----------|-------------------------------|---------|
| 1 | `0xe5` PRE_HANDSHAKE | `e5` + 62×`00` | connect / announce |
| 2 | `0xcf` SEED_RANDOM | `cf 84 10 2b` | random seed |
| 3 | `0x12` | `12 00 00 00` | (unknown req) |
| 4 | `0x77` | `77` | (unknown req) |
| 5 | `0x03` | `03` | (unknown req) |
| 6 | `0x60` MACHINE_STATUS | `60 00 00 00` | query status |
| 7 | `0xa0` ×6 | `a0 00 51/52/53/54`, `a0 00 a3`, `a0 00 9b` | **material queries** (§4a) |
| 8 | `0xb9` READ_POSITION | `b9` | read head position |
| 9 | `0xc7` NEW_AES | `c7` + 48 rand | establish session key |

Interleaved MK→PC plaintext replies: `e5 86` (pre-hs ack), a 16-byte seed echo
`d8 e2 9b 3a …`, `00 03 00 00 14 00`, `77 00 00 02 40`, `03 00 00 00 02`,
`60 6a 00 00 00 00 00 00 00` (status), `a0 00 51 …` (material replies),
`b9 40 0f fd ac bf 86 95 19` (position), then the 48-byte KEK blob. After the
`0xc7` exchange **all traffic is encrypted**.

---

## 4. MATERIAL configuration

### 4a. Material *query* — opcode `0xa0` (handshake phase, plaintext)

PC→MK (3 bytes): `a0 00 51` = `[0xa0][mat-id hi][mat-id lo]`
(ids queried: `0x0051, 0x0052, 0x0053, 0x0054, 0x00a3, 0x009b`).

MK→PC (11 bytes): `a0 00 51 00 00 00 00 00 00 00 00` = echoed id + 8 zero data
bytes. All materials report empty/default.

### 4b. Material *settings* — opcode `0xa1` (cut sequence, encrypted)

Immediately before BEGIN_DRAW the PC pushes four `0xa1` records. Each record is:

```
[0xa1][0x00][param-id][u32-be value]
```

| PC frame | bytes | param | value |
|----------|---------------------|-------|-------|
| @2040 | `a1 00 61 00 00 01 2c` | 0x61 | 300 |
| @2057 | `a1 00 86 00 00 01 2c` | 0x86 | 300 |
| @2074 | `a1 00 5e 00 00 00 96` | 0x5e | 150 |
| @2091 | `a1 00 83 00 00 00 96` | 0x83 | 150 |

**Machine reply:** the MK **echoes each `0xa1` record back verbatim**
(MK@1973 `a1 00 61 00 00 01 2c`, MK@1990 `a1 00 86 …`, MK@2025 `a1 00 83 …`;
the `0x5e` record's echo falls in a `0x91`-framed slot, §6), i.e. an ack by
repeat. The values 300/150 are consistent with per-tool cut parameters
(force/speed/pass class).

---

## 5. Cut-start sequence (encrypted, PC→MK) with machine ACKs

```
PC @1957  0x22 END_DRAW           22 00 00 00
PC @1974  0x30 SET_MACHINE_STATE  30 28 00 00 04 04 03 e8 03 e8 00 00 87
PC @1991  0xb0(n=48) ⇒ GEOMETRY   body = 0x31 + 8×float32:
                                   2.0, 0.4, 2.0, 0.4, 3.0, 38.67, 3.0, 38.67
PC @2040  0xa1 material params    (4 frames, §4b)
PC @2108  0x21 BEGIN_DRAW         21 00 00 00
PC @2142  0x76 ORIENT_BLADE       76 32 31 0d 23 00 00 00 3e
PC @2159  0x43 MULTI_DRAW_VECTOR  43 02 00 00 80 3e 75 3f 03 40
   ...    job runs; later 0x22/0x21 pairs, 0x68 ABORT @3757,
          0x72 SET_LIGHTS, 0x84 UNLOAD_MAT @3825, then re-connect (§6)
```

**Machine ACKs:** for each PC command the MK returns a 5-byte frame
`[0x00][ack'd-opcode][84 01 50 | 80 00 44 | ...]` whose 2nd byte matches the
command opcode — e.g. `00 22 84 01 50` (ack END_DRAW), `00 31 05 01 51` (ack
GEOMETRY), `00 21 84 01 50` (ack BEGIN_DRAW), `00 76 05 01 51` (ack ORIENT_BLADE),
`00 43 84 01 50` (ack MULTI_DRAW_VECTOR), plus `00 43 80 00 44/37/32` progress
frames. MACHINE_STATUS bytes progress `60 6a 00…` (idle) → `60 6a 01…`
(armed) → `60 08 01…` (cutting).

---

## 6. Anomalies / open questions

- **`0x91` frames (n=17):** 13 in the MK direction. 17 is not block-aligned and
  the first 16 bytes do not decrypt to a valid block, so these are *not* plain
  `[0x80|n][n·ct]` ECB frames. Likely a different mode (CBC/CTR) or a
  `[16-byte ct][1 trailing byte]` layout. The decoder skips them. One `0xa1`
  material ack (param `0x5e`) appears to live in such a frame.
- **`0xb0` GEOMETRY frame:** the only n=48 encrypted frame; carries opcode
  `0x31` (GEOMETRY) + 8 float32s. Field mapping (which float is width/height/
  margin) is unconfirmed. Checksum rule verified for this 48-byte case.
- **Desync region (PC @2177–2637):** after a stray `0x80` (n=0) header the
  decoder resyncs onto large "plaintext" frames (`0xa7`, `0x9c`, `0x25`, `0xb3`,
  `0xec`, `0xfe`, `0xd2`) that are almost certainly still ciphertext misread as
  lengths — a resync artifact, not real plaintext frames. (The `0x80`/n=0 header
  itself may be a keep-alive or a truncated frame.)
- **Second session (PC @3906+):** a full re-handshake with a fresh `0xc7`; its
  frames decrypt to garbage under the first key, confirming a second session key.
  The capture's MK side for it is incomplete, so this tooling does not extract
  that key.
- **Unknown opcodes:** `0x12`, `0x77`, `0x03` (handshake reqs), `0x74`, `0xa0`,
  `0xa1`, `0xb0`/`0x31`, and the `0x00` ACK frames are not in the supplied
  opcode table; interpretations above are inferred from context.

---

## 7. Framing vs the Rust reference driver

`~/cricut-maker-driver/src/frame.rs` uses `[u16 BE len]` for plaintext and
`[u16 BE (0x8000 | len)]` for encrypted frames, with the checksum as
`b[0]+b[1]+Σbody` in the last byte of a zero-padded block. This capture
demonstrably uses **`[u8 len]`** and **`[u8 (0x80|n)]`**, and the checksum covers
the *padding* as well (so it is `Σ(all preceding bytes)`, not just
`len+Σbody`). The "checksum in the last byte" concept matches; the length width,
header layout, and checksum coverage differ. The Rust driver's `block()`/
`plaintext()`/`encrypted()` would need a u8-length variant to talk to this
firmware.

---

## 8. Reproducing

```sh
python3 tools/decode-dump.py ~/cricut-dumps/air2btspp-stripped.json
```

Prints the ordered transcript for both directions: plaintext handshake frames,
encrypted frames decrypted to `[opcode] body` with pad/checksum annotations, the
`0xa0`/`0xa1` material exchange, and the cut sequence with machine ACKs.
`python3 tools/aes.py` runs the AES self-test.