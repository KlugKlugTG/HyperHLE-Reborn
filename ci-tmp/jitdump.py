import sys,bisect,collections
pid,ips,mp=sys.argv[1:4]
m={}
for l in open(mp):
    p=l.split()
    if len(p)==3: m[int(p[0],16)]=(int(p[1],16),int(p[2],16))
A=sorted(m); c=collections.defaultdict(dict); out=0; tot=0
for l in open(ips):
    n,ip=l.split(); n=int(n); ip=int(ip,16); tot+=n; i=bisect.bisect(A,ip)-1
    if i>=0 and ip<A[i]+m[A[i]][0]: c[A[i]][ip-A[i]]=n
    elif A and A[0]-65536<ip<A[-1]+65536: c[0][ip]=n
    else: out+=n
print('total',tot,'outside',out)
mem=open(f'/proc/{pid}/mem','rb',0)
for a,d in sorted(c.items(),key=lambda x:-sum(x[1].values()))[:1500]:
    if not a: print('PRELUDE',sum(d.values()),d); continue
    mem.seek(a); b=mem.read(m[a][0])
    print('B %x %x %d %s %s'%(a,m[a][1],sum(d.values()),','.join(f'{k:x}:{v}' for k,v in sorted(d.items())),b.hex()))
