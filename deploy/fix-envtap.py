import re
P = "/Applications/Cricut Design Space 9.81.app/Contents/Resources/app.asar/cricut-ele-design-space/main.js"
m = open(P).read()

TAP = r"""
  try {
    for (const fnName of ['handle', 'on']) {
      const orig = electron.ipcMain[fnName];
      if (typeof orig !== 'function') continue;
      electron.ipcMain[fnName] = function (channel) {
        const ch = String(channel);
        if (/env|update|bridge/i.test(ch)) log('ENVIPC reg ' + fnName + ' ch=' + ch.slice(0, 80));
        const args = Array.prototype.slice.call(arguments);
        const handler = args[1];
        if (typeof handler === 'function' && /env|update|bridge/i.test(ch)) {
          args[1] = function (event) {
            let s = '';
            try { for (let i = 1; i < arguments.length; i++) { const v = arguments[i]; s += (typeof v === 'string' ? v : JSON.stringify(v)) + ' '; } } catch (e) { s = '?'; }
            log('ENVIPC MSG ch=' + ch.slice(0, 80) + ' ' + s.slice(0, 350));
            if (ch === 'UpdateSetEnvironment') { log('ENVSUPPRESS swallowed env switch (shell stays up)'); return; }
            return handler.apply(null, arguments);
          };
        }
        return orig.apply(electron.ipcMain, args);
      };
    }
  } catch (e) { log('FAIL envtap ' + e.message); }
"""

# locate the broken block: from the "try {" preceding ENVIPC reg, up to the IIFE-close anchor
anchor = "})();\n} catch (e) { /* main.js must still run */ }"
i = m.find("ENVIPC reg")
assert i > 0, "envtap block not found"
start = m.rfind("\n  try {", 0, i)
assert start > 0
end = m.find(anchor)
assert end > start
m = m[:start] + TAP + m[end:]
open(P, "w").write(m)
print("ENVTAP-REWRITTEN")