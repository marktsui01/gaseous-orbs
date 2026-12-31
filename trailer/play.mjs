// Plays one all-out AI war on a private server and saves every year as spectators see it. args: port seed years
import {spawn} from 'node:child_process';import fs from 'node:fs';
const [port,seed,years]=process.argv.slice(2).map(Number);const R=new URL('..',import.meta.url).pathname,S=process.cwd()+'/';const dir=`${S}years/${seed}/`;fs.mkdirSync(dir,{recursive:true});
const db=`${S}db/w${seed}.db`;for(const x of ['','-wal','-shm'])fs.rmSync(db+x,{force:true});
const srv=spawn(R+'target/release/server',[],{cwd:R,env:{...process.env,STARS_ADDR:`127.0.0.1:${port}`,STARS_DB_PATH:db,STARS_WEB_DIR:R+'web'},stdio:'ignore'});
const B=`http://127.0.0.1:${port}`;let tok;const api=async(m,u,b)=>{const r=await fetch(B+u,{method:m,headers:{...(tok&&{Authorization:'Bearer '+tok}),'Content-Type':'application/json'},body:b&&JSON.stringify(b)});const t=await r.text();if(!r.ok)throw Error(m+u+' '+r.status+' '+t.slice(0,200));return JSON.parse(t)};
try{for(let i=0;i<50;i++)try{await api('GET','/api/health');break}catch{await new Promise(r=>setTimeout(r,100))}
tok=(await api('POST','/api/auth/register',{username:'trailer'})).token;fs.writeFileSync(dir+'token',tok);
fs.writeFileSync(S+'catalog.json',JSON.stringify(await api('GET','/api/catalog')));
const g=await api('POST','/api/games',{name:'The Long War',seed,universe_size:'large',num_planets:260,num_empires:8,ai_difficulty:'expert',public_spectate:true,public_scores:true});const id=g.game_id;
const t0=Date.now();for(let y=0;y<=years;y++){const s=await api('GET',`/api/public/games/${id}?pov=omniscient`);if(!y)fs.writeFileSync(dir+'full.json',JSON.stringify(s));fs.writeFileSync(dir+`${y}.json`,JSON.stringify(s));
if(y%10===0)console.log(seed,y,((Date.now()-t0)/1000).toFixed(0)+'s','planets',s.spectator_empires.map(e=>e.planets).join('/'),'battles',s.view?.battle_replays?.length??s.battle_replays?.length);
if(y<years)try{await api('POST',`/api/games/${id}/turn`,{})}catch(e){console.log('stop',e.message);break}}
}catch(e){console.log('FAIL',e.message)}finally{srv.kill()}
