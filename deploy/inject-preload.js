const fs = require('fs');
const [preloadPath, shimPath] = process.argv.slice(2);
const B = '/*<<<CRICUT_DEPLOY_PRELOAD>>>*/';
const E = '/*<<<CRICUT_DEPLOY_PRELOAD_END>>>*/';

let preload = fs.readFileSync(preloadPath, 'utf8');
const shim = fs.readFileSync(shimPath, 'utf8');

const i = preload.indexOf(B), j = preload.indexOf(E);
if (i >= 0 && j > i) preload = preload.slice(0, i) + preload.slice(j + E.length);

fs.writeFileSync(preloadPath, shim + '\n' + preload);
console.log('preload shim injected: ' + preloadPath);
