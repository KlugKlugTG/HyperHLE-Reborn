#!/usr/bin/env python3
"""Download and observe one compatibility fixture on the Actions runner."""

from array import array
from hashlib import file_digest
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_STEPS = ["5:-", "15:-", "20:-"]


def archive_files(identifier):
    with urllib.request.urlopen("https://archive.org/metadata/" + identifier, timeout=30) as response:
        return [entry["name"] for entry in json.load(response).get("files", [])
                if entry["name"].lower().endswith(".ipa")]


def archive_url(identifier, name):
    return "https://archive.org/download/" + identifier + "/" + urllib.parse.quote(name)


def truckers_url():
    query = urllib.parse.urlencode({
        "q": '"Truckers Delight"', "fl[]": "identifier", "rows": 50, "output": "json",
    })
    with urllib.request.urlopen("https://archive.org/advancedsearch.php?" + query, timeout=30) as response:
        for doc in json.load(response)["response"]["docs"]:
            identifier = urllib.parse.quote(doc["identifier"])
            for name in archive_files(identifier):
                if "truckers" in name.lower() and "1.0.3" in name and ".rar/" not in name.lower():
                    return archive_url(identifier, name)
    raise ValueError("Exact Truckers 1.0.3 IPA not found in archive.org search")


def download(game, temp, log):
    if "release" in game:
        repo = os.environ["GITHUB_REPOSITORY"]
        tag = game["release"]
        sources = temp / "release"
        cmd = ["gh", "release", "download", tag, "--repo", repo,
               "--pattern", game["asset"], "--dir", str(sources)]
        if subprocess.run(cmd, stdout=log, stderr=log).returncode:
            raise ValueError(f"Release fixture unavailable ({tag}/{game['asset']})")
        paths = list(sources.glob("*.ipa"))
        if len(paths) != 1:
            raise ValueError(f"Expected one matching IPA in {tag}, found {len(paths)}")
        ipa = paths[0]
        source = f"https://github.com/{repo}/releases/tag/{tag}"
    else:
        source = game.get("url")
        if "archive" in game:
            names = archive_files(game["archive"])
            if len(names) != 1:
                raise ValueError(f"Expected one IPA in archive item {game['archive']}, found {len(names)}")
            source = archive_url(game["archive"], names[0])
        if source is None:
            source = truckers_url()
        ipa = temp / "game.ipa"
        download_seconds = str(game.get("download_seconds", 360))
        if game.get("parallel_download") and shutil.which("aria2c"):
            cmd = ["timeout", download_seconds, "aria2c", "--dir", str(temp), "--out", ipa.name,
                   "--max-connection-per-server=6", "--split=6", "--min-split-size=16M",
                   "--timeout=30", "--max-tries=3", "--file-allocation=none", source]
        else:
            cmd = ["curl", "-fLsS", "--retry", "2", "--retry-max-time", download_seconds,
                   "--connect-timeout", "15", "--max-time", download_seconds, "--output", str(ipa),
                   "--write-out", "HTTP %{http_code}, %{size_download} bytes\n", source]
        result = subprocess.run(cmd, stdout=log, stderr=log)
        if result.returncode:
            log.flush()
            details = Path(log.name).read_text(errors="replace").strip().splitlines()[-2:]
            downloader = "aria2c" if cmd[0] == "timeout" else "curl"
            raise ValueError(f"Download failed ({downloader} {result.returncode}; {' '.join(details)})")
    if not zipfile.is_zipfile(ipa):
        raise ValueError("Download did not produce an IPA ZIP")
    with ipa.open("rb") as handle:
        return ipa, source, file_digest(handle, "sha256").hexdigest()


def run_logged(command, log, **kwargs):
    with log.open("w") as stream:
        return subprocess.run(command, stdout=stream, stderr=subprocess.STDOUT, **kwargs).returncode


def preserve_internal_log(runtime, out):
    for name in ("HyperHLE_log.txt", "touchHLE_log.txt"):
        path = runtime / name
        if path.exists():
            path.rename(out)
            break


