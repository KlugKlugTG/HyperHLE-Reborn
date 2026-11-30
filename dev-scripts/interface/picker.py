#!/usr/bin/env python3
"""Exercise the shipped picker in an SDL window and capture its client area."""

import csv
import io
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


def click(x, y):
    move(x, y)
    command("xdotool", "click", "1")


def drag(x1, x2, y):
    move(x1, y)
    command("xdotool", "mousedown", "1")
    try:
        for x in range(x1, x2, 5 if x2 > x1 else -5):
            move(x, y)
            time.sleep(0.014)
        move(x2, y)
    finally:
        command("xdotool", "mouseup", "1")


def label_center(path, keyword):
    data = command("tesseract", path, "stdout", "--psm", "11", "tsv")
    for row in csv.DictReader(io.StringIO(data), delimiter="\t"):
        if row["text"].lower() == keyword.lower():
            return ((int(row["left"]) + int(row["width"]) / 2) * 320 / width,
                    (int(row["top"]) + int(row["height"]) / 2) * 480 / height)
    raise RuntimeError(f"{keyword} missing from {path}: {words(path)}")


def find_badge():
    # The original edit button centers a white cross and a 2pt white rim on
    # black. Inspect just the fixture icon's upper-left corner in point space.
    with Image.open(capture("edit-mode")) as source:
        im = source.convert("L").resize((320, 480), Image.Resampling.BILINEAR)
    for y in range(round(label_y - 76), round(label_y - 48)):
        for x in range(max(11, round(label_x - 42)), round(label_x - 13)):
            if (min(im.getpixel((x+dx, y+dy)) for dx, dy in [(0, 0), (3, 3), (-3, 3)]) > 180
                and max(im.getpixel((x+dx, y+dy)) for dx, dy in [(5, 0), (-5, 0), (0, 5)]) < 105):
                return x, y
    return None


fixture = Path("HyperHLE_apps/TestApp.app")
settings_file = Path("HyperHLE_picker_settings.txt")
shutil.copytree("tests/TestApp.app", fixture, dirs_exist_ok=True)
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
        click(275, 430)
        drag(40, 115, 430)
        time.sleep(0.6)
        screen("lock-short-swipe", "unlock")
        drag(40, 303, 430)
        screen("home", "Browse")
        time.sleep(0.8)
        label_x, label_y = label_center(capture("home"), "TestApp")
        click(120, 428)
        screen("settings", "Orientation")
        time.sleep(0.4)
        _, row_y = label_center(capture("settings"), "Rotation")
        click(260, row_y)
        wait_for(lambda: settings_file.exists() and "rotation_fix=true" in settings_file.read_text(),
                 "rotation switch to persist")
        time.sleep(0.35)
        capture("settings-toggled")
        drag(284, 229, row_y)
        wait_for(lambda: "rotation_fix=false" in settings_file.read_text(), "drag switch off")
        move(170, 340)
        command("xdotool", "click", "--repeat", "5", "--delay", "100", "5")
        screen("settings-scrolled", "Graphics")
        click(288, 43)
        screen("home", "Browse")
        time.sleep(0.5)
        move(label_x, label_y - 36)
        command("xdotool", "mousedown", "1")
        try:
            badge = wait_for(find_badge, "corner delete badge")
        finally:
            command("xdotool", "mouseup", "1")
        click(*badge)
        screen("delete-alert", "saved")
        time.sleep(0.35)
        capture("delete-alert")
        click(91, 303)
        wait_for(find_badge, "edit mode after Cancel")
        assert fixture.exists(), "Cancel removed the fixture"
        click(*badge)
        screen("delete-confirm", "saved")
        time.sleep(0.3)
        click(227, 303)
        wait_for(lambda: not fixture.exists(), "confirmed fixture removal")
        print("Partial and full unlock, saved switch, edit mode, Cancel, and Delete passed.")
    finally:
        process.terminate()
        process.wait(timeout=10)
