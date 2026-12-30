"""Temporary: run one app with a virtual microphone and record its output."""
import json, math, os, re, struct, subprocess, sys, time, urllib.parse, wave, shutil
from array import array
from pathlib import Path
G = {
 "larry": ("talking-larry-1.1", "Talking Larry 1.1.ipa"),
 "larry-ipad": ("talking-larry-the-bird-for-ipad", "Talking Larry the Bird for iPad 1.1.ipa"),
 "lila": ("talking-lila-the-fairy-1.0.1-i-os-4.0", None),
 "rex": ("talking-rex-1.1", "Talking Rex 1.1.ipa"),
 "ben-1": ("talking-ben-1.1", None),
 "ben-3": ("talking-ben-the-dog-3.3", "Talking_Ben_the_Dog_3.3.ipa"),
 "santa": ("talking-santa-for-i-pad-hd-3.2.1", None),
 "ginger": ("talking-ginger-1.4", "Talking Ginger 1.4.ipa"),
 "gina": ("talking-gina-the-giraffe-for-iphone", "Talking Gina the Giraffe 2.0.ipa"),
 "tom": ("talking-tom-cat-for-iphone", "Talking Tom Cat 1.4.ipa"),
 "tom2": ("talking-tom-2-2.0-i-pad", "Talking Tom 2 2.0 iPad.ipa"),
 "roby": ("talking-roby", "Talking Roby 1.2.ipa"),
 "carl": ("talking-carl-ios-original-version-versions", "Talking Carl 2.1.ipa"),
}
game, build = sys.argv[1:3]
for g in json.load(open("dev-scripts/compatibility/games.json")):
    u = urllib.parse.unquote(g.get("url", "")).split("/download/", 1)
    if len(u) == 2: G[g["id"]] = tuple(u[1].split("/", 1))
item, name = G[game]
out = Path("results").resolve(); out.mkdir(exist_ok=True)
sh = lambda *a, **k: subprocess.run(a, check=True, **k)
import zipfile, plistlib, urllib.request
def get(u): return urllib.request.urlopen(urllib.request.Request(u, headers={"User-Agent": "HyperHLE-CI"}), timeout=60).read()
def encrypted(ipa):
    z = zipfile.ZipFile(ipa); pl = next(n for n in z.namelist() if re.fullmatch(r"Payload/[^/]+\.app/Info\.plist", n))
    d = z.read(pl[:-10] + plistlib.loads(z.read(pl))["CFBundleExecutable"]); ofs = [0]
    if d[:4] == b"\xca\xfe\xba\xbe": ofs = [struct.unpack_from(">5I", d, 8 + 20 * k)[2] for k in range(struct.unpack_from(">I", d, 4)[0])]
    for o in ofs:
        n = struct.unpack_from("<I", d, o + 16)[0]; p = o + 28
        for _ in range(n):
            c, l = struct.unpack_from("<2I", d, p)
            if c == 0x21 and struct.unpack_from("<I", d, p + 16)[0]: return True
            p += l
    return False
def candidates():
    if name: yield item, name
    more = [item]
    for q in (*(["Talking Santa for iPad HD 3.2.1", "Talking_Santa_for_iPad_HD_3.2.1", "talking santa 3.2"] if game == "santa" else []), f"talking {game.split('-')[0]} ipa", f"talking {game.split('-')[0]} ios"):
        try: more += [x["identifier"] for x in json.loads(get("https://archive.org/advancedsearch.php?" + urllib.parse.urlencode({"q": q, "fl[]": "identifier", "rows": 40, "output": "json"})))["response"]["docs"]]
        except Exception as e: print(q, e)
    for i in dict.fromkeys(more):
        try: fs = json.loads(get("https://archive.org/metadata/" + i)).get("files", [])
        except Exception: continue
        for f in fs:
            n = f["name"]
            if n.lower().endswith(".ipa") and game.split("-")[0] in n.lower() and "iap" not in n.lower() and (game != "santa" or "3.2" in n) and int(f.get("size", 0)) < 140e6: yield i, n
for k, (i, n) in enumerate(candidates()):
    if k > 9: sys.exit("no unencrypted copy found")
    try:
        sh("curl", "-fLsS", "--retry", "3", "--retry-all-errors", "--max-time", "300", "-o", "/tmp/game.ipa", f"https://archive.org/download/{i}/{urllib.parse.quote(n)}")
        e = encrypted("/tmp/game.ipa")
    except Exception as x: print("skip", i, n, repr(x)[:120]); continue
    print("candidate", i, n, "encrypted" if e else "usable")
    if not e: item, name = i, n; break
