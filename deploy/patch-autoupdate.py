#!/usr/bin/env python3
"""Flip the auto-update flags in Cricut Design Space's app.asar.

Every replacement keeps the byte count, so the asar header offsets stay valid and the
archive is never repacked.
"""
import argparse
import mmap
import os
import re

UPDATE_RULES = [
    dict(label="AUTO_UPDATE_ENABLED",
         on=rb"AUTO_UPDATE_ENABLED\s*=\s*!0",
         off=rb"AUTO_UPDATE_ENABLED\s*=\s*!1",
         frm=b"!0", to=b"!1"),
    dict(label="AUTO_UPDATE_ENABLED (computed form)",
         on=rb"AUTO_UPDATE_ENABLED'\]=!!\[\]",
         off=rb"AUTO_UPDATE_ENABLED'\]=!1  ",
         frm=b"!![]", to=b"!1  "),
    dict(label="ARCHITECTURE_ENFORCED_UPDATED",
         on=rb"ARCHITECTURE_ENFORCED_UPDATED\s*=\s*!0",
         off=rb"ARCHITECTURE_ENFORCED_UPDATED\s*=\s*!1",
         frm=b"!0", to=b"!1"),
]

# The renderer builds its own AppConfig and then replaces it with the one the main process
# returns from appConfigSync, so the flag default alone does not reach the gate. This rule
# closes the gate itself: the single `FEATURE.AUTO_UPDATE_ENABLED||o||t` in the whole archive,
# where o is the environment-switch source and t is UpdateNow.
GATE_RULES = [
    dict(label="update gate",
         on=rb"AUTO_UPDATE_ENABLED\|\|\w\|\|\w",
         off=rb"AUTO_UPDATE_ENABLED&&!1  ",
         full=True, to=b"AUTO_UPDATE_ENABLED&&!1  "),
]

# LoggedInGuard has two branches. Offline it allows the route when the local-data store loads;
# online it asks the auth service and redirects to /welcome. This rule takes the offline branch
# unconditionally. The `url}});` prefix keeps it on the two guards: the same `if(!...online)`
# also appears twice in unrelated code.
OFFLINE_RULES = [
    dict(label="LoggedInGuard offline branch",
         on=rb"url\}\}\);if\(!this\._networkQuery\.online\)\{",
         off=rb"url\}\}\);if\(!0/\*={20}\*/\)\{",
         full=True, to=b"url}});if(!0/*====================*/){"),
]

# The app logs every bridge message, including the wire hex of each command, when this is on.
LOGGING_RULES = [
    dict(label="FULL_EXECUTABLE_LOGGING",
         on=rb"FULL_EXECUTABLE_LOGGING\s*=\s*!1",
         off=rb"FULL_EXECUTABLE_LOGGING\s*=\s*!0",
         frm=b"!1", to=b"!0"),
    dict(label="FULL_EXECUTABLE_LOGGING (computed form)",
         on=rb"FULL_EXECUTABLE_LOGGING'\]=!\[\]",
         off=rb"FULL_EXECUTABLE_LOGGING'\]=!0 ",
         frm=b"![]", to=b"!0 "),
]


