# Cricut Design Space bridge protobuf definitions

Reconstructed `.proto` definitions for the Design Space app ↔ bridge-plugin
protocol (namespace `T.NativeModel.Bridge.PB*` / `T.NativeModel.PB*`), plus the
`NativePathOperation` and `NativeLocalData` plugin namespaces.

## Where these came from

1. **Original `.proto` files: not found.**
   - Searched `/Volumes/LaCie` (agents-backup, APE GL, daisy, docs, en cours,
     IT, telmi4h700) for archives containing `proto`/`cricket`/`windows`/
     `cricut`/`design space`. The only Cricut artifacts are installer copies
     (`IT/cricut_archive/*.dmg|zip|exe`, all *macOS* installers — no Windows
     app, hence no DLL with embedded `.proto` sources) and
     `agents-backup/2026-12-24/projects/cricut_deploy/` (logs, captures,
     reference repos).
   - The Mac plugin binaries
     (`Cricut Design Space.app/Contents/Resources/plugins/{device-common,
     cricut-device-io,plugin-vulcan,path-operation,device-common-next,...}`)
     contain compiled protobuf descriptors (`google/protobuf/descriptor.proto`,
     `NativeModel.Bridge.proto`, `NativeModel.Machines.proto` … file names as
     strings) but **no readable `.proto` source text** — the descriptors are
     serialized, not textual.
   - One exception: the FreeKnife/slicebug repo (https://github.com/OddPig/FreeKnife,
     found under
     `agents-backup/.../cricut_deploy/ref/FreeKnife/slicebug/protobufs/`)
     carries three community-reverse-engineered `.proto` files
     (`Bridge.proto`, `NativeModel.proto`, `CriGeo.proto`). They are **partial**
     (PBCommonBridge with ~10 of its ~140 fields) and use a different package
     layout, so they are kept verbatim in `reference-slicebug/` for
     cross-checking only, not as the primary source.

