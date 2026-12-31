import os
import numpy as np
from PIL import Image,ImageFilter
TALL=bool(os.environ.get('TALL'));W,H=(1080,1920) if TALL else (1920,1080)
def load(f,size=(W,H)):
    im=Image.open(f).convert('RGB')
    return im if im.size==size else im.resize(size,Image.LANCZOS)
def bloom(im,r=10,k=1.4,div=6):
    s=im.resize((W//div,H//div),Image.BOX).filter(ImageFilter.GaussianBlur(r/div*2))
    b=np.asarray(s.resize((W,H),Image.BICUBIC),np.float32)*k
    return b
def screen(a,b): return 255-(255-a)*(255-np.clip(b,0,255))/255
yy,xx=np.mgrid[0:H,0:W].astype(np.float32);VIG=(1-0.42*np.clip(((xx/W-.5)**2*1.5+(yy/H-.5)**2*1.9)*2,0,1)**1.1)[...,None]
