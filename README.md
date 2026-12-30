# DS-Loader

Man-in-the-middle replacement for the `CricutDevice` plugin in Cricut Design
Space. DS spawns the plugin and talks to it over stdin/stdout using
`[u32 LE len][AES-256-ECB(PBCommonBridge)]` frames. The shipped binary answers
**-55 (kInvalidStartInteractionStatus) to everything** on this machine, so this
crate speaks the same protocol directly and presents the Maker to DS:

- serial `Q050621I0555`, MAC `80:4B:50:A8:12:3E`, name `Maker-123E`, typeId 11.

Deployed as `.../Cricut Design Space.app/Contents/Resources/plugins/device-common/CricutDevice`
(original backed up as `CricutDevice.orig`).

## Build / test

    cargo build --release
    ELECTRON_RUN_AS_NODE=1 "/Applications/Cricut Design Space.app/Contents/MacOS/Cricut Design Space" \
        tools/bridge-probe.js target/release/ds-bridge

`tools/bridge-probe.js` drives the bridge standalone (sends ma13/37/39/40/41
frames, prints STDOUT frames) — no Design Space needed.

Protocol notes and the full methodAction/error enum are in
`docs/bridge-protocol.md` of the cricut-maker-driver repo
(https://github.com/berthy456/cricut-maker-driver).