2. **Primary source: the generated protobuf JS in the app bundle**
   (`/tmp/orig-extract/design-space-app/`, extracted from `app.asar`):
   - `chunk-DFowBT-7.js` — all `T.NativeModel.Bridge.PB*` and
     `T.NativeModel.PB*` message classes (149 classes) and the enum tables.
   - `main.js` — `NativePathOperation.*` and `NativeLocalData.*` messages.

   Each message class has `encode`/`decode`/`verify` functions that are the
   ground truth for the wire protocol: the writer call `uint32(N)` writes the
   full tag, so `field = N >> 3`, `wiretype = N & 7`;
   `int32/uint32/sint*/bool/enum → varint`, `double → fixed64`,
   `float → fixed32`, `string/bytes/message → length-delimited`. Field names
   come from the `decode` switch (`case <field>: ... obj.<name>=...`) and the
   `encode` property accesses; repeated fields from `.push(...)` / length
   loops; map fields from the nested key/value decode loop
   (`bluetoothNameToMachineType` is `map<string, PBMachineType>`).

   The extraction was validated field-by-field against the PBCommonBridge table
   in `docs/bridge-protocol.md` of the cricut-maker-driver repo
   (https://github.com/berthy456/cricut-maker-driver):
   all 102 documented field numbers/names match; the reconstruction adds 14
   fields the doc table omits (device 9/10, deviceList, logs 36, firmwareFile
   71, firmwareUpdateConfig 78, devicePathPayload 92, name 58, etc. — see
   `bridge.proto`).

## Files

| file | contents |
|---|---|
| `enums.proto` | 53 enums (PBMachineType, PBMachineFamily, PBToolType, PBArtType, PBConnectionType, PBInteractionStatus (316 values), PBMethodAction, force/pressure enums, …) |
| `bridge.proto` | `PBCommonBridge` envelope (116 decoded fields incl. the map) + wire-facing machine control: `PBAck`, `PBSetMachineState`, `PBDrawVectors`, `PBDrawVector`, `PBMachineInterface(State)`, `PBGetFullStatus`, `PBRawCommandRequestResponse`, `PBCommandLog(s)`, `PBNotificationBridge`, `PBLog`, accessory/CPR messages, `PBWebRequest`, `PBState`, `PBSpeedValues`, `PBMachineStatus` |
| `device.proto` | `PBCricutDeviceSerialized` (58 fields) + enumeration/hello/machine-state: `PBMachineInformationBridge`, `PBMachineMode`, `PBMachineDefaultState(s)`, `PBDevicesHello/ResponseRequest`, `PBConnectionDiagnosticInfo`, `PBConnectionSelfHealInfo`, `PBMatLoadDeviceState`, `PBPathSortingConfig`, `NearestNeigborConfig`, `RecursiveMSTTSPConfig`, … |
| `tools.proto` | `PBToolInfo`, `PBToolLocation`, `PBPressureTableRow`, `PBCommonTool(Cut)`, `PBSpeedGroup`, `PBToolSetting(s)`, the whole `PBForce*`/`PBPressure*`/`PBTheta*`/`PBBacklash*` force-gauge group, `PBZorroOriginCommand`, `PBEEasyPressClassOriginCommand`, `PBMorphOriginCommand`, `PBWritePressTemp`, `PBSet/GetFanSettings`, `PBSetPlatformSequence`, `PBCustomerTheta`, sensor/diagnostic messages |
| `progress.proto` | `PBProgress` (53 fields), `RecoveryData`, `PBMatCutExecutionPlan`, `PBMatCutGroupExecution`, calibration/test-cut/fiducial messages, sorting-distance and margin messages |
| `path.proto` | `PBMatPathData` (38 fields), `PBPathSplitData`, `PBMatFiducialData`, `PathData`/`TraceImageData`/`PathResult`/`SliceResult`, SVG/path types, and the `NativePathOperation` request/response messages (`PBPathOperationInteractionMessage`, weld/slice/transform/trace/encrypt/decrypt/parse-path …) |
| `localdata.proto` | `NativeLocalData` plugin messages (canvas/file/image/font store) — family-agnostic, included for completeness |
| `geometry.proto` | shared `NativeModel` types: `PBPoint`, `PBSize`, `PBRect`, `PBMatrix(24)`, `PBTool`, `PBUserSettings(7)`, `PBAllMaterialSettings`, `PBAnalyticMachineSummary`, `PBMachineFirmwareValuesApi`, … |
| `firmware.proto` | `PBFirmwareBridge`, `PBFirmwareVersion`, `PBFirmwareUpdateOption(Config)`, `PBCommandTimeoutsConfig` |
| `reference-slicebug/` | the three FreeKnife/slicebug community `.proto` files, copied verbatim from the LaCie backup |

Caveats: fields whose decode block did not reveal a scalar type are emitted as
`bytes` with a `// unconfirmed` comment; enum-typed fields are emitted with
their enum name only where the field name/verify function proves it, otherwise
`int32`. Negative enum members (e.g. `HYDROGEN_MT = -1`) are real; proto3
requires a zero-valued first member, so a synthetic `UNKNOWN = 0` is added to
enums whose source had no zero member.

## Per machine family

The protocol is **one shared message set for all families** — there are no
per-family message variants. Family behaviour is selected at runtime by
`PBCricutDeviceSerialized.deviceTypeEnum` (PBMachineType),
`.connectionType` (PBConnectionType), `.machineClass`, and by the app-side
`machineFamilyEnum` (PBMachineFamily) / `bridgeType` (BIFROST/CNV2/ODM) tables.
Evidence in the app code:

- **PBMachineType** (device.proto `deviceTypeEnum`, 71 values) splits:
  - *Legacy Bluetooth-classic families*: `V1_MT(1)` (Maker/Voyager era),
    `EXPRESSION_MT(2)`, `CREATE_MT(3)`, `EXPRESSION2_MT(4)`, `MINI_MT(5)`
    (Joy/Explore/Vinyl), `ZORRO_MT(7)`/`HELIUM*`/`WARRO` (plotters),
    `SMARTIES_MT(-98)`, `BLUETOOTH_MODULE_MT(-99)` (the BT-05 module).
  - *Newer families*: `ATHENA_MT(11)` (Explore 2/Air-era, first BLE+camera
    family), `CUPID_MT(12)`/`CUPIDXL_MT(19)`, `MORPHEUS_MT(13)`,
    `SCAMANDER_MT(14)`, `VOLDEMORT_MT(15)`, `ZEUS_MT(16)`,
    `INCREDIBOY_MT(17)`/`UNDERMINER_MT(18)`, `DUMBLEDORE_MT(20)`,
    `PSYCHE_MT(21)`, `NEWT_MT(22)`, `RIDDLE_MT(23)`, `GANDALF_MT(24)`,
    `EROS_MT(25)`, `GEMINI_MT(26)`, `SCOUT_MT(27)`, `TITAN_MT(28)`,
    `RANGER_MT(29)`, `SPRITE_MT(30)`, `VOYAGER_MT(31)`, plus `LOKI_*`
    mock devices and `HYDROGEN*` (EasyPress) — with `LOKI_*` mocks gated by
    `DH_MACHINES_*_MOCK` feature flags.
- **PBMachineFamily** (enums.proto, app-side grouping): `EXPLORE_FAMILY(0)`,
  `MAKER_FAMILY(1)`, `CUPID_FAMILY(2)`, `EASY_PRESS2_FAMILY(3)`,
  `MORPHEUS_FAMILY(4)`, `SCAMANDER(5)`, `VOLDEMORT(6)`, `ROOTBEER(7)`,
  `VULCAN(8)`, `ZEUS(9)`, `BROOKLYN(10)`, `ATMOSPHERE(11)`, `MARS_FAMILY(12)`,
  `DUMBLEDORE(20)`, `PSYCHE(21)`, `NEWT(22)`, `RIDDLE(23)`, `GANDALF(24)`,
  `EROS(25)`, `GEMINI(26)`, `SCOUT(27)`, `TITAN(28)`, `HYDROGEN(29/30)`,
  `VOYAGER(31)`, `DTF_FAMILY(1000)`. The app switches on it
  (`isCupidOrMars`, `isBottomLeftOriginMachine` = Morpheus, etc.) to pick
  connection troubleshooting flows — Bluetooth-only for Cupid/Mars/Psyche.
- **bridgeType** `BIFROST(0)/CNV2(1)/ODM(2)`: Bifrost (the Athena/Morpheus-era
  BLE bridge) uses a separate device-manager interaction-state stream
  (`bridgeType===Me.BIFROST` branch in the machine picker chunk); ODM
  (third-party, e.g. Partner/White-label machines) skips the normal connect
  flow. CNV2 is the converter-board family.
- **Force/pressure machines** (the `PBForce*`, `PBPressureTable*`,
  `PBPressureTableRow`, `PBTheta*`, `PBBacklash*`, `PBCutSquaresToAdjustPressure`
  messages in tools.proto/progress.proto): used by the force-sensing heads of
  the newer families (Cupid XL, Mars, Morpheus, Psyche, Newt, Riddle,
  Dumbledore, Gandalf, Eros, Gemini/Scout era). Evidence: `PBForceGaugeVendorType`
  vendor IDs, `riPTCC*` interaction codes (PTCC = pressure/tool calibration
  flow: fiducial → test cut → calibration cut → confirmation cut → commit),
  `riCPR*` codes (cartridge pressure read), and `PBCommonBridge` fields
  `forceGaugeSettings(84)`, `forceGaugeHistoryItem(91)`, `forceGaugeHistories(93)`,
  `forceAccessoryType(81)`, `matType(83)`, `thetaBias(121)`,
  `athenaHomeThetaResult(108)`, `backlashExecution(100)` that only those
  families populate.
- **Heat-press / plotter families**: `PBEasyPress*`/`PBWritePressTemp`/
  `PBHeatingPressInfo` (EasyPress/Hydrogen), `PBZorroOriginCommand`,
  `PBMorphOriginCommand`, `PBSetPlatformSequence`, `PBSet/GetFanSettings`
  (Zorro/Morph cutters & plotters), `PBEEasyPressClassOriginCommand`.
- **Maker/Maker-11 (reference for this driver)**: classic Bluetooth
  (`BLUETOOTH_CT`), `V1_MT`-class deviceTypeEnum, no fiducial/camera flow
  (calibration messages never populated), no force gauge. It speaks exactly
  the messages in bridge.proto + device.proto + progress.proto + path.proto
  above; the newer families add only *field population* differences inside the
  same messages (plus IP-TCP/BLE transport below the bridge).
- **Path operation & local data**: identical message sets for every family —
  the `CricutPathOperation`/`CricutLocalData` plugin binaries are shared.

## Provenance of each reconstruction detail

- Field numbers/names: `decode` switch cases + `encode` property names.
- Types: writer method names (`int32()`, `double()`, `string()`, `bytes()`,
  `bool()`, `Message.decode()`); wiretype cross-check from `if(f!==N)break`.
- Enums: pbjs enum tables (`e[t[0]=`NAME`]=V`) and TS enum tables
  (`s[s.NAME=V]=`NAME``) in the same chunks.
- Validation: the PBCommonBridge table in `docs/bridge-protocol.md` of the
  cricut-maker-driver repo (https://github.com/berthy456/cricut-maker-driver),
  102/102 field numbers+names match, and the FreeKnife slicebug protos
  (subset cross-check).