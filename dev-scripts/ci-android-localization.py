#!/usr/bin/env python3

import io
import os
from pathlib import Path
import re
import subprocess
import time

from PIL import Image, ImageChops


OUT = Path("localization-screens")
APK = "HyperHLE-Reborn.apk"


def adb(*args):
    return subprocess.check_output(["adb", *map(str, args)], timeout=60)


def shell(*args):
    return adb("shell", *args).decode(errors="replace").strip()


def wait_for(check, message, timeout=90):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            if check():
                return
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
            pass
        time.sleep(1)
    raise AssertionError(message)


def locale(tag):
    adb("root")
    adb("wait-for-device")
    old_pid = shell("pidof", "system_server")
    shell("setprop", "persist.sys.locale", tag)
    shell("stop")
    shell("start")

    def ready():
        pid = shell("pidof", "system_server")
        if not pid or pid == old_pid:
            return False
        language, region = tag.split("-")
        return re.search(rf"[-+]{language}[-+]r?{region}[-+]", shell("am", "get-config"))

    wait_for(ready, f"Android system language did not become {tag}")
    print(tag, shell("am", "get-config").splitlines()[0], flush=True)
    shell("wm", "size", "640x960")
    shell("wm", "density", 160)
    shell("input", "keyevent", 82)


def snapshot(name):
    raw = adb("exec-out", "screencap", "-p")
    (OUT / f"{name}.png").write_bytes(raw)
    return Image.open(io.BytesIO(raw)).convert("RGB")


def app_start(package):
    shell("am", "force-stop", package)
    print(shell("am", "start", "-W", "-n", f"{package}/org.touchhle.android.MainActivity"), flush=True)
    time.sleep(6)


def tap(x, y):
    shell("input", "tap", x * 2, y * 2)
    time.sleep(1)


def settings(name):
    snapshot(f"{name}-home")
    tap(122, 430)
    return snapshot(f"{name}-settings")


def title(image):
    # SDL uses the unchanged 320 x 480 viewport, at 2x in this AVD.
    return image.crop((190, 48, 450, 117))


def same_title(a, b):
    return ImageChops.difference(title(a), title(b)).getbbox() is None


def choose_language(name, row, data_dir, value):
    for _ in range(7):
        shell("input", "swipe", 448, 820, 448, 163, 300)
        time.sleep(0.4)
    snapshot(f"{name}-language-row")
    tap(223, 386)
    snapshot(f"{name}-language-choices")
    tap(160, 91 + 30 * row)
    snapshot(f"{name}-language-selected")

    def saved():
        content = shell("cat", f"{data_dir}/HyperHLE_picker_settings.txt").splitlines()
        assert "language_tag=5" in content, content
        return f"ui_language={value}" in content

    wait_for(saved, f"The UI language choice {value} was not saved", timeout=5)


def main():
    tools = Path(os.environ["ANDROID_SDK_ROOT"]) / "build-tools"
    aapt = sorted(tools.glob("*/aapt"))[-1]
    badging = subprocess.check_output([aapt, "dump", "badging", APK], text=True)
    package = re.search(r"package: name='([^']+)'", badging)[1]
    data_dir = f"/sdcard/Android/data/{package}/files"
    settings_file = OUT / "initial-settings.txt"
    settings_file.write_text("show_lock_screen=false\nlanguage_tag=5\n")

    print("Android ABI list:", shell("getprop", "ro.product.cpu.abilist"), flush=True)
    print(adb("install", "-r", APK).decode(), flush=True)
    locale("es-ES")
    shell("mkdir", "-p", f"{data_dir}/HyperHLE_apps")
    adb("push", settings_file, f"{data_dir}/HyperHLE_picker_settings.txt")
    app_start(package)
    spanish = settings("spanish-auto")

    choose_language("spanish-manual-arabic", 2, data_dir, "ar")
    arabic_manual = snapshot("spanish-manual-arabic-settings")
    assert not same_title(spanish, arabic_manual), "Arabic did not change the settings title"
    app_start(package)
    assert same_title(settings("spanish-manual-arabic-restart"), arabic_manual)

    choose_language("spanish-reset-auto", 0, data_dir, "auto")
    assert same_title(snapshot("spanish-reset-auto-settings"), spanish)

    locale("ar-SA")
    app_start(package)
    arabic = settings("saudi-auto")
    assert same_title(arabic, arabic_manual), "ar-SA did not select Arabic"

    locale("ar-EG")
    app_start(package)
    assert same_title(settings("egypt-auto"), arabic), "ar-EG did not select Arabic"

    choose_language("egypt-manual-english", 1, data_dir, "en")
    assert same_title(snapshot("egypt-manual-english-settings"), spanish)
    app_start(package)
    assert same_title(settings("egypt-manual-english-restart"), spanish)
    print("Android automatic language selection, manual overrides, and persistence passed.")


try:
    main()
finally:
    (OUT / "logcat.txt").write_bytes(adb("logcat", "-d", "-t", 750))
