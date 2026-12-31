const {chromium}=require('playwright');const fs=require('fs'),path=require('path');
// Scripts live here; everything they produce goes to the current folder (make.sh runs them in trailer/work).
const HERE=__dirname+'/',T=process.cwd()+'/',ROOT=path.resolve(__dirname,'..')+'/',W=ROOT+'web';const own=f=>fs.existsSync(T+f)?T+f:HERE+f;
const mime={'.js':'text/javascript','.css':'text/css','.html':'text/html','.json':'application/json','.svg':'image/svg+xml'};
// TALL=1 films everything for a phone held upright (1080x1920) instead of a wide screen.
const TALL=exports.TALL=Boolean(process.env.TALL),SIZE=exports.SIZE=TALL?[1080,1920]:[1920,1080];exports.EDL=HERE+(TALL?'edl-tall.json':'edl.json');
exports.T=T;exports.HERE=HERE;exports.ROOT=ROOT;exports.launch=()=>chromium.launch({args:['--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist']});
exports.page=async(br,{w=SIZE[0],h=SIZE[1],dpr=1,raf=true,over={}}={})=>{const p=await br.newPage({viewport:{width:w,height:h},deviceScaleFactor:dpr});p.on('pageerror',e=>console.log('ERR',e.stack.slice(0,500)));p.on('console',m=>['error'].includes(m.type())&&console.log('console',m.text().slice(0,300)));
await p.route('http://v.test/**',r=>{const u=new URL(r.request().url()).pathname;const f=over[u]||(u.startsWith('/tr/')?own(u.slice(4)):u==='/api/catalog'?T+'catalog.json':W+(u==='/'?'/battle3d.html':u));return fs.existsSync(f)?r.fulfill({body:fs.readFileSync(f),contentType:mime[path.extname(f)]||'text/plain'}):r.fulfill({status:404,body:''})});
if(!raf)await p.addInitScript(()=>{window.requestAnimationFrame=()=>0});return p};
