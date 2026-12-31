#!/usr/bin/env python3
"""fix-981-runtime.py — idempotent runtime fixes for an installed DS 9.81.98.

Applied to the LIVE bundle (not the asar baseline), because two of the fixes
live outside app.asar or must survive asar reinstalls:

1. DH_MAIN_CRICOMPOSITION default flipped to true in the MAIN-process bundle
   (cricut-ele-design-space/main.js, obfuscated). Without it the 9.81 router
   takes the legacy "mat" route (n50), whose wrapper is gated on an active mat
   that nothing ever seeds -> mat preview spins forever. With it the
   CriComposition route (a50, component mat-preview-page) is used and the
   whole prepare/entitlement/mats pipeline runs.
   NOTE: design-space-app/main.js also carries a same-named class field but
   that one is NOT what ApplicationFeatureFlagService reads (it reads
   window.appConfig.FEATURE built by the main process).

2. plugins/local-data/CricutLocalData launcher: the deploy shim replaces the
   plugin binary with a `tee | <real>` wrapper; the app path contains spaces,
   so the real binary path MUST be double-quoted. Unquoted or
   backslash-quoted variants make sh fail with exit 127, which silently kills
   ALL local persistence (canvas details, profiles, machine families) ->
   blank canvas and "No enabled mat styles available".

3. design-space-app/main.js renderer patches (9.81 SLG cut flow):
   a. empty local material cache returned null, silently defeating the online
      fallback in requestOfflineFallbackOnline (null, not a throw, is caught
      by neither) -> the material catalog never populated -> SLG Set step
      stuck. Throw instead so the cloud resolver runs and caches 348 mats.
   b. virtual-buttons lodash-get bug (same as 10.16 --vbtn): the app read
      get(deviceOpenPayload,"virtualButtons") which is always undefined, so
      LOAD/GO presses never reached the bridge. Use the payload object.
   c. the mat-cut interaction never started: _startMatCutInteraction waits on
      interactionState$ first(inProgress===false), but the stream emits
      undefined first and goes silent. Drop the predicate and add a one-shot
      guard (startCutInteraction returns void, so a plain
      `this._interaction||` guard re-enters at ~1 Hz and spams OPEN frames).

4. cricut-ele-design-space/preload.js: refresh the deploy preload shim when a
   newer one is provided as argv[2] (the shim carries the register-403 -> 200
   XHR rewrite; older baselines predate it).

Usage: python3 fix-981-runtime.py "/Applications/Cricut Design Space 9.81.app" [preload-shim.js]
"""
import os
import sys