# Every machine call turns an unauthenticated 403 into "this machine is locked", and a
# locked machine is listed as deactivated and refused. With no network at all the vendor's
# own offline branch resolves the machine from the local store instead. These rules take
# that branch when the server answers 403.
MACHINE_RULES = [
    dict(label="403 -> machine locked",
         on=rb"([a-zA-Z$_])\?\.isLocked\|\|\1\?\.status===403",
         off=rb"!1/\*{23}\*/",
         full=True, to=b"!1/*" + b"*" * 22 + b"*/"),
    # The banned machine's v2 machineinfo answer is 200 with isLocked:true (the v1 summary
    # answer is a 403 "This machine has been disabled", handled by the rule above). The
    # then-side of the same promise still reads isLocked and resolves the locked info, so
    # the machine stays deactivated even though the 403 branch is dead. This disables the
    # then-side too, in all three bundles that carry GetMachineInfo.
    dict(label="then isLocked -> pass",
         on=rb"([a-zA-Z$_])\?\.isLocked\?this\._resolveLockedMachineInfo\(\):",
         off=rb"!1/\*{7}\*/\?this\._resolveLockedMachineInfo\(\):",
         full=True, to=b"!1/*" + b"*" * 5 + b"*/?this._resolveLockedMachineInfo():"),
    # getRegisteredMachine is the gate every connect goes through:
    #   if (status === 404) reject({isRegistered: false})
    #   if (isLocked || status === 403) reject({status: 403, isLocked: true})   <- signed out
    #   if (status === 400 || UNIT_DEVICES_ENABLED) resolve({})                 <- the no-API answer
    #   throw
    # Signed out the 403 branch wins, isMachineRegistered() rejects, and the activation flow
    # reports activation.machineLocked -> the "Machine Deactivated" screen. This makes that
    # branch the vendor's own no-API answer, so isMachineRegistered() is true for any status
    # except 404.
    dict(label="registered 403 -> registered",
         on=rb"if\([a-z]\|\|[a-z]===403\)return Promise\.reject\(\{status:403,isLocked:!0\}\)",
         off=rb"if\(!0/\*+\*/\)return Promise\.resolve\(\{\}/\*+\*/\)",
         full=True, to=b"if(!0/" + b"*" * 10 + b"*/)return Promise.resolve({}/*" + b"*" * 12 + b"*/)"),
    # The canvas app reaches _initializeMachineSystem through the OOB CNV2 connection manager,
    # which calls it with t=false. With t=false _autoSelectMachine() only writes
    # NO_AVAILABLE_MACHINES_AT_THE_MOMENT and returns, so the registered machine is never
    # auto-connected. t=true is the picker's own path: it subscribes to the machine list and
    # runs autoSelectMachine().
    dict(label="OOB init -> full init",
         on=rb"initFromOob\(\)\{return L\(this,null,function\*\(\)\{this\._initializeMachineSystem\(!1\)\}\)\}",
         off=rb"initFromOob\(\)\{return L\(this,null,function\*\(\)\{this\._initializeMachineSystem\(!0\)\}\)\}",
         frm=b"!1", to=b"!0"),
]


# The home picker waits for homeMachineList$ — a combineLatest of the registered, the
# enumerated and the bifrost lists. The bridge refuses ma37 with -55, so enumeration never
# completes, homeMachineList$ never emits, the canvas never broadcasts UpdateRegisteredMachineList
# and the home modal spins forever. The vendor's own fast-load path (flag
# DH_HOME_MACHINE_PICKER_FAST_LOAD, "show the last known machine list at once ... without
# waiting for the first machine scan") races homeMachineList$ against the registered list,
# but the flag default is off and the server keeps it off. The first rule removes the flag
# check so the canvas always races — the picker gets its items as soon as the registered
# fetch answers, scan or no scan. The second rule flips the local default for the home-side
# cached-list shortcut (a no-op when the server answers the flag, harmless otherwise).
PICKER_RULES = [
    dict(label="picker fast-load always",
         on=rb"if\(!this\._isMachinePickerFastLoadEnabled\(\)\)return e;",
         off=rb"if\(!1/\*{33}\*/\)return e;",
         full=True, to=b"if(!1/*" + b"*" * 33 + b"*/)return e;"),
    dict(label="picker fast-load default",
         on=rb"this\.DH_HOME_MACHINE_PICKER_FAST_LOAD=!1",
         off=rb"this\.DH_HOME_MACHINE_PICKER_FAST_LOAD=!0",
         frm=b"!1", to=b"!0"),
]

