P = "/Applications/Cricut Design Space 9.81.app/Contents/Resources/app.asar/design-space-app/chunk-VOZTK4QH.js"
Q = "/tmp/x981/design-space-app/chunk-VOZTK4QH.js"

# PermissionGateService._checkBleOsPermission: getBluetoothState()===unauthorized ->
# sets denialState(denied:true) and returns false. That denied state drives the
# "Accès Bluetooth requis" banner (231x in the live log) and the connection gates
# (already dead-coded by fix-bt-gate.py, but the state stays poisoned). Make the
# denial dead code so the permission always reads granted, like DS 10.16.
old = "getBluetoothState();return t===Ei.unauthorized?"
new = "getBluetoothState();return !1&&t===Ei.unauthorized?"

for path in (P, Q):
    try:
        m = open(path).read()
    except OSError as e:
        print(path, "SKIP", e)
        continue
    c = m.count(old)
    if c:
        open(path, "w").write(m.replace(old, new))
        print("PATCHED", path, "occurrences:", c)
    else:
        # already patched?
        print("NO-MATCH", path, "already-patched:", m.count(new))