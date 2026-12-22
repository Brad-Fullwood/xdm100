import os,select,glob,time
def path():
    for p in glob.glob('/sys/class/hidraw/*/device/uevent'):
        if '000019F7:00000033' in open(p).read(): return '/dev/'+p.split('/')[4]
class Mic:
    N={2:9,4:28,6:14,8:27}
    def __init__(s): s.fd=os.open(path(),os.O_RDWR|os.O_NONBLOCK)
    def rx(s,t=.25):
        return os.read(s.fd,64) if select.select([s.fd],[],[],t)[0] else None
    def ask(s,rid,*b,t=.25):
        while s.rx(0): pass
        os.write(s.fd,bytes([rid,*b]).ljust(s.N[rid]+1,b'\0'))
        end=time.time()+t
        while time.time()<end:
            r=s.rx(max(0,end-time.time()))
            if r and r[0]==rid-1 and r[1]==(b[0] if b else 0): return r
