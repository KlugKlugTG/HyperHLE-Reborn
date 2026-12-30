# Om Nom Run: who makes the garbage-collected heap grow?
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
import zlib,base64
TRAP=struct.pack('<I',0xe7ffdefe); X=0x1a27f24; wr(X,TRAP)
def dump(name,a,n):
    out=b''.join(rd(a+i,min(0x800,n-i)) for i in range(0,n,0x800))
    print('DUMP',name,hex(a),base64.b64encode(zlib.compress(out)).decode(),flush=True)
end=time.time()+float(sys.argv[1]); n=0
try:
    while time.time()<end:
        r=cmd('c')
        raw=bytes.fromhex(cmd('g')); g=list(struct.unpack('<16I',raw[:64])); pc=g[15]
        t=f'{time.time()-t0:7.2f}'
        if pc!=X: print('stop',r,hex(pc),hex(g[14]),flush=True); break
        n+=1; print(t,'after expansion: block',hex(g[0]),'size',hex(g[6]),'flags',g[10],flush=True)
        if g[0]==0:
            fails=globals().get('fails',0)+1
            if fails==3:
                dump('common',0x2b4e000,0x2000)
                for i,x in enumerate((0x2b4e7b4,0x2b4e7b8,0x2b4e7bc,0x2b4e7c0)): dump('bl%d'%i,w(x),0x20000)
                dump('arrays',0x2b681f4,0x78300)
                tops=[w(0x2b681f4+0x77270+4*i) for i in range(1024)]
                for i,x in enumerate(tops):
                    if x!=max(tops,key=tops.count): dump('top%d'%i,x,0x1010)
                heads=[w(0x2b4e804+4*i) for i in range(61)]
                for k,h in enumerate(heads):
                    c=0
                    while h and c<200:
                        hd=rd(w(w(0x2b681f4+0x77270+4*(h>>22))+4*(h>>12&1023)),0x20); print('free',k,hex(h),hd.hex(),flush=True)
                        h=struct.unpack('<I',hd[:4])[0]; c+=1
                break
        g[2]=1; g[15]=pc+4
        cmd('G'+(struct.pack('<16I',*g)+raw[64:]).hex())
except Exception as e: print('end',repr(e))
time.sleep(100)