else: sys.exit("no unencrypted copy found")
R = 44100
BURST, PERIOD = 1.2, 9.0
pcm = array("h")
for n in range(int(PERIOD * R)):
    t = n / R - 1.0
    v = 0
    if 0 <= t < BURST:
        e = min(1, t / .03, (BURST - t) / .03) * (.65 + .35 * math.sin(2 * math.pi * 5 * t))
        v = 13000 * e * sum(math.sin(2 * math.pi * 220 * h * t) / h for h in range(1, 7)) / 1.6
    pcm.append(int(max(-32000, min(32000, v))))
with wave.open("/tmp/voice.wav", "wb") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(R); w.writeframes(pcm.tobytes())
sh("pulseaudio", "--start", "--exit-idle-time=-1")
sh("pactl", "load-module", "module-null-sink", "sink_name=speaker")
sh("pactl", "load-module", "module-null-sink", "sink_name=voice")
sh("pactl", "load-module", "module-remap-source", "master=voice.monitor", "source_name=mic")
sh("pactl", "set-default-sink", "speaker"); sh("pactl", "set-default-source", "mic")
voice = subprocess.Popen(["bash", "-c", "while :; do paplay --device=voice /tmp/voice.wav; done"], start_new_session=True)
def rec(dev, path): return subprocess.Popen(["parecord", "--device=" + dev, "--raw", "--rate=22050", "--format=s16le", "--channels=1", path])
recs = [rec("speaker.monitor", "/tmp/speaker.pcm"), rec("voice.monitor", "/tmp/mic.pcm")]
steps = {"ben-3": "14:- 5:- 60:- 80:- 40:0.5,0.33 6:0.5,0.33 6:0.5,0.79 14:- 30:-", "santa": "60:- 40:- 9:- 9:- 9:- 9:0.5,0.4 9:- 20:-", "rex": "14:- 14:- 14:- 5:0.5,0.4 4:0.12,0.9 6:0.9,0.9 14:-"}.get(game) or "14:- 14:- 14:- 14:- 6:0.5,0.55 6:- 14:-"
os.environ["DISPLAY"] = ":99"
xvfb = subprocess.Popen(["Xvfb", ":99", "-screen", "0", "1280x1100x24"]); time.sleep(2)
Path("/tmp/dialogs.sh").write_text("""first=
while sleep 4; do
  w=$(xdotool search --onlyvisible --name '.*' 2>/dev/null)
  for i in $w; do [ -z "$first" ] && first=$i; done
  n=$(echo "$w" | wc -w)
  if [ $n -gt 1 ]; then for i in $w; do [ $i = $first ] || { echo "$(date +%T) dialog $i $(xdotool getwindowname $i) $(xdotool getwindowgeometry $i | tr '\\n' ' ')"; xdotool windowfocus $i key Return; }; done; fi
done
""")
dialogs = subprocess.Popen(["bash", "/tmp/dialogs.sh"], stdout=open("/tmp/dialogs.log", "w"), stderr=subprocess.STDOUT)
cmd = ["timeout", "--kill-after=5s", "560s", "python3", "dev-scripts/ai-tap-sequence.py",
       "/tmp/game.ipa", "--exe", str(Path("emulator/HyperHLE").resolve()), "--cwd", str(Path("emulator").resolve()), "--out", str(out / "shots")]