# Virtual-button fix. The app computes the virtual LOAD/GO/PAUSE callbacks with
# a lodash get() over a 4-element path (bM$1(A$2({},s),cP$1) etc.), which walks
# s.virtualGo.virtualLoad... and always yields undefined — so the UI's button
# presses never reach the bridge (no 719/720 messages). Use the deviceOpen
# payload object directly: it carries the virtualGo/virtualLoad/virtualPause/
# resetPTCCalibration callbacks added by ConnectionMessageService.
VBTN_RULES = [
    dict(label="virtualButtons from payload (mat-cut)",
         on=rb"this\._virtualButtons=bM\$1\(A\$2\(\{\},s\),cP\$1\)",
         off=rb"this\._virtualButtons=s,",
         full=True, to=b"this._virtualButtons=s"),
    dict(label="virtualButtons from payload (calibration)",
         on=rb"this\._virtualButtons=bM\$1\(e,cP\$1\)",
         off=rb"this\._virtualButtons=e,",
         full=True, to=b"this._virtualButtons=e"),
    dict(label="store virtualButtons from payload",
         on=rb"this\._machineConnectionStore\.setVirtualButtons\(bM\(A\(\{\},l\),cP\)\)",
         off=rb"this\._machineConnectionStore\.setVirtualButtons\(l\),",
         full=True, to=b"this._machineConnectionStore.setVirtualButtons(l)"),
]

# Pricing-region fix. apis.cricut.com/pricing/v1 only accepts "cricut-us" and "cricut-ca";
# every other region slug (the app sends "cricut-fr" for French accounts) answers HTTP 400,
# so getDesignBySizePricingByRegion fails, CanvasPricingStateService logs
# "Price calculation failed" and the Create button shows the red refusal dot. Map every
# non-ca region to "us". Each site is `region:`cricut-${VAR}`` inside a pricing fetch.
# NOTE: `to` must be a NON-raw bytes literal so \x60 -> ` and \" -> " are interpreted by
# Python; patch_tree uses rule["to"] verbatim (full=True). An rb"..." `to` would paste the
# literal text \x60 / \" into the bundle and node --check rejects it.
PRICING_RULES = [
    dict(label="pricing region i", on=rb"region:\x60cricut-\$\{i\}\x60",
         to=b"region:\x60cricut-${\"ca\"===i?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region t", on=rb"region:\x60cricut-\$\{t\}\x60",
         to=b"region:\x60cricut-${\"ca\"===t?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region Z0", on=rb"region:\x60cricut-\$\{Z0\}\x60",
         to=b"region:\x60cricut-${\"ca\"===Z0?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region u0", on=rb"region:\x60cricut-\$\{u0\}\x60",
         to=b"region:\x60cricut-${\"ca\"===u0?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region l0", on=rb"region:\x60cricut-\$\{l0\.toLowerCase\(\)\}\x60",
         to=b"region:\x60cricut-${\"ca\"===l0.toLowerCase()?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region z0", on=rb"region:\x60cricut-\$\{z0\.toLowerCase\(\)\}\x60",
         to=b"region:\x60cricut-${\"ca\"===z0.toLowerCase()?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region o", on=rb"region:\x60cricut-\$\{o\}\x60",
         to=b"region:\x60cricut-${\"ca\"===o?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region ye", on=rb"region:\x60cricut-\$\{ye\.toLowerCase\(\)\}\x60",
         to=b"region:\x60cricut-${\"ca\"===ye.toLowerCase()?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region vt", on=rb"region:\x60cricut-\$\{vt\.toLowerCase\(\)\}\x60",
         to=b"region:\x60cricut-${\"ca\"===vt.toLowerCase()?\"ca\":\"us\"}\x60", full=True, skip_check=True),
    dict(label="pricing region c-inline",
         on=rb"region:\x60cricut-\$\{\(c\.apiUser\.userCountry\?\.countryCode\|\|\x60us\x60\)\.toLowerCase\(\)\}\x60",
         to=b"region:\x60cricut-${(\"ca\"===(c.apiUser.userCountry?.countryCode||\x60us\x60).toLowerCase()?\"ca\":\"us\")}\x60",
         full=True, skip_check=True),
    dict(label="pricing region s-inline",
         on=rb"region:\x60cricut-\$\{\(s\.apiUser\.userCountry\?\.countryCode\|\|\x60us\x60\)\.toLowerCase\(\)\}\x60",
         to=b"region:\x60cricut-${(\"ca\"===(s.apiUser.userCountry?.countryCode||\x60us\x60).toLowerCase()?\"ca\":\"us\")}\x60",
         full=True, skip_check=True),
]