def capture_audio(command, out, temp, env):
    audio_log = out / "audio.log"
    samples = temp / "monitor.pcm"
    with audio_log.open("w") as log:
        server = subprocess.run(["pulseaudio", "--start", "--exit-idle-time=-1"],
                                stdout=log, stderr=log, timeout=15)
        sink = None
        if server.returncode == 0:
            sink = subprocess.run(["pactl", "load-module", "module-null-sink",
                                   "sink_name=compatibility"], stdout=log, stderr=log, timeout=10)
        if sink is None or sink.returncode:
            return run_logged(command, out / "tap.log", env=env), {"status": "unavailable"}
        record = subprocess.Popen(["parecord", "--device=compatibility.monitor", "--raw",
                                   "--rate=22050", "--format=s16le", "--channels=2", str(samples)],
                                  stdout=log, stderr=log)
        try:
            exit_code = run_logged(command, out / "tap.log", env=dict(
                env, ALSOFT_DRIVERS="pulse", PULSE_SINK="compatibility",
            ))
        finally:
            if record.poll() is None:
                record.terminate()
            record.wait(timeout=5)

    if not samples.exists() or samples.stat().st_size < 4:
        return exit_code, {"status": "unavailable"}
    pcm = array("h")
    with samples.open("rb") as stream:
        pcm.frombytes(stream.read(samples.stat().st_size // 2 * 2))
    if sys.byteorder != "little":
        pcm.byteswap()
    peak = max(abs(min(pcm)), abs(max(pcm)))
    rms = math.sqrt(sum(sample * sample for sample in pcm) / len(pcm))
    return exit_code, {"status": "signal" if peak > 10 else "quiet",
                       "peak": peak, "rms": round(rms, 2),
                       "sample_seconds": round(len(pcm) / 44100, 1)}


def describe_frames(out):
    shot_dir = out / "shots"
    frames = []
    for path in sorted(shot_dir.glob("step*.png")) + sorted(shot_dir.glob("final.png")):
        convert = shutil.which("magick") or shutil.which("convert")
        img = subprocess.check_output([
            convert, str(path), "-resize", "120x120!", "-depth", "8", "rgb:-",
        ])
        pixels = len(img) // 3
        black = sum(max(img[i:i + 3]) < 12 for i in range(0, len(img), 3))
        white = sum(min(img[i:i + 3]) > 243 for i in range(0, len(img), 3))
        screen = "black" if black / pixels > 0.995 else "white" if white / pixels > 0.995 else "visible"
        frames.append({"name": path.name, "screen": screen})
    return frames


def observe(game, ipa, out, temp, result):
    emulator = ROOT / "emulator"
    exe = str(emulator / "HyperHLE")
    headless = temp / "headless"
    shutil.copytree(emulator, headless)
    env = dict(os.environ, ALSOFT_DRIVERS="null", LIBGL_ALWAYS_SOFTWARE="1",
               RUST_BACKTRACE="full", TOUCHHLE_FRAME_TIMES="1", TOUCHHLE_PROFILE_RUNTIME="1",
               TOUCHHLE_STALL_DIAG="1", TOUCHHLE_TRACE_TOUCHES="1",
               TOUCHHLE_TRACE_PRESENT_ROUTE="1")
    env.pop("GH_TOKEN", None)
    display = ["xvfb-run", "-a", "-s", "-screen 0 1280x960x24"]
    result["headless_exit"] = run_logged(
        [*display, "timeout", "--kill-after=5s", "30s", str(headless / "HyperHLE"),
         str(ipa), "--headless", "--no-error-popup", "--print-fps"],
        out / "headless.log", cwd=headless, env=env,
    )
    preserve_internal_log(headless, out / "headless-internal.log")
    if result["headless_exit"] in (125, 126, 127):
        raise RuntimeError(f"Cannot run strict headless probe (exit {result['headless_exit']})")

    steps = game.get("steps", DEFAULT_STEPS)
    result["steps"] = steps
    command = [*display, "timeout", "--kill-after=5s", "300s", sys.executable,
               str(ROOT / "dev-scripts/ai-tap-sequence.py"), str(ipa),
               "--exe", exe, "--cwd", str(emulator), "--out", str(out / "shots")]
    for step in steps:
        command.extend(["--step", step])
    command.extend(["--final-wait", "6", "--", "--no-error-popup", "--overlay=off"])
    result["tap_exit"], result["audio"] = capture_audio(command, out, temp, env)
    preserve_internal_log(emulator, out / "visual-internal.log")
    if result["tap_exit"] in (125, 126, 127):
        raise RuntimeError(f"Cannot run virtual display probe (exit {result['tap_exit']})")
    result["frames"] = describe_frames(out)

    metrics = out / "shots" / "metrics.json"
    if metrics.exists():
        result["metrics"] = json.loads(metrics.read_text())
    tap_log = (out / "tap.log").read_text(errors="replace")
    guest_exit = re.search(r"(?:emulator exited[^\n]*code |never appeared \(exit code )(-?\d+)", tap_log)
    if guest_exit:
        result["guest_exit"] = int(guest_exit[1])
    result["status"] = "observed"


def main():
    if not os.environ.get("GITHUB_ACTIONS") == "true":
        raise SystemExit("The compatibility game runner requires GitHub Actions.")
    games = json.loads((ROOT / "dev-scripts/compatibility/games.json").read_text())
    game = next(game for game in games if game["id"] == sys.argv[1])
    out = ROOT / "results" / game["id"]
    out.mkdir(parents=True, exist_ok=True)
    result = {"id": game["id"], "status": "infrastructure failure"}
    try:
        if "skip" in game:
            result.update(status="skipped", reason=game["skip"])
            return
        with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as path:
            temp = Path(path)
            with (out / "download.log").open("w") as log:
                try:
                    ipa, source, digest = download(game, temp, log)
                except (OSError, ValueError, KeyError) as error:
                    result.update(status="skipped", reason=str(error))
                    return
            result.update(source=source, sha256=digest)
            observe(game, ipa, out, temp, result)
    finally:
        print(json.dumps(result, indent=2))
        (out / "result.json").write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
