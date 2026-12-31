PATHS = [
    "/Applications/Cricut Design Space 9.81.app/Contents/Resources/app.asar/design-space-app/main.js",
    "/Users/macbook/cricut_deploy/work981/app/design-space-app/main.js",
]

old = 'let x=yield this._getCreditCards(),console.log("DBG quote: creditcards done"),e={quoteItems:'
new = 'let x=yield this._getCreditCards();console.log("DBG quote: creditcards done");var e={quoteItems:'

for path in PATHS:
    m = open(path).read()
    c = m.count(old)
    if c != 1:
        print(path, "count", c, "- SKIP")
        continue
    open(path, "w").write(m.replace(old, new))
    print("FIXED", path)