# Cricut's own machine-connection logging. With these on the app logs the discovery and
# handshake steps it normally keeps to itself.
DIAGNOSTIC_FLAGS = [
    "DH_MACHINES_FORCE_CONNECTION_VERBOSE_LOGGING",
    "DH_MACHINES_EAGER_DISCOVERY",
    "DH_MACHINES_WAIT_FOR_UNDISCOVERED_MACHINE",
    # With both of these on, CricutDeviceIO drops to Debug level and every Bluetooth message
    # ("[btle]: adapter did update state", "discovered new device", …) reaches the perf-log.
    "DH_MACHINES_CDIO_LOGS",
    "DH_MACHINES_CDIO_LOGGING_TO_FILE",
]
DIAGNOSTIC_RULES = [
    dict(label=name,
         on=(name + "=!1").encode(),
         off=(name + "=!0").encode(),
         frm=b"!1", to=b"!0")
    for name in DIAGNOSTIC_FLAGS
]


# Observability only. Each hook records the app's own machine-connection decisions into
# window.__CD.L; the main-process shim reads that array back over the command file.
CD_HELPER = (b'window.__CD=window.__CD||{L:[],m(k,v){try{this.L.push(k+"="+JSON.stringify('
             b'v===void 0?null:v))}catch(e){this.L.push(k+"=x")}this.L.length>600&&this.L.splice(0,100)},'
             b's(k,v){this[k]=v}};')

CD_CHUNK = "design-space-app/chunk-DFowBT-7.js"
CD_MAIN = "design-space-app/main.js"