for s in steps.split(): cmd += ["--step", s]
cmd += ["--final-wait", "4", "--", "--no-error-popup", "--overlay=off"]
env = dict(os.environ, ALSOFT_DRIVERS="pulse", LIBGL_ALWAYS_SOFTWARE="1", RUST_BACKTRACE="1", TOUCHHLE_FRAME_TIMES="1", **({"DIAG620": "audio"} if game in ("larry", "tom") else {"TOUCHHLE_PROFILE_RUNTIME": "1", "TOUCHHLE_TRACE_GUEST_THREADS": "1"} if game in ("ben-3", "rex", "tom2") else {}))
with open(out / "tap.log", "w") as f: code = subprocess.run(cmd, env=env, stdout=f, stderr=subprocess.STDOUT).returncode
for r in recs: r.terminate(); r.wait()
dialogs.kill(); xvfb.kill(); print("DIALOGS", open("/tmp/dialogs.log").read()[-1500:])
os.killpg(voice.pid, 15)
def env_of(path):
    a = array("h"); a.frombytes(open(path, "rb").read()[: os.path.getsize(path) // 2 * 2]); W = 11025
    r = []
    for i in range(0, len(a) - W, W):
        s = a[i:i + W]; rms = math.sqrt(sum(x * x for x in s) / W); z = sum((s[k] < 0) != (s[k + 1] < 0) for k in range(W - 1))
        r.append((round(rms), z))
    return r
print(f"##### {game} {build}: {name} exit={code}")
sp, mi = env_of("/tmp/speaker.pcm"), env_of("/tmp/mic.pcm")
print("AUDIO half-second rms, mic row then speaker row")
for i in range(0, max(len(sp), len(mi)), 40):
    print(f"  {i/2:5.0f}s mic", " ".join("%5d" % x[0] for x in mi[i:i + 40])); print("        spk", " ".join("%5d" % x[0] for x in sp[i:i + 40]))
sh("ffmpeg", "-loglevel", "error", "-y", "-f", "s16le", "-ar", "22050", "-ac", "1", "-i", "/tmp/speaker.pcm", str(out / "speaker.ogg"))
log = ""
for p in ("HyperHLE_log.txt",):
    q = Path("emulator") / p
    if q.exists(): shutil.copy(q, out / "log.txt"); log = q.read_text(errors="replace")
print("LOG lines", log.count("\n"))
shape = {}
for l in log.splitlines():
    k = re.sub(r"0x[0-9a-fA-F]+", "0xX", l); k = re.sub(r"\d+", "N", k)[:230]; shape[k] = shape.get(k, 0) + 1
bad = re.compile(r"warn|error|panic|unimpl|unsupport|fail|stub|exit|exception|not found|abort", re.I)
print("--- frequent problems")
for k, c in sorted(((k, c) for k, c in shape.items() if bad.search(k)), key=lambda x: -x[1])[:45]: print(f"{c:6} {k}")
print("FPS", re.findall(r"FPS: ([0-9.]+)", log)[-90:])
if game in ("ben-3", "rex", "tom2"):
    tot = {}
    for l in log.splitlines():
        m = re.search(r"category=(\S+) calls=(\d+) self_ms=([\d.]+)", l)
        if m: x = tot.setdefault(m[1], [0, 0.0]); x[0] += int(m[2]); x[1] += float(m[3])
    print("--- profile totals")
    for k, v in sorted(tot.items(), key=lambda x: -x[1][1])[:32]: print(f"{v[1]:10.0f} ms {v[0]:9} {k}")
    sd = [l for l in log.splitlines() if "STALL-DIAG" in l or re.match(r"\s*(#|\d+\.|Thread|Stack|0x)", l)]
    print("--- stall diag"); print("\n".join(x[:220] for x in sd[len(sd) // 2:len(sd) // 2 + 120]))
print("--- DIAG"); print("\n".join(l[:330] for l in log.splitlines() if "DIAG620" in l)[:30000])
print("--- trace")
if game == "ben-3":
    al = log.splitlines(); ix = max([k for k, l in enumerate(al) if "found existing dir path" in l] or [0])
    seen = {}
    for l in [l for l in al[ix:] if "FPS" not in l and "PROFILE" not in l][:4000]:
        k = re.sub(r"0x[0-9a-f]+|\d+", "#", l); seen[k] = seen.get(k, 0) + 1
        if seen[k] <= 3: print("AFTER", l[:260])
    log = "\n".join(l for l in al if "MSGTRACE" not in l)
tl = [l for l in log.splitlines() if not re.search(r"FPS|RUNTIME-PROFILE|FRAME-TIME|unhandled ext|unimplemented import|WARNING|Deprec", l)]
prev = None; shown = 0
for l in tl:
    k = re.sub(r"0x[0-9a-f]+|\d+", "#", l)[:52]
    if k == prev: rep += 1; continue
    prev = k; rep = 0; print(l[:300].replace('HyperHLE::dyld: D620 ','')); shown += 1
    if shown > 1500: break
print("--- tail"); print("\n".join(l[:260] for l in log.splitlines()[-18:]))
print("--- tap tail"); print("\n".join((out / "tap.log").read_text(errors="replace").splitlines()[-14:]))
import base64
sh("bash", "-c", "cd results/shots && montage step0[0-9].png -tile 9x1 -geometry 190x285+2+2 -quality 55 /tmp/sheet.jpg")
b = base64.b64encode(open("/tmp/sheet.jpg", "rb").read()).decode()
print("SHEET-BEGIN"); print("\n".join(b[k:k + 4000] for k in range(0, len(b), 4000))); print("SHEET-END")
