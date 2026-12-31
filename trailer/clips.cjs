// Camera moves for the staged shots. s.SP(stack, ship, t) gives a ship's place; P points towards the planet.
const V=`const P=[-0.343,-0.539,-0.768],add=(a,b,k=1)=>a.map((v,i)=>v+b[i]*k);`;
const mk=(body)=>`(t,s)=>{${V}${body}}`;
const opening=mk(`const u=(t-3)/7,p=s.SP(0,0,t);const az=-0.60+u*0.22,d=17+u*9;const pos=add(p,[Math.sin(az)*.92,.30-u*.05,Math.cos(az)*.92],d);return {pos,look:add(add(p,[1,0,0],3.2-u*5.2),[0,1,0],-1.6-u*1.2),fov:36}`);
const reveal=mk(`const u=(t-3)/4,p=s.SP(0,0,t),e=u*u*(3-2*u);const az=2.25-u*1.15,d=15-e*3+Math.max(0,u-.6)*22;const pos=add(p,[Math.sin(az),.10+u*.28,Math.cos(az)],d);return {pos,look:add(p,[0,.4,0]),fov:40}`);
const C=module.exports={};
C.open={battle:8,t0:3,speed:1,n:195,pose:opening};
C.reveal={battle:5,t0:3,speed:1,n:120,pose:reveal};
const B=(id,battle,t0,sec,speed=1,x={})=>C[id]={battle,t0,speed,n:Math.round(sec*30),...x};
B('b01',0,12.3,2,.9);B('b02',5,39.9,1.5);B('b03',0,18.1,1.5);B('b04',1,11.7,1.5);B('b05',0,21.4,1.5);B('b06',1,17,1);
B('b07',0,24.9,1.5);B('b08',1,20.8,1.5);B('b09',5,16.9,1);B('b10',0,34.5,1.5);B('b11',5,59.7,1.5);B('b12',1,51.5,1.5);B('b13',1,66.9,2,1);
C.end={battle:8,t0:3,speed:1,n:165,pose:mk(`const u=(t-3)/5.5,p=s.SP(0,0,3);const pos=add(p,[-.25+u*.05,.34,.9],60);return {pos,look:add(pos,[-.30+u*.05,.13+u*.02,-1],100),fov:46}`)};
B('tac',5,15.6,1.6,1.2,{view:'tactical',hud:1,size:[1600,900],tall:{size:[540,960],dpr:2,n:78}});B('phone',5,16.2,2,1,{hud:1,size:[412,840]});