CD_PAIRS = [
    ("cd helper", CD_CHUNK,
     b'import{a as E$1,d as K,f as L,i as D,l as I,n as B,p as M,r as C$1,s as G$1,t as A}'
     b'from"./chunk-CB8wB5og.js";',
     b'import{a as E$1,d as K,f as L,i as D,l as I,n as B,p as M,r as C$1,s as G$1,t as A}'
     b'from"./chunk-CB8wB5og.js";' + CD_HELPER),

    ("init machine system", CD_CHUNK,
     b'_initializeMachineSystem(t=!0){if(this.isInitialized){',
     b'_initializeMachineSystem(t=!0){window.__CD&&(window.__CD.m("init",t),window.__CD.s("svc",this));'
     b'if(this.isInitialized){'),

    ("subsystem ready gate", CD_MAIN,
     b'get machineSubsystemReady$(){return b0.pipe(pT$3(y.url),'
     b'rw$1(Q=>Q!==`/`&&!Q.startsWith(`/setup`)),Ze$6(()=>!0))}',
     b'get machineSubsystemReady$(){return window.__CD&&window.__CD.m("route",y.url),b0.pipe(pT$3(y.url),'
     b'rw$1(Q=>Q!==`/`&&!Q.startsWith(`/setup`)),Ze$6(()=>(window.__CD&&window.__CD.m("ready",y.url),!0)))}'),

    ("connection state", CD_CHUNK,
     b'_updateNotSelectedMachineState(t){this._connectionStateWriter.set(t)}',
     b'_updateNotSelectedMachineState(t){window.__CD&&window.__CD.m("state",t);'
     b'this._connectionStateWriter.set(t)}'),

    ("enumerable list", CD_CHUNK,
     b'setMachinesList(t){this._store.update({enumerableMachines:t,hasEnumeratedMachinesOnce:!0})}',
     b'setMachinesList(t){window.__CD&&window.__CD.m("enum",t&&t.length);'
     b'this._store.update({enumerableMachines:t,hasEnumeratedMachinesOnce:!0})}'),

    ("auto select", CD_CHUNK,
     b'autoSelectMachine(t){return L(this,null,function*(){',
     b'autoSelectMachine(t){return window.__CD&&window.__CD.m("autoSel",t&&t.length),L(this,null,function*(){'),

    ("auto select passive", CD_CHUNK,
     b'autoSelectMachinePassive(t){return L(this,null,function*(){',
     b'autoSelectMachinePassive(t){return window.__CD&&window.__CD.m("autoPassive",t&&t.length),'
     b'L(this,null,function*(){'),

    ("availability check", CD_CHUNK,
     b'checkMachineAvailability(t,e){if(!e&&',
     b'checkMachineAvailability(t,e){window.__CD&&window.__CD.m("avail",[t&&t.length,e]);if(!e&&'),

    ("picker init branch", CD_CHUNK,
     b'_autoSelectMachine(t){if(!t){',
     b'_autoSelectMachine(t){window.__CD&&window.__CD.m("auto",!!t);if(!t){'),

    ("connected device", CD_CHUNK,
     b'setConnectedDevice(t){this._store.update({device:t})}',
     b'setConnectedDevice(t){window.__CD&&window.__CD.m("device",t&&t.deviceTypeEnum);'
     b'this._store.update({device:t})}'),

    ("enumeration request", CD_CHUNK,
     b'getDefaultEnumerableDeviceList(c=3){let t=c,',
     b'getDefaultEnumerableDeviceList(c=3){window.__CD&&window.__CD.m("enumList",c);let t=c,'),

    ("enumeration method action", CD_CHUNK,
     b'_requestEnumerableDevices(){return this._methodActionsService.requestEnumerableDeviceList(),',
     b'_requestEnumerableDevices(){return window.__CD&&window.__CD.m("reqEnum",1),'
     b'this._methodActionsService.requestEnumerableDeviceList(),'),

    ("registered machines fetch", CD_CHUNK,
     b'updateRegisteredMachines(t){return L(this,null,function*(){try{let[e,i]='
     b'yield this._registeredMachinesService.getRegisteredMachines(t);this._store.update(',
     b'updateRegisteredMachines(t){return L(this,null,function*(){window.__CD&&(window.__CD.m("regEnter",1),'
     b'window.__CD.s("store",this._store));try{let[e,i]='
     b'yield this._registeredMachinesService.getRegisteredMachines(t);'
     b'window.__CD&&window.__CD.m("regOK",e&&e.length),this._store.update('),

    ("bridge status", CD_CHUNK,
     b'_startMessageQueue(){this._processStatus$.subscribe(c=>{if(c===Ei.Running)',
     b'_startMessageQueue(){this._processStatus$.subscribe(c=>{window.__CD&&window.__CD.m("bridge",c);'
     b'if(c===Ei.Running)'),

    ("bridge process up", CD_CHUNK,
     b'this._currentPid=yield this._machineInteractionsAdapter.startBridgeProcess('
     b'this._getInitialDeviceMessage(c)),this._processStatus$.next(Ei.Running)',
     b'this._currentPid=yield this._machineInteractionsAdapter.startBridgeProcess('
     b'this._getInitialDeviceMessage(c)),window.__CD&&window.__CD.m("bridgeUp",this._currentPid),'
     b'this._processStatus$.next(Ei.Running)'),

    ("enumeration waits on bridge", CD_CHUNK,
     b'_waitTillBridgeProcessStart(){return this._bridgeCommunicationService.processStatus$'
     b'.pipe(rw$1(c=>c===Ei.Running))}',
     b'_waitTillBridgeProcessStart(){return window.__CD&&window.__CD.m("waitBridge",'
     b'this._bridgeCommunicationService.processStatus$.value),this._bridgeCommunicationService.processStatus$'
     b'.pipe(rw$1(c=>c===Ei.Running))}'),

    ("enumeration start action", CD_CHUNK,
     b'_waitForEnumerationStart(){return this._inquiryRunning=!0,',
     b'_waitForEnumerationStart(){return window.__CD&&window.__CD.m("enumStart",1),this._inquiryRunning=!0,'),

    ("bridge start failure", CD_CHUNK,
     b'catch(c){if(this._logger.error(`Error Starting Bridge Process`,c),'
     b'this._processStatus$.next(Ei.NotStarted),',
     b'catch(c){if(window.__CD&&window.__CD.m("bridgeErr",String(c&&c.message)),'
     b'this._logger.error(`Error Starting Bridge Process`,c),this._processStatus$.next(Ei.NotStarted),'),

    # What the app sends to the bridge and what the bridge answers: the methodAction
    # code, the interaction status, or the error code, plus the message keys so a
    # missing device field is visible.
    ("bridge send", CD_CHUNK,
     b'_sendMessage(c){this._logRequestMessage(c),',
     b'_sendMessage(c){window.__CD&&window.__CD.m("snd",c&&(c.methodAction!==void 0?"ma"+c.methodAction:'
     b'(c.status!==void 0?"st"+c.status:(c.interaction!==void 0?"in"+c.interaction:'
     b'Object.keys(c).slice(0,4).join("|"))))),this._logRequestMessage(c),'),

    # The anchor includes the preceding call so the replacement is not itself a match
    # (the bare "_logResponse..., _messageStream$.next" tail would re-match forever).
    ("bridge recv", CD_CHUNK,
     b'this._logInteractionCorrelation(t.processId),this._logResponse(t.processId,t),this._zone.run(()=>this._messageStream$.next(t))',
     b'this._logInteractionCorrelation(t.processId),'
     b'window.__CD&&window.__CD.m("rx",t&&(t.methodAction!==void 0?"ma"+t.methodAction:'
     b'(t.status!==void 0?"st"+t.status:(t.bridgeError!==void 0?"be"+t.bridgeError:'
     b'(t.device!==void 0?"dev":Object.keys(t).slice(0,4).join("|")))))),'
     b'this._logResponse(t.processId,t),this._zone.run(()=>this._messageStream$.next(t))'),

    ("connect start", CD_CHUNK,
     b'startMachineConnectionInteraction(t,e,i){let{messageStream:r,sendMessage:a}=this._start(x.riOPENDEVICEInteraction,i);',
     b'startMachineConnectionInteraction(t,e,i){window.__CD&&window.__CD.m("connStart",'
     b't&&t.serial?t.serial:typeof t=="object"&&t?Object.keys(t).slice(0,4).join("|"):String(t));'
     b'let{messageStream:r,sendMessage:a}=this._start(x.riOPENDEVICEInteraction,i);'),

    ("discovery results", CD_CHUNK,
     b'_processDevicesWithMachineFamily(c){return this._machineFamilyListService.machineFamilyList$',
     b'_processDevicesWithMachineFamily(c){window.__CD&&window.__CD.m("devProc",c&&c.length);'
     b'return this._machineFamilyListService.machineFamilyList$'),

    ("picker items", CD_CHUNK,
     b'_registeredMachinesToSelectionItem(c){return c.map(t=>{',
     b'_registeredMachinesToSelectionItem(c){window.__CD&&window.__CD.m("pickItems",c&&c.length);'
     b'return c.map(t=>{'),

    # The live store is the closure copy of updateRegisteredMachines (the class copy above
    # is not what the canvas runs). Hook it too, and capture the state object.
    ("registered fetch live", CD_CHUNK,
     b'updateRegisteredMachines(i){return L(this,null,function*(){try{let[r,a]='
     b'yield t().getRegisteredMachines(i);',
     b'updateRegisteredMachines(i){return L(this,null,function*(){'
     b'window.__CD&&(window.__CD.m("regEnter2",1),window.__CD.s("store2",s));'
     b'try{let[r,a]=yield t().getRegisteredMachines(i);'),
]

