import sys,subprocess as sp,threading,time,wave; S=sys.argv[1]; sys.path.insert(0,S)
import numpy as np; from hid import Mic
import sys
RAW=sys.argv[1]; R=48000  # the mic's PipeWire node name
rng=np.random.default_rng(1); n=int(R*2.2); f=np.fft.rfftfreq(n,1/R); X=np.fft.rfft(rng.normal(size=n)); X*=np.where((f>30)&(f<16000),1/np.sqrt(np.maximum(f,30)),0); x=np.fft.irfft(X,n); x*=10**(-14/20)/np.sqrt(np.mean(x*x)); x=np.clip(x,-1,1)
w=wave.open(S+'/pink.wav','wb'); w.setparams((1,2,R,0,'NONE','')); w.writeframes((x*32767).astype('<i2').tobytes()); w.close()
m=Mic(); h=lambda r:r.hex(' ') if r else None
print('full exciter mix',h(m.ask(4,2,3,1))); print('full tune',h(m.ask(4,2,3,2))); print('full bb drive',h(m.ask(4,3,3,1)))
bands=[(31,63),(63,90),(90,125),(125,180),(180,250),(250,500),(500,1000),(1000,2000),(2000,4000),(4000,8000),(8000,14000)]
def run(name):
    time.sleep(.25); p=sp.Popen(['pw-record','--raw','--target',RAW,'--channels','1','--rate','48000','--format','f32','-'],stdout=sp.PIPE,stderr=sp.DEVNULL); b=[]
    t=threading.Thread(target=lambda:b.append(p.stdout.read())); t.start(); time.sleep(.7); sp.run(['pw-play',S+'/pink.wav']); time.sleep(.1); p.terminate(); t.join()
    a=np.frombuffer(b[0][:len(b[0])//4*4],'<f4'); a=a[-int(R*2.0):-int(R*.3)]; q=np.abs(np.fft.rfft(a*np.hanning(len(a))))**2; g=np.fft.rfftfreq(len(a),1/R)
    v=np.array([10*np.log10(q[(g>=l)&(g<u)].sum()+1e-20) for l,u in bands]); rms=20*np.log10(np.sqrt(np.mean(a*a))+1e-9)
    global base
    if name=='base': base=v; print('bands Hz  ',' '.join('%6d'%l for l,_ in bands))
    print('%-10s'%name,' '.join('%+6.1f'%z for z in (v-base)),' rms %.1f'%rms,flush=True)
run('base'); run('base again')
for v in (1,2):
    print(' set hpf',v,h(m.ask(8,1,0,v))[:14],'read',h(m.ask(8,1,1))[:14]); run('hpf=%d'%v)
m.ask(8,1,0,0)
for e,nm in ((0,'comp on'),(1,'gate on'),(2,'exciter on'),(3,'bbottom on')):
    m.ask(4,e,2,0,1); print(' enabled reads',h(m.ask(4,e,3,0))[:14]); run(nm); m.ask(4,e,2,0,0)
run('all off')
