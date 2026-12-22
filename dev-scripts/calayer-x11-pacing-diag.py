"""Benchmarks SDL swap call cadence, not physical scanout or game compatibility.

Only the repo's synthetic TestApp is launched. A fresh application in each
condition runs the same CALayer test 14 animation, on the hosted Xvfb display.
"""
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import signal
import statistics
import subprocess
import sys
import time

ROOT = Path.cwd()
OUT = ROOT / "pacing"
EXE = ROOT / "target/debug/HyperHLE"
APP = ROOT / "tests/TestApp.app"
WINDOW_SECONDS = 6.0
OPS = runpy.run_path(str(ROOT / "dev-scripts/ai-tap-sequence.py"))
EVENT = re.compile(r"^\s*(\d+)\s+(\d+\.\d+):\s+(\S*):calayer_pacing_(swap|done):")


def call(*args):
    subprocess.run(args, check=True, timeout=12)


def output(*args):
    return subprocess.check_output(args, text=True, timeout=12)


def navigate(proc, dest):
    hwnd = None
    for _ in range(80):
        hwnd = OPS["find_window"](proc.pid)
        if hwnd or proc.poll() is not None:
            break
        time.sleep(0.25)
    if not hwnd:
        raise RuntimeError("TestApp failed to create a visible window")
    time.sleep(1)
    OPS["screenshot"](hwnd, dest / "menu.png")
    OPS["tap"](hwnd, 0.5, 0.615)
    time.sleep(0.3)
    for _ in range(14):
        OPS["tap"](hwnd, 0.94, 0.955)
    _, _, width, height = OPS["client_rect"](hwnd)
    call("xdotool", "mousemove", "--window", str(hwnd),
         str(int(width * 0.94)), str(int(height * 0.77)))
    return hwnd


def wait_to(t):
    time.sleep(max(0.0, t - time.monotonic()))


def stop(proc, sig=signal.SIGTERM):
    if proc and proc.poll() is None:
        proc.send_signal(sig)
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def capture_trial(label, mode, recording):
    dest = OUT / label
    dest.mkdir(exist_ok=False)
    with (dest / "emulator.log").open("w", encoding="utf-8") as log:
        args = [str(EXE), str(APP), "--no-error-popup", "--overlay=off",
                "--no-fullscreen", "--scale-hack=1", "--print-fps"]
        proc = subprocess.Popen(args, stdout=log, stderr=subprocess.STDOUT)
        recorder = None
        held = False
        try:
            hwnd = navigate(proc, dest)
            OPS["screenshot"](hwnd, dest / "start.png")
            capture = dest / "recorder.mkv"
            with (dest / "recorder.log").open("w", encoding="utf-8") as rlog:
                if recording:
                    recorder = subprocess.Popen(
                        ["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "warning",
                         "-f", "x11grab", "-framerate", "60", "-draw_mouse", "0",
                         "-window_id", str(hwnd), "-i", os.environ["DISPLAY"],
                         "-an", "-pix_fmt", "yuv420p", "-c:v", "libx264",
                         "-preset", "ultrafast", "-threads", "1", str(capture)],
                        stdout=rlog, stderr=subprocess.STDOUT,
                    )
                time.sleep(0.9)
                if recorder and recorder.poll() is not None:
                    raise RuntimeError(f"screen capture exited early: {label}")
                t0 = time.monotonic()
                if mode == "hold":
                    call("xdotool", "mousedown", "1")
                    held = True
                elif mode == "tap":
                    for offset in (0.25, 1.25, 2.25, 3.25, 4.25, 5.25):
                        wait_to(t0 + offset)
                        call("xdotool", "click", "1")
                wait_to(t0 + WINDOW_SECONDS)
                t1 = time.monotonic()
                if proc.poll() is not None or (recorder and recorder.poll() is not None):
                    raise RuntimeError(f"emulator or recorder exited during measurement: {label}")
                if held:
                    call("xdotool", "mouseup", "1")
                    held = False
                stop(recorder, signal.SIGINT)
            OPS["screenshot"](hwnd, dest / "end.png")
            video_frames = None
            if recording:
                frames = output("ffprobe", "-v", "error", "-count_frames",
                                "-select_streams", "v:0", "-show_entries",
                                "stream=nb_read_frames", "-of",
                                "default=noprint_wrappers=1:nokey=1", str(capture))
                video_frames = int(frames.strip())
                if video_frames < 0.75 * WINDOW_SECONDS * 60:
                    raise RuntimeError(f"recording condition was ineffective: {label}")
            return dict(label=label, mode=mode, recording=recording, pid=proc.pid,
                        start=t0 + 0.15, end=t1 - 0.15, recorder_frames=video_frames)
        finally:
            if held:
                subprocess.run(["xdotool", "mouseup", "1"], check=False, timeout=4)
            stop(recorder, signal.SIGINT)
            stop(proc)