OBSERVE_RULES = [
    dict(label=label,
         on=re.escape(before),
         off=re.escape(after) if label != "cd helper" else b"\x00never\x00",
         full=True, to=after,
         skip_check=(label == "cd helper"))
    for label, _file, before, after in CD_PAIRS
]


def asar_path(app):
    return os.path.join(app, "Contents", "Resources", "app.asar")


def js_files(root):
    for dirpath, _, names in os.walk(root):
        for name in names:
            if name.endswith(".js"):
                yield os.path.join(dirpath, name)


def patch_tree(root, rules, check):
    """Same rules over an extracted tree, one file at a time."""
    flipped = {rule["label"]: 0 for rule in rules}
    left = {rule["label"]: 0 for rule in rules}
    off = {rule["label"]: 0 for rule in rules}
    changed = []
    for path in js_files(root):
        with open(path, "rb") as handle:
            buf = handle.read()
        out = buf
        for rule in rules:
            if not check:
                def repl(match, rule=rule):
                    if rule.get("full"):
                        return rule["to"]
                    return match.group(0).replace(rule["frm"], rule["to"])
                out, n = re.subn(rule["on"], repl, out)
                flipped[rule["label"]] += n
            if rule.get("skip_check"):
                continue
            left[rule["label"]] += len(re.findall(rule["on"], out))
            off[rule["label"]] += len(re.findall(rule["off"], out))
        if not check and out != buf:
            with open(path, "wb") as handle:
                handle.write(out)
            changed.append(path)
    for rule in rules:
        print("%-32s on=%d off=%d flipped=%d"
              % (rule["label"], left[rule["label"]], off[rule["label"]], flipped[rule["label"]]))
    if not check:
        # build-deploy.sh runs node --check over this list: a rule that breaks a bundle
        # otherwise only shows up as an app that starts and renders nothing.
        with open(os.path.join(root, ".patched-files"), "w") as handle:
            handle.write("\n".join(changed) + "\n")
        print("patched %d file(s)" % len(changed))
    return 0 if not any(left.values()) else 1


