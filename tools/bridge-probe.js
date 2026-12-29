/* Standalone CricutDevice bridge probe — replays the app's frame protocol.
 * stdin:  [u32 LE len][AES-256-ECB(protobuf zero-padded to 16B)]
 * stdout: [u32 LE len][plaintext protobuf]
 */
const { spawn } = require('child_process');
const crypto = require('crypto');
const KEY = Buffer.from('ccc4e701bd7557cdd4f0761faaa8ef37a724771fef42ce3ab7f273d6910de44b', 'hex');

function enc(buf) {
  const b = Buffer.alloc(Math.ceil(Math.max(buf.length, 1) / 16) * 16);
  buf.copy(b);
  const c = crypto.createCipheriv('aes-256-ecb', KEY, null);
  c.setAutoPadding(false);
  return Buffer.concat([c.update(b), c.final()]);
}
function frame(pb) {
  const a = enc(pb);
  const h = Buffer.alloc(4);
  h.writeUInt32LE(a.length, 0);
  return Buffer.concat([h, a]);
}
function cmd(ma) { return frame(Buffer.from([0xe0, 0x03, ma])); }
function pbStatus(n) { return frame(Buffer.from([0x30, n])); } /* field6 varint */
function pbInter(n) { return frame(Buffer.from([0x18, n])); }  /* field3 varint */

const BIN = process.argv[2] || '/tmp/CricutDevice';
const p = spawn(BIN, ['--new-comm-lib'], {
  env: Object.assign({}, process.env, { ENABLE_BRIDGE_LOG_FILES: '1' })
});
p.on('error', e => console.log('SPAWN-ERR', e.message));
p.on('exit', (c, s) => console.log('EXIT', c, s));
p.stderr.on('data', d => {
  const s = d.toString().trim();
  if (s) s.split('\n').forEach(l => console.log('STDERR |', l.slice(0, 300)));
});
let buf = Buffer.alloc(0);
p.stdout.on('data', d => {
  buf = Buffer.concat([buf, d]);
  while (buf.length >= 4) {
    const len = buf.readUInt32LE(0);
    if (len > 4096) { console.log('STDOUT-RAW', buf.slice(0, 64).toString('hex')); buf = buf.slice(4); continue; }
    if (buf.length < 4 + len) break;
    const pb = buf.slice(4, 4 + len);
    buf = buf.slice(4 + len);
    console.log('STDOUT', pb.toString('hex'), JSON.stringify(pb.toString('utf8', 0, Math.min(len, 120)).replace(/[^\x20-\x7e]/g, '.')));
  }
});

/* [delay, description, frame] */
const plan = [
  [2000, 'ma37 baseline', cmd(37)],
  [1500, 'inter:130 SetRestartInteractionConfirmation', pbInter(130)],
  [1500, 'ma37 after inter:130', cmd(37)],
  [2000, 'status:130 SetRestartInteractionConfirmation', pbStatus(130)],
  [1500, 'ma37 after status:130', cmd(37)],
  [2000, 'inter:129 NeedRestart (echo back)', pbInter(129)],
  [1500, 'ma37 after inter:129', cmd(37)],
  [2000, 'inter:130+129 both', frame(Buffer.from([0x18, 0x82, 0x01, 0x18, 0x81, 0x01]))],
  [1500, 'ma37 after both', cmd(37)],
  [2000, 'inter:3 close then inter:130', frame(Buffer.from([0x18, 0x03, 0x18, 0x82, 0x01]))],
  [1500, 'ma37 after close+130', cmd(37)],
  [2000, 'ma13 STOP (end)', cmd(13)]
];
let t = 0;
for (const [dt, desc, f] of plan) {
  t += dt;
  setTimeout(() => {
    console.log('SEND', desc, f.toString('hex'));
    p.stdin.write(f);
  }, t);
}
setTimeout(() => { try { p.kill(); } catch (e) {} process.exit(0); }, t + 4000);