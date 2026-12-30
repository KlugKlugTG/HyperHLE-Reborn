"""Temporary: disassemble parts of the app around the playback calls."""
import re, struct, sys, zipfile, plistlib
from capstone import Cs, CS_ARCH_ARM, CS_MODE_THUMB
z = zipfile.ZipFile("/tmp/game.ipa"); pl = next(n for n in z.namelist() if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", n))
d = z.read(pl[:-10] + plistlib.loads(z.read(pl))["CFBundleExecutable"]); o = 0
if d[:4] == b"\xca\xfe\xba\xbe":
    a = [struct.unpack_from(">5I", d, 8 + 20 * k) for k in range(struct.unpack_from(">I", d, 4)[0])]; print([(x[0], x[1]) for x in a])
    o = next((x[2] for x in a if x[1] == 9), a[0][2])
m = d[o:]; n = struct.unpack_from("<I", m, 16)[0]; p = 28; secs = []; segs = []; symtab = dys = None
for _ in range(n):
    c, l = struct.unpack_from("<2I", m, p)
    if c == 1:
        va, vs, fo, fs, _a, _b, ns = struct.unpack_from("<7I", m, p + 24); segs.append((va, vs, fo, fs))
        for k in range(ns):
            q = p + 56 + 68 * k; nm = m[q:q + 16].rstrip(b"\0").decode(); addr, size, off, _al, _ro, _nr, fl, r1, r2 = struct.unpack_from("<9I", m, q + 32); secs.append((nm, addr, size, off, fl, r1, r2))
    elif c == 2: symtab = struct.unpack_from("<4I", m, p + 8)
    elif c == 0xb: dys = struct.unpack_from("<18I", m, p + 8)
    p += l
def off(v):
    for va, vs, fo, fs in segs:
        if va <= v < va + fs: return fo + v - va
def u32(v):
    x = off(v); return struct.unpack_from("<I", m, x)[0] if x is not None else 0
def cs(v):
    x = off(v)
    if x is None: return None
    e = m.index(b"\0", x); s = m[x:e]
    return s.decode("latin1") if 0 < len(s) < 90 and all(32 <= b < 127 for b in s) else None
names = {}
def sym(i):
    s = struct.unpack_from("<I", m, symtab[0] + 12 * i)[0] + symtab[2]; return m[s:m.index(b"\0", s)].decode()
for nm, addr, size, of, fl, r1, r2 in secs:
    t = fl & 0xff
    if t in (6, 7, 8):
        step = r2 if t == 8 else 4
        for k in range(size // step):
            ix = struct.unpack_from("<I", m, dys[12] + 4 * (r1 + k))[0]
            if not ix & 0xc0000000: names[addr + k * step] = sym(ix)
meth = {}
for nm, addr, size, *_ in secs:
    if nm == "__objc_classlist":
        for k in range(size // 4):
            c = u32(addr + 4 * k)
            for cls, sign in ((c, "-"), (u32(c), "+")):
                ro = u32(cls + 16) & ~3; cn = cs(u32(ro + 16)); ml = u32(ro + 20)
                if not ml: continue
                es, ct = u32(ml) & ~3, u32(ml + 4)
                if es != 12 or ct > 2000: continue
                for j in range(ct): meth[u32(ml + 8 + 12 * j + 8) & ~1] = f"{sign}[{cn} {cs(u32(ml + 8 + 12 * j))}]"
starts = sorted(meth); print("methods", len(starts))
md = Cs(CS_ARCH_ARM, CS_MODE_THUMB); md.skipdata = True
def note(v):
    if v in names: return names[v]
    if v in meth or v - 1 in meth: return meth.get(v) or meth[v - 1]
    s = cs(v)
    if s: return repr(s)
    w = u32(v)
    if w in names: return "*" + names[w]
    s = cs(w); return "&" + repr(s) if s else ""
def dump(a, b):
    regs = {}
    for i in md.disasm(m[off(a):off(b)], a):
        if i.address in meth: print("\n" + meth[i.address]); regs = {}
        ex = ""; op = i.op_str
        g = re.match(r"(\w+), \[pc, #(0x[0-9a-f]+|\d+)\]", op)
        if i.mnemonic.startswith("ldr") and g: v = u32(((i.address + 4) & ~3) + int(g[2], 0)); regs[g[1]] = v; ex = f"={v:#x} {note(v)}"
        g = re.match(r"(\w+), #(0x[0-9a-f]+|\d+)$", op)
        if i.mnemonic == "movw" and g: regs[g[1]] = int(g[2], 0)
        if i.mnemonic == "movt" and g and g[1] in regs: regs[g[1]] |= int(g[2], 0) << 16
        g = re.match(r"(\w+), pc$", op)
        if i.mnemonic == "add" and g and g[1] in regs: v = (regs[g[1]] + i.address + 4) & 0xffffffff; regs[g[1]] = v; ex = f"={v:#x} {note(v)}"
        g = re.match(r"#(0x[0-9a-f]+)$", op)
        if i.mnemonic in ("bl", "blx") and g: ex = note(int(g[1], 16))
        print(f"{i.address:#x} {i.mnemonic} {op}  {ex}".rstrip())
tx = next(x for x in secs if x[0] == "__text")
def callers(t):
    r = []
    for a in range(tx[1], tx[1] + tx[2] - 4, 2):
        h1, h2 = struct.unpack_from("<2H", m, off(a))
        if h1 & 0xf800 == 0xf000 and h2 & 0xd000 in (0xd000, 0xc000):
            S = h1 >> 10 & 1; J1 = h2 >> 13 & 1; J2 = h2 >> 11 & 1; I1 = 1 - (J1 ^ S); I2 = 1 - (J2 ^ S)
            im = S << 24 | I1 << 23 | I2 << 22 | (h1 & 0x3ff) << 12 | (h2 & 0x7ff) << 1
            if im & 1 << 24: im -= 1 << 25
            if a + 4 + im == t: r.append(a)
    return r
def enc(a): return max([x for x in starts if x <= a] or [0])
done = set()
for t in [int(x, 16) for x in sys.argv[1].split(",")]:
    c = callers(t); print(f"### callers of {t:#x}:", [(hex(x), meth.get(enc(x))) for x in c])
    for x in c:
        s = enc(x)
        if s in done: continue
        done.add(s); e = min([y for y in starts if y > s] + [s + 0x600]); dump(s, min(e, s + 0x700))
for a, n in meth.items():
    if re.search(sys.argv[2], n) and a not in done:
        done.add(a); e = min([y for y in starts if y > a] + [a + 0x400]); dump(a, min(e, a + 0x500))

# methods that load any of these selectors
want = re.compile(sys.argv[3]); refs = {}
sr = next(x for x in secs if x[0] == "__objc_selrefs")
sel = {sr[1] + 4 * k: cs(u32(sr[1] + 4 * k)) for k in range(sr[2] // 4)}
for a in range(tx[1], tx[1] + tx[2] - 4, 4):
    v = u32(a)
    if v in sel and sel[v] and want.fullmatch(sel[v]): refs.setdefault(enc(a), set()).add(sel[v])
print("### selector users:", {meth.get(k): v for k, v in refs.items()})
for a in refs:
    if a and a not in done:
        done.add(a); e = min([y for y in starts if y > a] + [a + 0x600]); dump(a, min(e, a + 0x900))