def main(app):
    changed = []
    # 1. feature-flag default in the obfuscated main bundle
    mf = os.path.join(app, "Contents/Resources/app.asar/cricut-ele-design-space/main.js")
    if os.path.exists(mf):
        d = open(mf, encoding="utf-8", errors="replace").read()
        bad = "this['DH_MAIN_CRICOMPOSITION']=![]"
        good = "this['DH_MAIN_CRICOMPOSITION']=!0"
        if bad in d:
            open(mf, "w", encoding="utf-8").write(d.replace(bad, good))
            changed.append("flag default -> true")
        elif good in d:
            pass
        else:
            changed.append("WARNING: flag pattern not found in main bundle")
    # 2. local-data launcher quoting (canonical content, always rewritten)
    ld = os.path.join(app, "Contents/Resources/plugins/local-data/CricutLocalData")
    real = ld + ".real"
    if os.path.exists(ld):
        size = os.path.getsize(ld)
        want = '#!/bin/sh\ntee /tmp/ld-in.bin | "%s"\n' % real
        if size > 1000 and not os.path.exists(real):
            os.rename(ld, real)                      # pristine binary -> .real
            open(ld, "w").write(want)
            changed.append("local-data binary wrapped+quoted")
        elif size < 1000:
            cur = open(ld).read()
            if cur != want:
                open(ld, "w").write(want)
                changed.append("local-data launcher re-quoted")
    # 3. design-space-app renderer patches
    pf = os.path.join(app, "Contents/Resources/app.asar/design-space-app/main.js")
    if os.path.exists(pf):
        d = open(pf, encoding="utf-8", errors="replace").read()
        pairs = [
            # (pristine -> canonical) ; idempotent via new-in-docs check
            ('materialSettingsData?.length)return null;',
             'materialSettingsData?.length)throw Error("empty-mat-cache");'),
            ('this._virtualButtons=bC(t0({},e),vS)',
             'this._virtualButtons=t0({},e)'),
            ('this._virtualButtons=bC(x,vS)',
             'this._virtualButtons=x'),
            # pristine -> canonical
            ('this._machineConnectionAggregatorQuery.interactionState$'
             '.pipe(wt(e=>e.inProgress===!1,null),'
             'Px(this._unsubscribe$)).subscribe(()=>{'
             'this.matCutManager.setDevicesAvailableState(),'
             'this._interaction=this._interactionService.startCutInteraction('
             'x,"Cut",this._machineConnectionQuery.getValue().device)})',
             'this._machineConnectionAggregatorQuery.interactionState$'
             '.pipe(Px(this._unsubscribe$)).subscribe(()=>{'
             'this.matCutManager.setDevicesAvailableState(),'
             'this._started||(this._started=!0,'
             'this._interaction=this._interactionService.startCutInteraction('
             'x,"Cut",this._machineConnectionQuery.getValue().device))})'),
            # live-debug variant (tap in pipe) -> canonical, no taps
            ('this._machineConnectionAggregatorQuery.interactionState$.pipe('
             'e=>(console.error("DBG interStateEv",e&&e.inProgress),e),'
             'Px(this._unsubscribe$)).subscribe(()=>{'
             'console.error("DBG startCutInteraction go"),'
             'this.matCutManager.setDevicesAvailableState(),'
             'this._started||(this._started=!0,'
             'this._interaction=this._interactionService.startCutInteraction('
             'x,"Cut",this._machineConnectionQuery.getValue().device))})',
             'this._machineConnectionAggregatorQuery.interactionState$'
             '.pipe(Px(this._unsubscribe$)).subscribe(()=>{'
             'this.matCutManager.setDevicesAvailableState(),'
             'this._started||(this._started=!0,'
             'this._interaction=this._interactionService.startCutInteraction('
             'x,"Cut",this._machineConnectionQuery.getValue().device))})'),
        ]
        for old, new, warn in [(p[0], p[1], True) for p in pairs[:3]] + \
                              [(p[0], p[1], False) for p in pairs[3:]]:
            if old in d:
                d = d.replace(old, new)
                changed.append("renderer: " + old[:40])
            elif new not in d and warn:
                changed.append("WARNING: pattern not found: " + old[:40])
        # force plaintext path data to the bridge: the flag key is absent
        # from appConfig.FEATURE, so getFlagValue() is undefined ->
        # pathEncrypted=1 and the 703 blob arrives as undecodable base64.
        # Force the flag truthy at all 6 sites (3x pathEncrypted=!(!0)->false,
        # 3x `!0?pathData:...` -> direct passthrough).
        fkey = ('this._machineFeatureFlagsAdapter'
                '.getFlagValue("TURN_OFF_PATH_ENCRYPTION_TO_BRIDGE")')
        if fkey in d:
            d = d.replace(fkey, "!0")
            changed.append("renderer: path-encryption flag forced on")
        open(pf, "w", encoding="utf-8").write(d)
    # 4. preload shim refresh (register-403 XHR rewrite) when a newer shim given
    if len(sys.argv) > 2:
        shim_path = sys.argv[2]
        pf2 = os.path.join(app, "Contents/Resources/app.asar/cricut-ele-design-space/preload.js")
        if os.path.exists(shim_path) and os.path.exists(pf2):
            shim = open(shim_path, encoding="utf-8", errors="replace").read()
            s = open(pf2, encoding="utf-8", errors="replace").read()
            if "FIX xhr status" not in s:
                B = "/*<<<CRICUT_DEPLOY_PRELOAD>>>*/"
                E = "/*<<<CRICUT_DEPLOY_PRELOAD_END>>>*/"
                i, j = s.find(B), s.find(E)
                rest = s[j + len(E):] if (i >= 0 and j > i) else s
                open(pf2, "w", encoding="utf-8").write(shim + "\n" + rest)
                changed.append("preload shim refreshed (xhr fix)")
    print("fix-981-runtime:", "; ".join(changed) if changed else "nothing to do")
    return 0

if __name__ == "__main__":
    sys.exit(main(sys.argv[1] if len(sys.argv) > 1 else
                  "/Applications/Cricut Design Space 9.81.app"))