# Re-inject the deploy preload shim into the app's preload.js (live + x981 tree).
# Mirrors deploy/inject-preload.js: strip the old shim block, prepend the new one.
import sys

SHIM = "/tmp/preload-shim-new.js"
TARGETS = [
    "/Applications/Cricut Design Space 9.81.app/Contents/Resources/app.asar/cricut-ele-design-space/preload.js",
    "/tmp/x981/cricut-ele-design-space/preload.js",
]

B = "/*<<<CRICUT_DEPLOY_PRELOAD>>>*/"
E = "/*<<<CRICUT_DEPLOY_PRELOAD_END>>>*/"

shim = open(SHIM).read()

for path in TARGETS:
    try:
        s = open(path).read()
    except OSError as ex:
        print(path, "SKIP", ex)
        continue
    n0 = len(s)
    i, j = s.find(B), s.find(E)
    if i >= 0 and j > i:
        rest = s[j + len(E):]
    else:
        rest = s  # no prior shim: prepend to whatever is there
    out = shim + "\n" + rest
    open(path, "w").write(out)
    print("INJECTED", path, n0, "->", len(out))