def report(buf, rules):
    for rule in rules:
        print("%-32s on=%d off=%d" % (
            rule["label"],
            len(re.findall(rule["on"], buf)),
            len(re.findall(rule["off"], buf))))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("app", nargs="?", default="/Applications/Cricut Design Space.app")
    ap.add_argument("--tree", metavar="DIR",
                    help="patch an extracted asar tree instead of an installed app")
    ap.add_argument("--check", action="store_true", help="report only")
    ap.add_argument("--logging", action="store_true",
                    help="also turn on FULL_EXECUTABLE_LOGGING (the app logs each wire command as hex)")
    ap.add_argument("--offline", action="store_true",
                    help="also force LoggedInGuard down its offline branch")
    ap.add_argument("--unlock", action="store_true",
                    help="also stop a 403 from marking the machine locked")
    ap.add_argument("--diagnostics", action="store_true",
                    help="also turn on Cricut's own verbose machine-connection logging")
    ap.add_argument("--observe", action="store_true",
                    help="also record the machine-connection decisions into window.__CD (--tree only)")
    ap.add_argument("--fastload", action="store_true",
                    help="also make the home picker race the registered list without waiting for a scan")
    ap.add_argument("--vbtn", action="store_true",
                    help="also make the virtual LOAD/GO buttons pass their callbacks through (ds-bridge)")
    args = ap.parse_args()

    rules = (UPDATE_RULES + GATE_RULES + PRICING_RULES
             + (LOGGING_RULES if args.logging else [])
             + (OFFLINE_RULES if args.offline else [])
             + (MACHINE_RULES if args.unlock else [])
             + (DIAGNOSTIC_RULES if args.diagnostics else [])
             + (PICKER_RULES if args.fastload else [])
             + (VBTN_RULES if args.vbtn else [])
             + (OBSERVE_RULES if args.observe else []))

    if args.observe and not args.tree:
        # the observe hooks change file length, so they only work on a tree that gets repacked
        print("--observe needs --tree")
        return 2

    if args.tree:
        if not os.path.isdir(args.tree):
            print("not found: %s" % args.tree)
            return 2
        print(args.tree)
        return patch_tree(args.tree, rules, args.check)

    path = asar_path(args.app)
    if not os.path.isfile(path):
        print("not found: %s" % path)
        return 2

    mode = mmap.ACCESS_READ if args.check else mmap.ACCESS_WRITE
    with open(path, "rb" if args.check else "r+b") as handle:
        with mmap.mmap(handle.fileno(), 0, access=mode) as buf:
            if args.check:
                report(buf, rules)
                print(path)
                return 0 if all(not re.search(r["on"], buf) for r in rules) else 1

            for rule in rules:
                patched = 0
                for match in re.finditer(rule["on"], buf):
                    start, end = match.span()
                    if rule.get("full"):
                        buf[start:end] = rule["to"]
                    else:
                        buf[start:end] = buf[start:end].replace(rule["frm"], rule["to"])
                    patched += 1
                print("%-32s flipped %d" % (rule["label"], patched))
            buf.flush()

            report(buf, rules)
            print("re-sign before launching: codesign --force --deep --sign - \"%s\"" % args.app)
            return 0 if all(not re.search(r["on"], buf) for r in rules) else 1


if __name__ == "__main__":
    raise SystemExit(main())
