#!/usr/bin/env python3
"""Compare two tool revisions with no emulator binaries or game packages."""

from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

from PIL import Image


CONTROL = r"""#!/usr/bin/python3
import sys
import tkinter as tk

if "--early-quit" in sys.argv:
    sys.exit(23)
root = tk.Tk()
root.title("SyntheticCompatibilityControl")
root.geometry("480x320+25+25")
canvas = tk.Canvas(root, background="#123456", bd=0, highlightthickness=0)
canvas.pack(fill="both", expand=True)
button = canvas.create_rectangle(180, 120, 300, 200, fill="#db7733", outline="")
def press(event):
    print(f"TOUCH-DIAG #1 x={event.x} y={event.y}", flush=True)
def release(event):
    print(f"TOUCH-END #1 x={event.x} y={event.y}", flush=True)
    if 180 <= event.x < 300 and 120 <= event.y < 200:
        canvas.itemconfig(button, fill="#339955")
        print("CONTROL changed on release", flush=True)
def tick():
    print("EAGLContext synthetic FPS: 60.0", flush=True)
    root.after(110, tick)
canvas.bind("<ButtonPress-1>", press)
canvas.bind("<ButtonRelease-1>", release)
print("CPU emulation begins now.", flush=True)
root.after(10, tick)
root.mainloop()
"""


def exec_checked(args, expected=0, **kwargs):
    result = subprocess.run(args, capture_output=True, text=True, timeout=45, **kwargs)
    if result.returncode != expected:
        raise RuntimeError(f"{args}: {result.returncode}\n{result.stdout}\n{result.stderr}")
    return result.stdout


def color(path, sample):
    with Image.open(path) as raw:
        image = raw.convert("RGB")
        assert image.size == (480, 320), (path, image.size)
        return image.getpixel(sample), sha256(image.tobytes()).hexdigest()


def drive(source, selector, work):
    # The empty positional placeholder is not an app. The Tk probe ignores it.
    control, placeholder = work / "control.py", work / "placeholder"
    app_root = work / selector
    output = {}
    for mode, position, expected in (
        ("control-action", ".5,.5", 0), ("missed-action", ".12,.12", 1),
        ("early-exit", None, 1),
    ):
        out = app_root / mode
        shell = ["xvfb-run", "-a", "-s", "-screen 0 1280x960x24", sys.executable,
                 str(source / "dev-scripts/ai-tap-sequence.py"), str(placeholder),
                 "--exe", str(control), "--cwd", str(work), "--out", str(out),
                 "--window-title", "SyntheticCompatibilityControl", "--final-wait", "0.7"]
        if position is None:
            shell.extend(["--", "--early-quit"])
        else:
            shell.extend(["--step", "1.2:" + position, "--step", ".2:-",
                          "--require-touch-delivery", "--require-frame-content",
                          "--require-frame-change", "--require-eagl-frames"])
        stdout = exec_checked(shell, expected)
        metrics = json.loads((out / "metrics.json").read_text())
        if mode == "early-exit":
            assert "never appeared" in stdout and "23" in stdout, stdout
            if selector == "candidate":
                assert metrics["emulator_exit_before_cleanup"] == 23
                assert metrics["window_found"] is False
            continue
        log = (out / "emulator.log").read_text()
        assert log.count("TOUCH-DIAG #") == 1 and log.count("TOUCH-END #") == 1
        assert ("CONTROL changed on release" in log) == (mode == "control-action")
        old, old_sha = color(out / "step00.png", (240, 160))
        final, final_sha = color(out / "final.png", (240, 160))
        assert old == (219, 119, 51), (mode, old)
        assert final == ((51, 153, 85) if mode == "control-action" else old), (mode, final)
        if selector == "candidate":
            assert metrics["emulator_exit_before_cleanup"] is None
            assert metrics["window_found"] is True
        output[mode] = old_sha, final_sha
    print(selector, output, flush=True)
    return output


def dump(destination, payload):
    destination.write_text(json.dumps(payload), encoding="utf-8")


def summary_control(baseline, candidate, work):
    path = Path("dev-scripts/compatibility")
    before = (baseline / path / "games.json").read_bytes()
    assert (candidate / path / "games.json").read_bytes() == before
    games = json.loads(before)
    ids = [entry["id"] for entry in games]
    selector = candidate / path / "select_fixtures.py"
    default = dict(os.environ)
    default.pop("SELECTED_FIXTURE_IDS", None)
    default.pop("REQUESTED_FIXTURE_IDS", None)
    assert json.loads(exec_checked([sys.executable, str(selector)], cwd=candidate,
                                   env=default)) == ids and len(ids) == 72
    data = work / "matrix"
    control = ids[0]
    for fixture_id in ids:
        directory = data / f"compatibility-game-{fixture_id}"
        directory.mkdir(parents=True)
        payload = {"id": fixture_id, "status": "skipped", "reason": "synthetic placeholder"}
        if fixture_id == control:
            shots = directory / "shots"
            shots.mkdir()
            for name in ("step00.png", "final.png"):
                shutil.copyfile(work / "candidate" / "control-action" / name, shots / name)
            (shots / "emulator.log").write_text("CPU emulation begins now.\n", encoding="utf-8")
            payload = {"id": control, "status": "observed", "tap_exit": 0,
                       "audio": {"status": "unavailable"}, "frames": [
                           {"name": "step00.png", "screen": "visible"},
                           {"name": "final.png", "screen": "visible"}],
                       "metrics": {"emulator_exit_before_cleanup": None, "window_found": True}}
        dump(directory / "result.json", payload)

    def summarize(source, label, expected=0, selected=None):
        env = {**default}
        if selected is not None:
            env["SELECTED_FIXTURE_IDS"] = json.dumps(selected)
        report = work / label
        exec_checked([sys.executable, str(source / path / "summarize.py"), str(data),
                      str(report)], cwd=source, env=env, expected=expected)
        return json.loads((report / "results.json").read_text())

    previous, current = [summarize(source, label) for source, label in
                         [(baseline, "trunk-summary"), (candidate, "candidate-summary")]]
    for report in (previous, current):
        assert list(report) == ids
        assert [x["status"] for x in report.values()] == ["observed", *(["skipped"] * 71)]
    assert current[control]["visual_outcome"] == "Probe completed"
    assert current[control]["visual_signals"] == ["launched"]
    assert "visual_outcome" not in previous[control]
    (data / f"compatibility-game-{ids[-1]}" / "result.json").unlink()
    summarize(baseline, "trunk-missing", expected=1)
    summarize(candidate, "candidate-missing", expected=1)
    assert list(summarize(candidate, "candidate-subset", selected=[control])) == [control]
    summarize(candidate, "candidate-missing-selected", expected=1, selected=[ids[-1]])
    print("Default manifest: the same 72 rows in order. Missing default rows fail both; "
          "candidate subset accepts only intentional omissions.", flush=True)


if __name__ == "__main__":
    baseline, candidate = map(Path, sys.argv[1:])
    with TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as folder:
        work = Path(folder)
        control = work / "control.py"
        control.write_text(CONTROL, encoding="utf-8")
        control.chmod(0o755)
        (work / "placeholder").touch()
        assert drive(baseline, "baseline", work) == drive(candidate, "candidate", work)
        summary_control(baseline, candidate, work)
        print("Paired X11 touch, visual action and negative controls passed.")
