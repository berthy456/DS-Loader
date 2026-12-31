P = "/Applications/Cricut Design Space 9.81.app/Contents/Resources/app.asar/cricut-ele-design-space/main.js"
m = open(P).read()
old = "log('ENVIPC MSG ch=' + ch.slice(0, 80) + ' ' + s.slice(0, 350));"
new = "log('ENVIPC MSG ch=' + ch.slice(0, 80) + ' from=wc' + (event && event.sender ? event.sender.id : '?') + ' ' + s.slice(0, 350));"
assert old in m, "line not found"
if "from=wc" in m:
    print("ALREADY")
else:
    m = m.replace(old, new)
    open(P, "w").write(m)
    print("SENDER-TAP-ADDED")