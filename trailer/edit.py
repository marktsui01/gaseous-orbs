# Assembles the trailer. usage: edit.py seg A B  (frames)  |  edit.py still OUT t1 t2 ...
import sys,json,os,subprocess,functools,glob
from fx import *
from PIL import ImageDraw,ImageFont
EDL=json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'edl-tall.json' if TALL else 'edl.json')));FPS=30
sm=lambda u:(lambda v:v*v*(3-2*v))(min(1,max(0,u)))
neb=np.asarray(load('neb.jpg'),np.float32)
@functools.lru_cache(8)
def ui(name): return Image.open(f'ui/{name}.png').convert('RGB')
def crop(name,a,b,u,k):  # k = image px per css px; a,b = (cx,cy,w) at start and end
    im=ui(name);cx,cy,w=[(p+(q-p)*u)*k for p,q in zip(a,b)];h=w*H/W
    return im.transform((W,H),Image.AFFINE,(w/W,0,cx-w/2,0,h/H,cy-h/2),Image.BICUBIC) if w<W*1.3 else im.resize((W,H),Image.LANCZOS,box=(max(0,cx-w/2),max(0,cy-h/2),min(im.width,cx+w/2),min(im.height,cy+h/2)))
GRAD=np.clip((yy/H-(.52 if TALL else .60))/.32,0,1)[...,None]
def screenui(im,title=True):
    a=np.asarray(im,np.float32);a=(a-24)*1.16+22;a=screen(a,bloom(im,14,.30));a*=.35+.65*VIG
    return a*(1-GRAD*.80) if title else a
CUTS={ # id: list of (from second, image, box in css px, px per css px, tilt from, tilt to)
 'ui_race':[(0,'race_prt',(34,84,1246,455),3,9,5),(1,'race_lrts',(34,84,1246,604),3,-5,-9)],
 'ui_hab':[(0,'race_hab',(34,84,1246,528),3,9,5),(1,'race_econ',(34,84,1246,345),3,-5,-9)],
 'ui_planet':[(0,'planet',(0,74,1280,674),3,9,3)],
 'ui_tech':[(0,'tech_top',(34,325,1248,690),3,-9,-5),(1,'tech_tree',(34,64,1248,610),3,5,9)],
 'ui_lobby':[(0,'lobby',(34,122,1248,545),3,8,4)],'ui_arena':[(0,'arena',(30,360,1250,640),3,-4,-8)]}
if TALL: CUTS={ # the same screens in the game's narrow layout, one at a time so they can be read
 'ui_race':[(0,'race_prt',(8,50,852,868),2.5,8,3)],'ui_lrt':[(0,'race_lrts',(8,50,852,948),2.5,-3,-8)],
 'ui_hab':[(0,'race_hab',(8,50,852,956),2.5,8,3)],'ui_tech':[(0,'tech_top',(8,425,852,1232),2.5,-3,-8)],
 'ui_lobby':[(0,'lobby',(8,513,852,1086),2.5,8,4)],'ui_arena':[(0,'arena',(8,574,852,1232),2.5,-4,-8)]}
DES=('box',(8,120,852,1010),2.5) if TALL else ('box',(537,158,1355,548),3)
CY=720 if TALL else 452   # height the panels hang at
@functools.lru_cache(24)
def panel(name,box,k,mw=990 if TALL else 1620,mh=1080 if TALL else 740):
    im=ui(name).crop([int(v*k) for v in box]);z=min(mw/im.width,mh/im.height);im=im.resize((int(im.width*z),int(im.height*z)),Image.LANCZOS)
    a=np.asarray(im,np.float32);a=(a-22)*1.22+24;im=Image.fromarray(a.clip(0,255).astype(np.uint8)).convert('RGBA');S=3;m=Image.new('L',(im.width*S,im.height*S));ImageDraw.Draw(m).rounded_rectangle((0,0,m.width-1,m.height-1),18*S,fill=255);m=m.resize(im.size,Image.LANCZOS);im.putalpha(m)
    d=ImageDraw.Draw(im);d.rounded_rectangle((0,0,im.width-1,im.height-1),18,outline=(116,179,199,255),width=2);p=Image.new('RGBA',(im.width+8,im.height+8));p.paste(im,(4,4));return p
def homography(src,dst):
    A=[];B=[]
    for (x,y),(u,v) in zip(dst,src): A+= [[x,y,1,0,0,0,-u*x,-u*y],[0,0,0,x,y,1,-v*x,-v*y]];B+=[u,v]
    return np.linalg.solve(np.array(A,float),np.array(B,float))
