"""Windows-only, bounded, isolated replay for the synthetic #432 UIKit fixture."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import subprocess
import sys
import time

from PIL import Image
import pywintypes
import win32con
import win32gui
import win32process


ROOT, BUNDLE, OUT = map(lambda x: Path(x).resolve(), sys.argv[1:4])
EXPECTED = sys.argv[4]
SCENARIO = sys.argv[5]
assert EXPECTED in ("trunk", "aggregate", "checkpoint")
assert SCENARIO in ("normal", "stall", "stall-resign")
OUT.mkdir(parents=True, exist_ok=True)
APP = BUNDLE / "HyperHLE_apps" / "TestApp.app"
info_path = APP / "Info.plist"
info = plistlib.loads(info_path.read_bytes())
if SCENARIO != "normal":
    info["CFBundleIdentifier"] = "com.hyperhle.lifecycle.fixture." + SCENARIO
    info_path.write_bytes(plistlib.dumps(info, fmt=plistlib.FMT_BINARY))
APP_ID = info["CFBundleIdentifier"]
PLIST = BUNDLE / "HyperHLE_sandbox" / APP_ID / "Library" / "Preferences" / (APP_ID + ".plist")
assert not PLIST.exists() and not (BUNDLE / "HyperHLE_auto_launch.txt").exists()
spec = importlib.util.spec_from_file_location("tap", ROOT / "dev-scripts" / "ai-tap-sequence.py")
tap = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tap)
records = []
children = []
handles = []
deadline = 100


def wait(p, name, predicate):
    limit = time.monotonic() + deadline
    while time.monotonic() < limit:
        value = predicate()
        if value:
            return value
        if p.poll() is not None:
            raise RuntimeError(f"{name}: PID {p.pid} exited {p.returncode}")
        time.sleep(.2)
    raise TimeoutError(f"{name}: PID {p.pid} alive, condition unmet")


def log(phase):
    return (OUT / (phase + ".log")).read_text(encoding="utf-8", errors="replace")


def start(phase):
    env = dict(os.environ)
    env.pop("HYPERHLE_AUTO_LAUNCH", None)
    env["ALSOFT_DRIVERS"] = "null"
    fh = (OUT / (phase + ".log")).open("wb", buffering=0)
    handles.append(fh)
    p = subprocess.Popen(
        [str(BUNDLE / "HyperHLE.exe"), str(APP), "--debug-log"], cwd=BUNDLE, env=env,
        stdout=fh, stderr=subprocess.STDOUT, creationflags=subprocess.CREATE_NO_WINDOW,
    )
    children.append(p)
    records.append({"phase": phase, "pid": p.pid})
    return p


def own_window(pid):
    found = []
    def cb(hwnd, _):
        if (win32gui.IsWindowVisible(hwnd) and
            win32process.GetWindowThreadProcessId(hwnd)[1] == pid and
            "HyperHLE" in win32gui.GetWindowText(hwnd)):
            found.append(hwnd)
    win32gui.EnumWindows(cb, None)
    return found[0] if len(found) == 1 else None


def snap(p, phase, kind):
    def check():
        hwnd = own_window(p.pid)
        if hwnd is None:
            return False
        path = OUT / (phase + ".png")
        try:
            tap.screenshot(hwnd, path)
        except (OSError, pywintypes.error):
            return False
        with Image.open(path) as im:
            small = im.convert("RGB").resize((64, 64))
            data = list(small.getdata())
            red = sum(r > 145 and r > g*1.7 and r > b*1.7 for r,g,b in data) / len(data)
            green = sum(g > 110 and g > r*1.7 and g > b*1.7 for r,g,b in data) / len(data)
            bins = {(r//32, g//32, b//32) for r,g,b in data}
            ok = (red > .30 if kind == "red" else green > .30 if kind == "green"
                  else max(red,green) < .25 and len(bins) >= 12)
        if not ok or win32process.GetWindowThreadProcessId(hwnd)[1] != p.pid:
            return False
        records.append({"phase":phase, "pid":p.pid, "hwnd":hwnd,
                        "class":win32gui.GetClassName(hwnd), "colors":len(bins),
                        "red":round(red,3), "green":round(green,3)})
        return hwnd
    return wait(p, "verified window and " + kind + " screenshot", check)


def close_owned(p, hwnd):
    if own_window(p.pid) != hwnd:
        raise RuntimeError("Lost exact HWND owner before native close")
    win32gui.PostMessage(hwnd, win32con.WM_SYSCOMMAND, win32con.SC_CLOSE, 0)


def finish_session(p, phase, hwnd):
    close_owned(p, hwnd)
    ordered = ["Game window closed; saving app state", "HH432: TERMINATION WRITE",
               "No app specified, opening app picker."]
    def transitioned():
        s = log(phase)
        positions = [s.find(m) for m in ordered]
        return min(positions) >= 0 and positions == sorted(positions)
    wait(p, "native close -> termination -> picker markers", transitioned)
    picker = snap(p, phase + "-picker", "picker")
    check_prefs(phase, ("first", None) if EXPECTED == "trunk" else ("first", "on-terminate"))
    close_owned(p, picker)
    code = p.wait(timeout=35)
    if code: raise RuntimeError(f"Picker close exited {code} (expected 0)")
    if EXPECTED == "checkpoint":
        writes = [line for line in log(phase).splitlines()
                  if "[(NSDictionary *)" in line and "writeToFile:" in line
                  and (APP_ID + ".plist") in line]
        assert len(writes) == (2 if phase == "first" else 1), writes
        print(f"HH432: {phase} wrote the defaults plist {len(writes)} time(s)")


def check_prefs(phase, values):
    if PLIST.exists():
        data = PLIST.read_bytes()
        prefs = plistlib.loads(data)
        digest = hashlib.sha256(data).hexdigest()
    else:
        prefs, digest = {}, None
    actual = (prefs.get("HH432Early"), prefs.get("HH432Late"))
    records.append({"phase":phase+"-persisted", "sha256":digest,
                    "values":actual, "expected":values})
    assert actual == values, (EXPECTED, SCENARIO, phase, actual, values)
    marker = prefs.get("HH432Nested", {}).get("value")
    assert marker == (values[1] or values[0]), (marker, values)


try:
    first = start("first")
    wait(first, "guest READY", lambda: "HH432: READY" in log("first"))
    hwnd = snap(first,"first-guest","red")
    if SCENARIO == "normal":
        finish_session(first, "first", hwnd)
        again = start("second")
        assert first.pid != again.pid
        expected = "HH432: EARLY ONLY" if EXPECTED == "trunk" else "HH432: RESTORED"
        wait(again, expected, lambda: expected in log("second"))
        assert "HH432: READY" not in log("second")
        finish_session(again, "second", snap(again,"second-guest","red" if EXPECTED=="trunk" else "green"))
        print(f"OBSERVED {EXPECTED} normal: {expected}")
    else:
        close_owned(first, hwnd)
        wait(first, "forced callback fixture", lambda: "HH432: CONTROLLED STALL" in log("first"))
        assert "Game window closed; saving app state" in log("first")
        assert "No app specified, opening app picker." not in log("first")
        assert first.poll() is None
        wanted = (None, None) if EXPECTED == "aggregate" else ("first", None)
        check_prefs("during-controlled-stall", wanted)
        # Deliberate interruption, only this fixture process in the scratch CWD.
        first.kill()
        first.wait(timeout=15)
        check_prefs("after-controlled-kill", wanted)
        again = start("second")
        assert again.pid != first.pid
        expected = "HH432: READY" if EXPECTED == "aggregate" else "HH432: EARLY ONLY"
        wait(again, expected, lambda: expected in log("second"))
        snap(again,"second-guest","red")
        print(f"OBSERVED {EXPECTED} controlled interruption: {expected}")

finally:
    for p in children:
        if p.poll() is None:
            p.kill()
            p.wait()
    for f in handles: f.close()
    (OUT / "events.json").write_text(json.dumps(records, indent=2))
    for path in sorted(OUT.glob("*.log")):
        print(path.name + ": " + path.read_text(encoding="utf-8",errors="replace")[-4200:])
