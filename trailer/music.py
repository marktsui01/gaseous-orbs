# Original synth score, 120 BPM, D minor. Every section change sits on the picture's cut points.
import numpy as np,wave
sr=48000;N=60*sr;rng=np.random.default_rng(4);T=np.arange(N)/sr
mix=np.zeros((N,2));wet=np.zeros((N,2));duck=np.ones(N)
f=lambda m:440*2**((m-69)/12)
def lp(x,c,order=2):  # zero-phase-free FFT low-pass with gentle slope
    X=np.fft.rfft(x,axis=0);w=np.fft.rfftfreq(len(x),1/sr);h=1/np.sqrt(1+(w/c)**(2*order));return np.fft.irfft(X*(h[:,None] if x.ndim>1 else h),len(x),axis=0)
def hp(x,c,order=2):
    X=np.fft.rfft(x,axis=0);w=np.fft.rfftfreq(len(x),1/sr)+1e-9;h=1/np.sqrt(1+(c/w)**(2*order));return np.fft.irfft(X*(h[:,None] if x.ndim>1 else h),len(x),axis=0)
def put(x,at,g=1,pan=0,send=0):
    i=int(at*sr);x=x[:max(0,N-i)];l,r=np.cos((pan+1)*np.pi/4),np.sin((pan+1)*np.pi/4)
    s=x if x.ndim>1 else np.stack([x*l,x*r],1)*1.2
    mix[i:i+len(x)]+=s*g;wet[i:i+len(x)]+=s*g*send
def saw(fr,d,det=0,ph=0):
    n=int(d*sr);t=np.arange(n)/sr;y=np.zeros(n);k=1
    while k*fr<9000 and k<40: y+=np.sin(2*np.pi*k*fr*(1+det)*t+ph*k)/k;k+=1
    return y*.6
def env(n,a,r,s=1):
    e=np.ones(n)*s;A=max(1,int(a*sr));R=max(1,int(r*sr));e[:A]*=np.linspace(0,1,A)**1.5;e[-R:]*=np.linspace(1,0,R)**1.5;return e
def pad(notes,at,d,g,c0,c1,a=.6,r=1.2):
    n=int((d+r)*sr);y=np.zeros((n,2))
    for m in notes:
        for dt,pn in((-.004,-.7),(.0035,.7),(0,0)):
            s=saw(f(m),d+r,dt,rng.random()*6);y[:,0]+=s*(1-pn)/2;y[:,1]+=s*(1+pn)/2
    # opening filter: crossfade a dark and a bright copy
    dk,br=lp(y,c0),lp(y,c1);u=np.linspace(0,1,n)[:,None]
    put((dk*(1-u)+br*u)*env(n,a,r)[:,None],at,g/len(notes),send=.5)
def kick(at,g=1):
    n=int(.45*sr);t=np.arange(n)/sr;y=np.sin(2*np.pi*(46*t+ (150-46)/38*(1-np.exp(-38*t))))*np.exp(-t*7.5);y[:200]+=rng.normal(0,.25,200)*np.linspace(1,0,200);put(np.tanh(y*1.6),at,.62*g)
    i=int(at*sr);m=min(N-i,int(.32*sr));duck[i:i+m]=np.minimum(duck[i:i+m],1-.55*g*np.exp(-np.arange(m)/sr*11))
def snare(at,g=1):
    n=int(.5*sr);t=np.arange(n)/sr;y=hp(rng.normal(0,1,n),900)*np.exp(-t*13)*.45+np.sin(2*np.pi*185*t)*np.exp(-t*20)*.5;put(np.tanh(y),at,.42*g,send=.45)
def hat(at,g=1,pan=.25): n=int(.07*sr);put(hp(rng.normal(0,1,n),7000)*np.exp(-np.arange(n)/sr*75),at,.13*g,pan)
def tom(at,m,g=1,pan=0):
    n=int(.7*sr);t=np.arange(n)/sr;fr=f(m);y=np.sin(2*np.pi*(fr*t+fr*.6/22*(1-np.exp(-22*t))))*np.exp(-t*6)+.25*lp(rng.normal(0,1,n),900)*np.exp(-t*18);put(np.tanh(y*1.4),at,.5*g,pan,.4)
def boom(at,g=1,d=3.2):
    n=int(d*sr);t=np.arange(n)/sr;y=np.sin(2*np.pi*(33*t+55/9*(1-np.exp(-9*t))))*np.exp(-t*1.5)+.5*lp(rng.normal(0,1,n),220)*np.exp(-t*3)*3
    c=hp(lp(rng.normal(0,1,n),5000),300)*np.exp(-t*9)*.35;put(np.tanh((y+c)*1.3),at,.62*g,send=.5)
    i=int(at*sr);m=min(N-i,int(.9*sr));duck[i:i+m]=np.minimum(duck[i:i+m],1-.6*g*np.exp(-np.arange(m)/sr*4))
