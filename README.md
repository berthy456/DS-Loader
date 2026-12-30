# DS-Loader

Man-in-the-middle replacement for the `CricutDevice` plugin in Cricut Design
Space. DS spawns the plugin and talks to it over stdin/stdout using
`[u32 LE len][AES-256-ECB(PBCommonBridge)]` frames. The shipped binary answers
**-55 (kInvalidStartInteractionStatus) to everything** on this machine, so this
crate speaks the same protocol directly and presents a Maker to DS:

- serial `Q050621I0555`, MAC `80:4B:50:A8:12:3E`, name `Maker-123E`, typeId 11.

## Install

1. Download the latest release asset for your platform:
   - macOS (universal binary): `ds-bridge` + `ds-bridge.sha256`
   - Windows (x64): `ds-bridge.exe` + `ds-bridge.exe.sha256`
2. Quit Cricut Design Space.
3. Replace the device plugin in the Design Space installation. First time
   only, back the original up (`CricutDevice.orig` / `CricutDevice.exe.orig`):

   | Design Space | plugin path |
   |---|---|
   | macOS 10.16 | `/Applications/Cricut Design Space.app/Contents/Resources/plugins/device-common/CricutDevice` |
   | macOS 9.81 | `/Applications/Cricut Design Space 9.81.app/Contents/Resources/plugins/device-common/CricutDevice` |
   | Windows | `<DS install dir>\resources\plugins\device-common\CricutDevice.exe` (unverified) |

4. macOS only — re-sign and clear quarantine (Gatekeeper rejects an unsigned
   replacement):

       codesign -s - --force "<plugin path>"
       xattr -cr "<plugin path>"

5. Launch Design Space. The wire log lands in
   `~/.cricut-design-space/ds-bridge-wire.log` (Windows: `%USERPROFILE%`).

To present a different machine, set `MAKER_SERIAL`, `MAKER_MAC`, `MAKER_NAME`,
`MAKER_TYPE` (deviceTypeEnum; 11 = Maker) as env vars on the plugin process.

## Compatibility

- **DS 10.16.114 (macOS)** — verified: connects, full simulated cut flow
  (material selection → load → GO → path data → progress → complete).
- **DS 9.81.98 (macOS)** — the bridge protocol is identical (all ri* statuses,
  envelope fields, device message match 10.16), so ds-bridge works unmodified.
  Caveat: the 9.81.98 build tested is a *beta01-environment* build whose update
  hosts (`beta01-*.cricut.com`, `software.cricut.com`) are now dead, so its
  splash screen stalls on the update check regardless of the plugin; `deploy/`
  carries the app-side patches (update-gate skip + endpoint redirect) that make
  it launch.
- **Windows** — CI builds `ds-bridge.exe` (x64, statically linked CRT via
  `.cargo/config.toml`). The plugin path above is unverified on a real Windows
  install; report back if it differs.

## Build / test

    cargo build --release
    ELECTRON_RUN_AS_NODE=1 "/Applications/Cricut Design Space.app/Contents/MacOS/Cricut Design Space" \
        tools/bridge-probe.js target/release/ds-bridge

`tools/bridge-probe.js` drives the bridge standalone (sends ma13/37/39/40/41
frames, prints STDOUT frames) — no Design Space needed.

Protocol notes and the full methodAction/error enum are in
`docs/bridge-protocol.md` of the cricut-maker-driver repo
(https://github.com/berthy456/cricut-maker-driver).