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
BP=0x1a2cb58
wr(BP,struct.pack('<I',0xe7ffdefe))
end=time.time()+float(sys.argv[1]); n=0
try:
    while time.time()<end:
        r=cmd('c')
        raw=bytes.fromhex(cmd('g')); g=list(struct.unpack('<16I',raw[:64])); pc=g[15]
        t=f'{time.time()-t0:7.2f}'
        if pc!=BP: print('stop',r,hex(pc),hex(g[14]),flush=True); continue
        n+=1; fp=g[7]; tr=[]
        for _ in range(45):
            if fp<0x1000 or fp&3: break
            nfp,lr=struct.unpack('<II',rd(fp,8)); tr.append(lr)
            if nfp<=fp: break
            fp=nfp
        print(t,n,'mmap',hex(g[0]),'len r4',hex(g[4]),'sp',hex(g[13]),' '.join(f'{x:x}' for x in tr),flush=True)
        # emulate cmn r0, #1 (never -1 here unless out of memory)
        if g[0]==0xffffffff: print('out of memory',flush=True); break
        cpsr=struct.unpack('<I',raw[-4:])[0]
        g[15]=0x1a2cb60
        cmd('G'+(struct.pack('<16I',*g)+raw[64:]).hex())
except Exception as e: print('end',repr(e))
time.sleep(100)
