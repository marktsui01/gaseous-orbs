import os,numpy as np,wave,subprocess,json,re
sr=48000;N=60*sr;m=np.load('music.npy').astype(np.float64);s=sum(np.fromfile(f'sfx_{b}.raw','<i2').reshape(-1,2)[:N]/32000 for b in(0,1,5))
G=np.ones(N)
for id,at,ln_ in json.load(open(__file__.replace('mix.py','edl-tall.json' if os.environ.get('TALL') else 'edl.json'))):
    if id[0]=='b' or id=='tac':
        a,b=int(at*sr),int((at+ln_)*sr);r=20*np.log10(np.sqrt((s[a:b]**2).mean())+1e-9);k=np.clip(-16.5-r,-3,13);G[a:b]=10**(k/20);print(id,round(r,1),'gain',round(float(k),1),end='; ')
        if id=='b13': G[b:b+sr]=np.linspace(G[b-1],1,sr)
G=np.convolve(np.pad(G,480,'edge'),np.ones(961)/961,'valid');s=s*G[:,None];print()
t=np.arange(N)/sr;g=np.interp(t,[0,31.9,32.1,49.6,50.3,60],[1,1,.70,.70,1,1])
g*=np.interp(t,[0,5.9,6,11,16,27.9,28],[.42,.5,.62,.75,.95,.95,1]);e=np.sqrt(np.convolve((s**2).mean(1),np.ones(4800)/4800,'same'));duck=1-.35*np.clip(e/.25,0,1)   # music leans back under loud blasts
x=m*(g*duck)[:,None]+s*1.0
w=wave.open('mix.wav','wb');w.setnchannels(2);w.setsampwidth(2);w.setframerate(sr);w.writeframes((np.tanh(x*.8)*32000).astype('<i2').tobytes());w.close()
def ln(extra): 
    r=subprocess.run(['ffmpeg','-hide_banner','-y','-i','mix.wav','-af',f'loudnorm=I=-14:TP=-1.2:LRA=11{extra}:print_format=json']+(['-ar','48000','final.wav'] if extra else ['-f','null','-']),capture_output=True,text=True).stderr;return json.loads(re.search(r'\{[^{}]*\}',r)[0])
a=ln('');b=ln(f":measured_I={a['input_i']}:measured_TP={a['input_tp']}:measured_LRA={a['input_lra']}:measured_thresh={a['input_thresh']}:offset={a['target_offset']}:linear=true");print('in',a['input_i'],a['input_tp'],'out',b['output_i'],b['output_tp'],'LRA',b['output_lra'])
db=lambda q:round(20*np.log10(np.sqrt((q**2).mean())+1e-9),1)
print('sec: music / effects dB');print(' '.join(f"{a}:{db((m*(g*duck)[:,None])[a*sr:(a+1)*sr])}/{db(s[a*sr:(a+1)*sr])}" for a in range(28,53)))