def floating(p,yaw,z,s,cy=CY,seed=0):  # a panel hanging in space, turned a little, over the nebula
    w,h=p.size;q=np.radians(yaw);D=2600;dst=[]
    for x,y in((0,0),(w,0),(w,h),(0,h)):
        X=(x-w/2)*z;Y=(y-h/2)*z;k=D/(D+X*np.sin(q));dst.append((W/2+X*np.cos(q)*k,cy+Y*k))
    im=p.convert('RGBa').transform((W,H),Image.PERSPECTIVE,homography([(0,0),(w,0),(w,h),(0,h)],dst),Image.BICUBIC)
    o=np.asarray(im,np.float32);al=o[...,3:]/255;sh=np.asarray(Image.fromarray(o[...,3].astype(np.uint8)).resize((W//12,H//12)).filter(ImageFilter.GaussianBlur(6)).resize((W,H),Image.BICUBIC),np.float32)[...,None]/255
    bg=nebat(140+seed*70+s*22)*.95*VIG;bg=bg*(1-sh*.55)+sh*(1-sh)*np.array([40,95,125],np.float32)*1.5
    return bg*(1-al)+o[...,:3]
NW=np.asarray(Image.open('neb.jpg').convert('RGB').resize((W+480,int(H*1.25)),Image.LANCZOS),np.float32);NY=H//8
def nebat(dx): i=int(dx)%480;f=dx-int(dx);return NW[NY:NY+H,i:i+W]
def frames(id): return f'fr/{id}/%04d.jpg'
def phonebox(im,w,h,r=58,b=13):
    S=2;o=Image.new('RGBA',((w+2*b)*S,(h+2*b)*S));d=ImageDraw.Draw(o);d.rounded_rectangle((0,0,o.width-1,o.height-1),(r+b)*S,fill=(16,18,24,255),outline=(120,136,160,255),width=3*S)
    m=Image.new('L',(w*S,h*S));ImageDraw.Draw(m).rounded_rectangle((0,0,w*S-1,h*S-1),r*S,fill=255);o.paste(im.resize((w*S,h*S),Image.LANCZOS),(b*S,b*S),m);return o.resize((w+2*b,h+2*b),Image.LANCZOS)
@functools.lru_cache(4)
def phone2(n): return phonebox(ui(n),372,758,r=48,b=11)
def shot(id,s):  # s seconds into the shot -> float32 image
    i=int(round(s*FPS))
    if id=='map':
        im=load(frames('map')%min(i,314));x=screen(np.asarray(im,np.float32),bloom(im,8,1.3));x=screen(x,bloom(im,46,2.4));x=screen(x,nebat(i*.5)*.42)*VIG
        return x*(1-GRAD*.55)
    if id=='ui_des':
        k=0 if s<.5 else min(11,1+int((s-.5)/.25+1e-6));hot=max(0,1-(s-.5-(k-1)*.25)/.18) if k else 0
        x=floating(panel(f'des_{k:02d}',DES[1],DES[2]),8-13*sm(s/4),.97+.018*s+.006*hot,s,seed=6);return x*(1+.05*hot)
    if id=='ui_phone':
        f=load(frames('phone')%min(i,59),(412,840));bg=f.resize((W,int(840*W/412)),Image.BICUBIC).crop((0,1100,W,1100+H)).filter(ImageFilter.GaussianBlur(40));o=Image.fromarray((np.asarray(bg,np.float32)*.62*VIG).clip(0,255).astype(np.uint8));e=1-(1-min(1,s/.45))**3
        for im,x in((phone2('phone1'),W//2-197-470),(phonebox(f,372,758,r=48,b=11),W//2-197),(phone2('phone2'),W//2-197+470)): o.paste(im,(int(x),int((62 if x!=W//2-197 else 34)+(1-e)*(520 if x!=W//2-197 else 260))),im)
        a=np.asarray(o,np.float32);return a*(1-GRAD*.62)
    if id in CUTS:
        L=CUTS[id];j=max(k for k,c in enumerate(L) if s>=c[0]-1e-6);c=L[j];e=s-c[0];pop=.05*max(0,1-e/.22)**2;return floating(panel(c[1],c[2],c[3]),c[4]+(c[5]-c[4])*min(1,e/(2 if len(L)==1 else 1)),.985+.03*e+pop,s,seed=list(CUTS).index(id)*2+j)*(1-GRAD*.35)
    fs=frames(id)%i;n=len(glob.glob(f'fr/{id}/*.jpg'));im=load(frames(id)%min(i,n-1));a=np.asarray(im,np.float32)
    if id=='end': a=a*(.80-.18*sm(s/1.5))
    return a
# title: name, start, end, fade in, fade out
TITLES=[('one',1.6,5.6,.9,.6),('explore',6.7,9.6,.5,.4),('expand',11,15.3,.5,.5),('shape',16.25,23.7,.35,.3),('design',24.25,30.6,.35,.5),('defend',32.15,34.0,.15,.25),*([('friends',52.5,53.5,.08,.05),('ai',53.5,55,.08,.05)] if TALL else [('friends',51.5,52.5,.08,.05),('ai',52.5,53.5,.08,.05),('any',53.5,55,.08,.05)]),('logo',55.3,60.5,.9,.1),('tag',56.5,60.5,.7,.1),('url',57.3,60.5,.7,.1)]
@functools.lru_cache(16)
def ti(n): return Image.open(f'ti/{n}.png').convert('RGBa')
FB,FS=[ImageFont.truetype('font/m.ttf',n) for n in((70,20) if TALL else (46,15))]
def year(x,s):
    u=min(i315(s),314)/315;y=min(109.9,110*u**1.9+u*4*(1-u));x0,y0=(W//2,250) if TALL else (1700,105);m=np.exp(-(((xx-x0)/300)**2+((yy-y0)/110)**2)*1.2)[...,None]*.85;x=x*(1-m);im=Image.fromarray(x.clip(0,255).astype(np.uint8));d=ImageDraw.Draw(im);a=int(255*sm(s/.5)*sm((10-s)/.3));
    lay=Image.new('RGBA',im.size,(0,0,0,0));e=ImageDraw.Draw(lay);
    if TALL: e.text((W//2,262),str(2400+int(y)),font=FB,fill=(255,255,255,a),anchor='mm');e.text((W//2,204),'Y E A R',font=FS,fill=(143,198,216,a),anchor='mm')
    else: e.text((1830,104),str(2400+int(y)),font=FB,fill=(255,255,255,a),anchor='rm');e.text((1828,62),'Y E A R',font=FS,fill=(143,198,216,a),anchor='rm')
    im.paste(lay,(0,0),lay);return np.asarray(im,np.float32)
i315=lambda s:int(round(s*FPS))
def frame(n):
    t=n/FPS;act=[(id,a,l) for id,a,l in EDL if a-1e-6<=t<a+l-1e-6];id,a,l=act[-1];x=shot(id,t-a)
    if id=='map': x=year(x,t-a)
    if len(act)>1:
        q,b,m=act[0];w=sm((t-a)/(b+m-a));p=shot(q,t-b);p=year(p,t-b) if q=='map' else p;x=p*(1-w)+x*w
    for name,s,e,fi,fo in TITLES:
        if s<=t<e:
            al=sm((t-s)/fi)*sm((e-t)/fo);im=ti(name);z=1+.012*(t-s) if name not in('tag','url') else 1
            if z!=1: im=im.transform((W,H),Image.AFFINE,(1/z,0,W/2*(1-1/z),0,1/z,((1385 if name!='logo' else 610) if TALL else (896 if name!='logo' else 330))*(1-1/z)),Image.BICUBIC)
            o=np.asarray(im,np.float32);x=x*(1-o[...,3:]/255*al)+o[...,:3]*al
    for at,g,d in((16,.5,.16),(28,.8,.3),(32,.7,.2),(50,1,.45),(55,.7,.5)):   # flashes on the big cuts
        if at<=t<at+d: x=x+(255-x)*g*(1-(t-at)/d)**2
    if t<1.2: x=x*sm(t/1.2)
    if t>59.1: x=x*sm((60-t)/.85)
    return x.clip(0,255).astype(np.uint8)
if sys.argv[1]=='seg':
    A,B=map(int,sys.argv[2:4]);p=subprocess.Popen(['ffmpeg','-v','error','-y','-f','rawvideo','-pix_fmt','rgb24','-s',f'{W}x{H}','-r','30','-i','-','-c:v','libx264','-preset','ultrafast','-crf','8','-pix_fmt','yuv444p',f'seg_{A:04d}.mkv'],stdin=subprocess.PIPE)
    for n in range(A,B): p.stdin.write(frame(n).tobytes())
    p.stdin.close();print(A,B,'exit',p.wait())
else:
    ts=[float(v) for v in sys.argv[3:]];c,cw,ch=(10,190,338) if TALL else (4,480,270);o=Image.new('RGB',(c*cw,-(-len(ts)//c)*ch))
    for k,t in enumerate(ts): o.paste(Image.fromarray(frame(int(round(t*30)))).resize((cw-4,ch-4),Image.LANCZOS),((k%c)*cw,(k//c)*ch))
    o.save(sys.argv[2])
