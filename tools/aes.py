"""Minimal pure-Python AES-128/192/256 ECB (encrypt + decrypt).

Verified against FIPS-197 and NIST SP 800-38A test vectors.
State is held as four columns (st[c] = [row0..row3]) to keep the
AddRoundKey / ShiftRows indexing unambiguous.
"""

# Canonical AES S-box (row-major, SBOX[x]).
SBOX = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
]
SBOXI = {v: k for k, v in enumerate(SBOX)}


def _gmul(a, b):
    r = 0
    while b:
        if b & 1:
            r ^= a
        b >>= 1
        hi = a & 0x80
        a = (a << 1) & 0xFF
        if hi:
            a ^= 0x1B
    return r


def expand(key):
    """AES key schedule. Returns a list of Nb*(Nr+1) 32-bit words."""
    nk = len(key) // 4
    w = [int.from_bytes(key[4 * i:4 * i + 4], "big") for i in range(nk)]
    total = 4 * (nk + 7)
    rcon = 1
    for i in range(nk, total):
        t = w[i - 1]
        if i % nk == 0:
            tb = [(t >> 24) & 255, (t >> 16) & 255, (t >> 8) & 255, t & 255]
            tb = tb[1:] + tb[:1]                      # RotWord
            tb = [SBOX[b] for b in tb]                # SubWord
            tb[0] ^= rcon
            rcon = _gmul(rcon, 2)
            t = (tb[0] << 24) | (tb[1] << 16) | (tb[2] << 8) | tb[3]
        elif nk > 6 and i % nk == 4:
            tb = [(t >> 24) & 255, (t >> 16) & 255, (t >> 8) & 255, t & 255]
            tb = [SBOX[b] for b in tb]
            t = (tb[0] << 24) | (tb[1] << 16) | (tb[2] << 8) | tb[3]
        w.append(w[i - nk] ^ t)
    return w


def _nr(key):
    return {16: 10, 24: 12, 32: 14}[len(key)]


def _to_st(blk):
    return [list(blk[4 * c:4 * c + 4]) for c in range(4)]


def _to_bytes(st):
    return bytes(b for c in range(4) for b in st[c])


def _add_rk(st, w, rnd):
    for c in range(4):
        word = w[rnd * 4 + c]
        for r in range(4):
            st[c][r] ^= (word >> (8 * (3 - r))) & 0xFF


def _sub(st):
    for c in range(4):
        for r in range(4):
            st[c][r] = SBOX[st[c][r]]


def _invsub(st):
    for c in range(4):
        for r in range(4):
            st[c][r] = SBOXI[st[c][r]]


def _shift(st):
    return [[st[(c + r) % 4][r] for r in range(4)] for c in range(4)]


def _invshift(st):
    return [[st[(c - r) % 4][r] for r in range(4)] for c in range(4)]


def _mix(st):
    return [[
        _gmul(a[0], 2) ^ _gmul(a[1], 3) ^ a[2] ^ a[3],
        a[0] ^ _gmul(a[1], 2) ^ _gmul(a[2], 3) ^ a[3],
        a[0] ^ a[1] ^ _gmul(a[2], 2) ^ _gmul(a[3], 3),
        _gmul(a[0], 3) ^ a[1] ^ a[2] ^ _gmul(a[3], 2),
    ] for a in st]


def _invmix(st):
    return [[
        _gmul(a[0], 0x0e) ^ _gmul(a[1], 0x0b) ^ _gmul(a[2], 0x0d) ^ _gmul(a[3], 0x09),
        _gmul(a[0], 0x09) ^ _gmul(a[1], 0x0e) ^ _gmul(a[2], 0x0b) ^ _gmul(a[3], 0x0d),
        _gmul(a[0], 0x0d) ^ _gmul(a[1], 0x09) ^ _gmul(a[2], 0x0e) ^ _gmul(a[3], 0x0b),
        _gmul(a[0], 0x0b) ^ _gmul(a[1], 0x0d) ^ _gmul(a[2], 0x09) ^ _gmul(a[3], 0x0e),
    ] for a in st]


def _enc_blk(w, blk, nr):
    st = _to_st(blk)
    _add_rk(st, w, 0)
    for rnd in range(1, nr + 1):
        _sub(st)
        st = _shift(st)
        if rnd < nr:
            st = _mix(st)
        _add_rk(st, w, rnd)
    return _to_bytes(st)


def _dec_blk(w, blk, nr):
    st = _to_st(blk)
    _add_rk(st, w, nr)
    st = _invshift(st)
    _invsub(st)
    for rnd in range(nr - 1, 0, -1):
        _add_rk(st, w, rnd)
        st = _invmix(st)
        st = _invshift(st)
        _invsub(st)
    _add_rk(st, w, 0)
    return _to_bytes(st)


def ecb_encrypt(key, data):
    if len(data) % 16:
        raise ValueError("data must be a multiple of 16")
    w = expand(key)
    n = _nr(key)
    return b"".join(_enc_blk(w, data[i:i + 16], n) for i in range(0, len(data), 16))


def ecb_decrypt(key, data):
    if len(data) % 16:
        raise ValueError("data must be a multiple of 16")
    w = expand(key)
    n = _nr(key)
    return b"".join(_dec_blk(w, data[i:i + 16], n) for i in range(0, len(data), 16))


if __name__ == "__main__":
    # Self-test against FIPS-197 and NIST SP 800-38A.
    ok = True
    ok &= ecb_encrypt(bytes.fromhex("000102030405060708090a0b0c0d0e0f"),
                      bytes.fromhex("00112233445566778899aabbccddeeff")
                      ).hex() == "69c4e0d86a7b0430d8cdb78070b4c55a"
    ok &= ecb_encrypt(bytes(range(32)),
                      bytes.fromhex("00112233445566778899aabbccddeeff")
                      ).hex() == "8ea2b7ca516745bfeafc49904b496089"
    ok &= ecb_encrypt(bytes.fromhex("2b7e151628aed2a6abf7158809cf4f3c"),
                      bytes.fromhex("6bc1bee22e409f96e93d7e117393172a")
                      ).hex() == "3ad77bb40d7a3660a89ecaf32466ef97"
    ok &= ecb_encrypt(bytes.fromhex("603deb1015ca71be2b73aef0857d7781"
                                    "1f352c073b6108d72d9810a30914dff4"),
                      bytes.fromhex("6bc1bee22e409f96e93d7e117393172a")
                      ).hex() == "f3eed1bdb5d2a03c064b5a7e3db181f8"
    print("AES self-test:", "PASS" if ok else "FAIL")
