import socket,sys,time,struct
B={}
for a in sys.argv[2:]:
    a,n=a.split('=',1); B[int(a,16)]=n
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
O={a:rd(a,2) for a in B}
for a in B: wr(a,b'\x00\xbe')
seen={}; last=[]; end=time.time()+float(sys.argv[1])
try:
    while True:
        r=cmd('c')
        g=struct.unpack('<16I',bytes.fromhex(cmd('g'))[:64]); pc=g[15]&~1
        if pc not in O: print('stop',r,hex(pc),hex(g[14])); continue
        n=B[pc]
        if n.startswith('@'): v=(g[0],g[1])
        else:
            try: v=struct.unpack('<i',rd(g[0]+8,4))
            except Exception: v=('?',)
        k=(n,)+v; seen[k]=seen.get(k,0)+1
        if seen[k]<4: print(f'{time.time()-t0:7.2f} {n} {v} lr={g[14]:x}',flush=True)
        last=(last+[k])[-40:]
        op=struct.unpack('<H',O[pc])[0]; assert op>>9==0x5a,hex(op)
        l=[g[i] for i in range(8) if op>>i&1]+([g[14]] if op&256 else [])
        g=list(g); g[13]-=4*len(l); wr(g[13],struct.pack('<%dI'%len(l),*l)); g[15]=pc+2
        raw=bytes.fromhex(cmd('g')); cmd('G'+(struct.pack('<16I',*g)+raw[64:]).hex())
        if time.time()>end:
            for a in O: wr(a,O[a])
            cmd('c',False); break
except Exception as e: print('end',repr(e))
print('LAST',*last,sep='\n '); print('COUNTS'); [print(v,k) for k,v in sorted(seen.items(),key=lambda x:-x[1])[:40]]
time.sleep(100)
