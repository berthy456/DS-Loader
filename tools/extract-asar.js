// Minimal asar extractor for the DS app.asar layout:
// [u32 4][u32 headerSize][u32 ?][u32 jsonLen][json @16][files...]
// dataStart = 8 + headerSize; file offsets relative to dataStart.
const fs = require('fs'), path = require('path');
const [, , asarPath, outDir] = process.argv;
const buf = fs.readFileSync(asarPath);
const headerSize = buf.readUInt32LE(4);
const dataStart = 8 + headerSize;
let s = buf.slice(16, dataStart);
let e = s.length;
while (e > 0 && s[e - 1] === 0) e--;
const header = JSON.parse(s.slice(0, e).toString('utf8'));
const unpackedDir = asarPath.replace(/\.asar$/, '') + '.unpacked';
let n = 0;
function walk(node, dir) {
  for (const name of Object.keys(node.files || {})) {
    const ent = node.files[name];
    const p = path.join(dir, name);
    if (ent.files) { fs.mkdirSync(p, { recursive: true }); walk(ent, p); }
    else {
      fs.mkdirSync(path.dirname(p), { recursive: true });
      if (ent.unpacked) {
        const up = path.join(unpackedDir, path.relative(outDir, p));
        if (fs.existsSync(up)) fs.copyFileSync(up, p);
      } else {
        const off = dataStart + parseInt(ent.offset, 10);
        fs.writeFileSync(p, buf.slice(off, off + ent.size));
      }
      n++;
    }
  }
}
fs.mkdirSync(outDir, { recursive: true });
walk(header, outDir);
console.log('extracted ' + n + ' files to ' + outDir);