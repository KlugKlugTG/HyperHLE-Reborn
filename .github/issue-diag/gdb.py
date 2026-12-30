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
A,B=0x12d8250,0x1a6dee8
ORIG=rd(B,4); TRAP=struct.pack('<I',0xe7ffdefe); wr(A,TRAP)
end=time.time()+float(sys.argv[1]); n=0; last=''
try:
    while time.time()<end:
        r=cmd('c')
        raw=bytes.fromhex(cmd('g')); g=list(struct.unpack('<16I',raw[:64])); pc=g[15]
        t=f'{time.time()-t0:7.2f}'; n+=1
        if pc==A:
            last=f'{t} {n} new string ptr {g[0]:#x} len {g[1]:#x} lr {g[14]:#x}'
            if 1:
                print(last,rd(g[0],min(g[1],96)),'end',rd(g[0]+max(0,g[1]-32),64),flush=True)
            g[13]-=8; wr(g[13],struct.pack('<2I',g[7],g[14])); g[15]=pc+4
            if g[1]>300: wr(B,TRAP)
        elif pc==B:
            wr(B,ORIG); print(t,'utf16 length',hex(g[4]),'last:',last,'frame',rd(g[13],0x60).hex(),flush=True)
            g[0]=g[4]; g[15]=pc+4
            if g[4]>0x2000000: print('huge, stop',flush=True); break
        else: print('stop',r,hex(pc),hex(g[14]),flush=True); continue
        cmd('G'+(struct.pack('<16I',*g)+raw[64:]).hex())
except Exception as e: print('end',repr(e))
time.sleep(100)
