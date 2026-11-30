#!/usr/bin/env python3
"""Exercise the shipped picker in an SDL window and capture its client area."""

import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

from PIL import Image

out = Path(sys.argv[1]).resolve()
out.mkdir(parents=True, exist_ok=True)


def command(*args):
    return subprocess.check_output([str(arg) for arg in args], text=True).strip()


def wait_for(predicate, description, seconds=45):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"Picker exited with {process.returncode}")
        if result := predicate():
            return result
        time.sleep(0.3)
    raise RuntimeError(f"Timed out waiting for {description}")


def find_window():
    result = subprocess.run(
        ["xdotool", "search", "--onlyvisible", "--pid", str(process.pid)],
        text=True, capture_output=True,
    )
    return result.stdout.splitlines()[-1] if result.stdout.strip() else None


def capture(name):
    path = out / (name + ".png")
    command("import", "-window", window, path)
    return path


def words(path):
    return command("tesseract", path, "stdout", "--psm", "11").lower()


def screen(name, keyword):
    def visible():
        return keyword.lower() in words(capture(name))
    wait_for(visible, name)


def move(x, y):
    command("xdotool", "mousemove", "--window", window,
            round(width * x / 320), round(height * y / 480))


# Include a repository-owned bundle and exercise the usual on-disk scan.
shutil.copytree("tests/TestApp.app", "HyperHLE_apps/TestApp.app", dirs_exist_ok=True)
with (out / "picker.log").open("w") as log:
    process = subprocess.Popen(
        ["target/release/touchHLE", "--no-fullscreen", "--scale-hack=2", "--ui-scale=2"],
        stdout=log, stderr=subprocess.STDOUT,
        env=dict(os.environ, LIBGL_ALWAYS_SOFTWARE="1", SDL_AUDIODRIVER="dummy"),
    )
    try:
        window = wait_for(find_window, "SDL window")
        screen("lock", "unlock")
        with Image.open(out / "lock.png") as image:
            width, height = image.size
        move(40, 430)
        command("xdotool", "mousedown", "1")
        for x in range(42, 307, 6):
            move(x, 430)
            time.sleep(0.014)
        command("xdotool", "mouseup", "1")
        screen("home", "Settings")
        move(120, 428)
        command("xdotool", "click", "1")
        screen("settings", "Orientation")
        move(170, 340)
        command("xdotool", "click", "--repeat", "5", "--delay", "100", "5")
        screen("settings-scrolled", "Settings")
        move(288, 43)
        command("xdotool", "click", "1")
        screen("home", "Settings")
        move(40, 54)
        command("xdotool", "mousedown", "1")
        try:
            screen("delete-alert", "Cancel")
        finally:
            command("xdotool", "mouseup", "1")
        move(95, 300)
        command("xdotool", "click", "1")
        screen("home", "Settings")
    finally:
        process.terminate()
        process.wait(timeout=10)