def riser(at,d,g=1):
    n=int(d*sr);u=np.linspace(0,1,n);w=rng.normal(0,1,n);a,b=lp(hp(w,300),1200),hp(w,3000);y=(a*(1-u)+b*u*.7)*u**2.6
    fr=110*2**(u*2);y+=.25*np.sin(2*np.pi*np.cumsum(fr)/sr)*u**3;put(y,at,.34*g,send=.4)
def rev(at,d,g=1):  # reversed cymbal ending exactly on `at`
    n=int(d*sr);u=np.linspace(0,1,n);put(hp(rng.normal(0,1,n),4000)*np.exp((u-1)*5),at-d,.24*g,send=.4)
def pluck(m,at,g=1,pan=0,br=3000,d=.32):
    n=int(d*sr);t=np.arange(n)/sr;y=lp(saw(f(m),d),br)*np.exp(-t*11)+.3*np.sin(2*np.pi*f(m)*t)*np.exp(-t*7);put(y*env(n,.003,.05),at,.3*g,pan,.45)
def bell(m,at,g=1,pan=0):
    n=int(3*sr);t=np.arange(n)/sr;y=sum(a*np.sin(2*np.pi*f(m)*k*t)*np.exp(-t*q) for k,a,q in((1,1,1.6),(2.01,.45,2.6),(3.02,.2,4),(5.4,.08,8)));put(y*env(n,.004,.3),at,.2*g,pan,.9)
def bass(m,at,d,g=1):
    n=int(d*sr);y=lp(saw(f(m),d)+saw(f(m),d,.004),420)+.8*np.sin(2*np.pi*f(m)*np.arange(n)/sr);put(np.tanh(y*env(n,.006,.05)*1.2),at,.36*g)
def horn(ms,at,d,g=1):  # braam
    n=int(d*sr);u=np.arange(n)/n;y=sum(saw(f(m),d,x) for m in ms for x in(-.005,.005))/len(ms);y=lp(y,700)*(1-u)+lp(y,220)*u;put(np.tanh(y*2)*env(n,.03,d*.6),at,.42*g,send=.6)
D=[50,53,57];Bb=[46,53,58];F=[48,53,57];C=[48,52,55];Gm=[43,50,58];A=[45,49,52]
# 0-6 one world: low drone, three bells
pad([26,38,45],0,6.2,.55,120,500,a=2.5);pad([62,69,74],1.5,4.8,.10,500,1500,a=2)
for m,t,p in((74,1.5,-.3),(81,2.5,.3),(77,3.5,-.1),(76,4.5,.2),(69,5,-.4)): bell(m,t,.8,p)
rev(6,1.6)
# 6-16 expansion: arpeggio climbs, layers join every bar
boom(6,.55)
prog=[(6,D),(8,Bb),(10,F),(12,C),(14,Gm),(15,A)]
for k,(t,c) in enumerate(prog):
    d=(prog[k+1][0] if k<5 else 16)-t;pad([c[0]-12]+c,t,d,.30+.05*k,350,900+500*k,a=.25,r=.4)
    for i in range(int(d*8)):
        at=t+i/8;n=(c+[c[0]+12,c[1]+12,c[2]+12])[[0,2,3,4,5,4,3,2][i%8]]+12;pluck(n,at,.35+.05*k,.6*np.sin(at*2.2),1200+450*k)
        if at>=10: hat(at,.35+.08*k*(i%2==0),-.3)
    if t>=10:
        for i in range(int(d*2)): kick(t+i/2,.5+.08*k)
        for i in range(int(d*4)): bass(c[0]-12,t+i/4,.22,.45+.08*k)
riser(12.5,3.5,1);rev(16,1.2)
# 16-28 build your empire: tight pulse, a hit per screen
prog=[(16,D),(18,F),(20,Bb),(22,C),(24,D),(26,Bb)]
for k,(t,c) in enumerate(prog):
    boom(t,.35 if k else .8,1.4);pad([c[0]-12]+c,t,2,.34,700,1900,a=.02,r=.25)
    for i in range(4): kick(t+i/2,.8)
    snare(t+.5,.55);snare(t+1.5,.6)
    for i in range(16):
        hat(t+i/8,.5+.4*(i%4==2),.3);
        if i%8!=7: bass(c[0]-12+(12 if i%8 in(3,6) else 0),t+i/8,.11,.62)
        if i%2==0 or i%8==3: pluck(c[i%3]+24,t+i/8,.42,-.5+(i%5)*.25,3600)
