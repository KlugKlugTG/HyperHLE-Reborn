import re,sys
# gameplay-only frame stats: frames from T seconds after the first frame
for f in sys.argv[2:]:
    ft=[]
    for l in open(f,errors='replace'):
        m=re.search(r'FRAME-TIMES context=\S+ ms=([\d.,]+)',l)
        if m: ft+=map(float,m[1].split(','))
    t=0;g=[]
    for x in ft:
        t+=x/1000
        if t>float(sys.argv[1]): g.append(x)
    g.sort();n=len(g)
    if n: print(f, 'n',n,'mean %.1f p50 %.1f p90 %.1f p95 %.1f p99 %.1f max %.0f'%(sum(g)/n,g[n//2],g[int(n*.9)],g[int(n*.95)],g[int(n*.99)],g[-1]))
