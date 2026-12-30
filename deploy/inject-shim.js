const fs = require('fs');
const [mainPath, shimPath] = process.argv.slice(2);
const B = '/*<<<CRICUT_DEPLOY_SHIM>>>*/';
const E = '/*<<<CRICUT_DEPLOY_SHIM_END>>>*/';

let main = fs.readFileSync(mainPath, 'utf8');
const shim = fs.readFileSync(shimPath, 'utf8');

const i = main.indexOf(B), j = main.indexOf(E);
if (i >= 0 && j > i) main = main.slice(0, i) + main.slice(j + E.length);

fs.writeFileSync(mainPath, shim + '\n' + main);
console.log('shim injected: ' + mainPath);
