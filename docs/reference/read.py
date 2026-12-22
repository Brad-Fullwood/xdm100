import sys; sys.path.insert(0,sys.argv[1]); from hid import Mic
m=Mic(); h=lambda r:r.hex(' ') if r else None
for e,n in enumerate(('comp','gate','exciter','bigbottom','fx4','fx5')):
    print(n,'ALL',h(m.ask(4,e,1)))
    for p in range(8): print('  par',p,h((m.ask(4,e,3,p) or b'')[:12]) or None)
# Parameter 9 restores factory defaults even on a read (firmware 1.1.0), so it is left out.
for p in (*range(9),*range(10,16)): print("dev",p,h((m.ask(8,p,1) or b"")[:14]) or None)
for p in range(4): print('meter',p,h(m.ask(6,p)))
