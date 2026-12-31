P = "/Applications/Cricut Design Space 9.81.app/Contents/Resources/app.asar/design-space-app/chunk-VOZTK4QH.js"
m = open(P).read()
n0 = len(m)

# Path 2: permission request -> denied -> abort. Make the abort dead code.
old2 = 'if(n===!1){this._logger.error("Bluetooth permission denied")'
new2 = 'if(!1&&n===!1){this._logger.error("Bluetooth permission denied")'
c2 = m.count(old2)

# Path 1: machine is BT-type and BT denied -> abort. Same treatment.
old1 = 'this._bluetoothState().denied){this._logger.error("Bluetooth permission denied, cannot connect to Bluetooth machine"'
new1 = 'this._bluetoothState().denied&&!1){this._logger.error("Bluetooth permission denied, cannot connect to Bluetooth machine"'
c1 = m.count(old1)

print("path1 occurrences:", c1, " path2 occurrences:", c2)
if c2:
    m = m.replace(old2, new2)
if c1:
    m = m.replace(old1, new1)
if c1 or c2:
    open(P, "w").write(m)
    print("PATCHED", n0, "->", len(m))
else:
    print("NO-MATCH")