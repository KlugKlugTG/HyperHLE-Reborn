import re,sys,json
L=open(sys.argv[1],errors='replace').read().splitlines(); by=sys.argv[2] if len(sys.argv)>2 else 'ms'
n=int(sys.argv[3]) if len(sys.argv)>3 else 9
for i,l in enumerate(L):
    m=re.match(r'\[\s*([\d.]+)\]',l)
    if not m: continue
    if 'RUNTIME-PROFILE interval' in l:
        r=[]
        for k in L[i+1:i+500]:
            q=re.search(r'category=(\S+) calls=(\d+) self_ms=([\d.]+)',k)
            if not q: break
            r.append((q[1],int(q[2]),float(q[3])))
        r.sort(key=lambda x:-(x[2] if by=='ms' else x[1]))
        print(m[1],' '.join(f"{a}:{b}:{c:.0f}" for a,b,c in r[:n]))
ft=[]
for l in L:
    m=re.search(r'FRAME-TIMES context=\S+ ms=([\d.,]+)',l)
    if m: ft+=map(float,m[1].split(','))
if ft:
    t=0;print('hitches >30ms (t since first frame):',end=' ')
    for x in ft:
        t+=x
        if x>30: print(f"{t/1000:.1f}s:{x:.0f}",end=' ')
    print()