for i in range(11): bell([74,77,79,81,84,86,84,86,89,91,93][i],24.5+i*.25,.34,(-1)**i*.4)   # one note per ship part
riser(26,2,.8)
# 28-32 ship reveal: half-time, wide chord, then the breath before the fight
boom(28,1);horn([26,38,45],28,3.2,.55);pad([38,50,57,62,65,69],28,2.6,.62,900,2600,a=.02,r=.9)
for m,t in((74,28),(81,28.5),(86,29),(89,29.5)): bell(m,t,.6)
for i in range(8): tom(30+i/4,38 if i%2==0 else 41,.3+.07*i,(-1)**i*.4)
riser(29.6,2.35,1.15);rev(32,1)
# 32-50 battle
prog=[(32,D),(34,Bb),(36,Gm),(38,A),(40,D),(42,F),(44,Gm),(46,Bb),(48,A)]
for k,(t,c) in enumerate(prog):
    I=.8+.03*k;pad([c[0]-12]+c+[c[0]+12],t,2,.42,900,2400,a=.01,r=.12)
    for b in((0,.75,1,1.5) if k%2 else (0,.5,1,1.25,1.5)):
        if not(t==48 and b>=1): kick(t+b,I)
    for b in(.5,1.5):
        if not(t==48 and b>1): snare(t+b,I)
    for i in range(16):
        at=t+i/8
        if at>=49.25: break
        hat(at,.6,.3);bass(c[0]-12+(12 if i%8 in(2,5) else 0),at,.115,.75);pluck(c[[0,1,2,1][i%4]]+(24 if i%8<4 else 12),at,.42,.5*(-1)**i,4200)
    if k%2==1:
        for i,m in enumerate((38,38,41,43)): tom(t+1.5+i/8,m,.55,-.4+i*.25)
boom(32,1);horn([26,38,41],32,2.6,.8);boom(40,.8);horn([26,38,41],40,2,.6);horn([31,38,43],44,1.8,.55);horn([33,45,49],48,2,.75)
lead=[(32,74,1.5),(33.5,77,.5),(34,77,1),(35,74,1),(36,74,1),(37,70,1),(38,73,1.5),(39.5,76,.5),(40,81,1.5),(41.5,79,.5),(42,77,1),(43,81,1),(44,82,1.5),(45.5,81,.5),(46,77,1),(47,74,1),(48,76,1.3)]
for t,m,d in lead: pad([m-12,m],t,d,.24,1600,3200,a=.03,r=.25)
riser(47,2.5,1.1)
# 50-55 the blast hangs, then a hit per place you can play
boom(49.7,1.0,3);prog=[(50,Bb,1.5),(51.5,F,1),(52.5,C,1),(53.5,D,1.5)]
for t,c,d in prog:
    pad([c[0]-12]+c+[c[0]+12],t,d,.40,1000,2600,a=.01,r=.2);boom(t,.5 if t>50 else .1,1.2)
    for i in range(int(d*8)):
        hat(t+i/8,.45);bass(c[0]-12,t+i/8,.11,.6);pluck(c[i%3]+24,t+i/8,.4,.5*(-1)**i,3800)
    for i in range(int(d*2)): kick(t+i/2,.8)
riser(53,2,.9);rev(55,1)
# 55-60 home
boom(55,1.1,4.5);horn([26,38,45],55,4,.45);pad([26,38,50,57,62,66,69],55,2.6,.62,1800,500,a=.01,r=2.2)
for m,t in((86,55),(81,55.5),(78,56),(74,56.5),(86,57.5)): bell(m,t,.55,(m%3-1)*.4)
# space, sidechain, master
n=int(2.6*sr);t=np.arange(n)/sr;ir=rng.normal(0,1,(n,2))*np.exp(-t*2.5)[:,None];ir=hp(lp(ir,4200,1),180);ir/=np.sqrt((ir**2).sum(0));L=2**int(np.ceil(np.log2(N+n)))
R=np.fft.irfft(np.fft.rfft(wet,L,axis=0)*np.fft.rfft(ir,L,axis=0),L,axis=0)[:N]
out=mix+R*.42*duck[:,None];out=hp(out,28);fade=np.ones(N);fade[:int(.8*sr)]=np.linspace(0,1,int(.8*sr));fade[-int(1.8*sr):]=np.linspace(1,0,int(1.8*sr))**1.4;out*=fade[:,None]
out=np.tanh(out/np.percentile(np.abs(out),99.7)*.9)*.82
np.save('music.npy',out.astype(np.float32));w=wave.open('music.wav','wb');w.setnchannels(2);w.setsampwidth(2);w.setframerate(sr);w.writeframes((out*32000).astype('<i2').tobytes());w.close()
r=[round(20*np.log10(np.sqrt((out[a*sr:b*sr]**2).mean())+1e-9),1) for a,b in((0,6),(6,11),(11,16),(16,28),(28,32),(32,50),(50,55),(55,60))];print('rms dB by section',r)
