# NFS Shift: how long is the queue of buffers to delete at each flush?
import socket,sys,time,struct
t0=time.time()
while True:
    try: s=socket.create_connection(('127.0.0.1',9001)); break
    except OSError:
        time.sleep(.2)
        if time.time()-t0>60: raise
s.settimeout(600); buf=b''
s.sendall(b'+')
def pkt():
    global buf
    while True:
        i=buf.find(b'$'); j=buf.find(b'#',i+1)
        if i>=0 and j>=0 and len(buf)>=j+3:
            r=buf[i+1:j]; buf=buf[j+3:]; return r.decode()
        d=s.recv(65536)
        if not d: raise EOFError
        buf+=d
def cmd(p,reply=True):
    s.sendall(b'$%s#%02x'%(p.encode(),sum(p.encode())&255))
    return pkt() if reply else None
rd=lambda a,n: bytes.fromhex(cmd(f'm{a:x},{n:x}'))
def wr(a,b): cmd(f'M{a:x},{len(b):x}:{b.hex()}')
w=lambda a: struct.unpack('<I',rd(a,4))[0]
RM,FL,PAL=0x192e18,0x192e30,0x1cc7f0
for a in (RM,FL,PAL): wr(a,struct.pack('<I',0xe7ffdefe))
end=time.time()+float(sys.argv[1]); n=0; ids=[]; lrs={}
try:
    while time.time()<end:
        r=cmd('c')
        raw=bytes.fromhex(cmd('g')); g=list(struct.unpack('<16I',raw[:64])); pc=g[15]
        t=f'{time.time()-t0:7.2f}'
        if pc==RM:
            wr(g[2]+4*g[12],struct.pack('<I',g[0])); g[15]=pc+4
            n+=1; ids.append(g[0]); lrs[g[14]]=lrs.get(g[14],0)+1
            if g[12]>=100: print(t,'removeBuffer index',g[12],'id',g[0],'sp',hex(g[13]),flush=True)
        elif pc in (FL,PAL):
            g[13]-=20; wr(g[13],struct.pack('<5I',*g[4:8],g[14])); g[15]=pc+4
            v=w(0x316898)
            if pc==PAL or n or not v:
                print(t,'flush' if pc==FL else 'palette','sp',hex(g[13]),'queued',w(0x2e73e0),'vtable',hex(v),'ids',ids[:6],ids[-3:],{hex(k):v for k,v in lrs.items()},flush=True)
            n=0; ids=[]; lrs={}
        else: print('stop',r,hex(pc),hex(g[14]),flush=True); continue
        cmd('G'+(struct.pack('<16I',*g)+raw[64:]).hex())
except Exception as e: print('end',repr(e))
time.sleep(100)