def capture():
    # The order reverses on the second pass to counter runner warmup/drift.
    order = [("idle", False), ("hold", True), ("tap", False),
             ("idle", True), ("hold", False), ("tap", True)]
    entries = []
    for idx, (mode, recording) in enumerate(order + list(reversed(order)), 1):
        label = f"{idx:02}-{mode}-{'rec' if recording else 'off'}"
        print(f"Capturing {label}", flush=True)
        entries.append(capture_trial(label, mode, recording))
        (OUT / "windows.json").write_text(json.dumps(entries, indent=2) + "\n")
    identity = dict(emulator_sha256=hashlib.sha256(EXE.read_bytes()).hexdigest(),
                    fixture_sha256=hashlib.sha256((APP / "TestApp").read_bytes()).hexdigest(),
                    base=output("git", "rev-parse", "HEAD^").strip(),
                    run_commit=output("git", "rev-parse", "HEAD").strip())
    (OUT / "identity.json").write_text(json.dumps(identity, indent=2) + "\n")


def summarize():
    trials = json.loads((OUT / "windows.json").read_text())
    if len(trials) != 12:
        raise RuntimeError("incomplete matched runs")
    by_pid = {trial["pid"]: [] for trial in trials}
    for line in (OUT / "swaps.txt").read_text().splitlines():
        match = EVENT.match(line)
        if match and int(match[1]) in by_pid:
            by_pid[int(match[1])].append((float(match[2]), match[4]))
    rows = []
    with (OUT / "sample-times.csv").open("w", newline="") as handle:
        writer = csv.writer(handle)
        writer.writerow(("trial", "monotonic_s", "swap_interval_ms", "swap_call_ms"))
        for trial in trials:
            begin = None
            swaps = []
            previous = None
            intervals = []
            calls = []
            for stamp, phase in by_pid[trial["pid"]]:
                if phase == "swap":
                    begin = stamp
                elif begin is not None:
                    if trial["start"] <= begin <= stamp <= trial["end"]:
                        duration = (stamp - begin) * 1000
                        calls.append(duration)
                        if previous is not None:
                            interval = (stamp - previous) * 1000
                            intervals.append(interval)
                            writer.writerow((trial["label"], f"{stamp:.9f}", interval, duration))
                        previous = stamp
                        swaps.append(stamp)
                    begin = None
            if len(intervals) < 30 or swaps[-1] - swaps[0] < 5:
                raise RuntimeError(f"missing swap samples or active animation: {trial['label']}")
            # A constant 60 Hz target gives a 25-ms tick threshold; not a display-jank measure.
            q = statistics.quantiles(intervals, n=100, method="inclusive")
            rows.append(dict(**trial, sample_count=len(intervals),
                             p50_ms=round(q[49], 3), p95_ms=round(q[94], 3),
                             p99_ms=round(q[98], 3),
                             swap_call_p95_ms=round(statistics.quantiles(
                                 calls, n=100, method="inclusive")[94], 3),
                             above_25_ms=sum(ms > 25.0 for ms in intervals)))
    print(json.dumps(rows, indent=2))


{"capture": capture, "summarize": summarize}[sys.argv[1]]()
