"""Exercise ai-tap's Windows HWND discovery against real, disposable child windows."""
import importlib.util
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid

import win32api
import win32con
import win32gui
import win32process


def child(title, ready):
    def proc(hwnd, msg, wparam, lparam):
        if msg == win32con.WM_DESTROY:
            win32gui.PostQuitMessage(0)
            return 0
        return win32gui.DefWindowProc(hwnd, msg, wparam, lparam)

    cls = win32gui.WNDCLASS()
    cls.hInstance = win32api.GetModuleHandle(None)
    cls.lpszClassName = "HyperHLEFixture" + str(os.getpid())
    cls.lpfnWndProc = proc
    atom = win32gui.RegisterClass(cls)
    hwnd = win32gui.CreateWindow(
        atom, title, win32con.WS_OVERLAPPEDWINDOW | win32con.WS_VISIBLE,
        0, 0, 180, 120, 0, 0, cls.hInstance, None,
    )
    # Publish atomically, so an empty/partial file never means "ready".
    tmp = ready.with_suffix(".tmp")
    tmp.write_text(str(hwnd), encoding="ascii")
    tmp.replace(ready)
    win32gui.PumpMessages()


def run():
    script = Path(__file__).resolve().with_name("ai-tap-sequence.py")
    spec = importlib.util.spec_from_file_location("tap_sequence", script)
    helper = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(helper)
    title = "HyperHLE fixture " + uuid.uuid4().hex
    children = []
    windows = []
    with tempfile.TemporaryDirectory() as directory:
        try:
            for index in range(2):
                ready = Path(directory) / str(index)
                p = subprocess.Popen([sys.executable, __file__, title, str(ready)],
                                     creationflags=subprocess.CREATE_NO_WINDOW)
                children.append(p)
                deadline = time.monotonic() + 20
                while not ready.exists():
                    if p.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError("Native test window did not become ready")
                    time.sleep(0.05)
                hwnd = int(ready.read_text(encoding="ascii"))
                assert win32gui.IsWindowVisible(hwnd)
                assert win32process.GetWindowThreadProcessId(hwnd)[1] == p.pid
                windows.append(hwnd)
            for p, hwnd in zip(children, windows):
                assert helper.find_window(p.pid, title) == hwnd
                assert helper.find_window(p.pid, None) == hwnd
            assert helper.find_window(-1, None) is None
            assert helper.find_window(-1, title) in windows
            assert helper.find_window(None, title) in windows
            # Only address our child's known HWND, never a title-only match.
            hwnd = helper.find_window(children[0].pid, None)
            assert hwnd == windows[0]
            win32gui.PostMessage(hwnd, win32con.WM_SYSCOMMAND, win32con.SC_CLOSE, 0)
            assert children[0].wait(timeout=10) == 0
            assert children[1].poll() is None
            assert helper.find_window(children[1].pid, None) == windows[1]
            win32gui.PostMessage(windows[1], win32con.WM_CLOSE, 0, 0)
            assert children[1].wait(timeout=10) == 0
            print("PASS: selected both same-title HWNDs by PID; closed only the intended child")
        finally:
            for p in children:
                if p.poll() is None:
                    p.kill()
                    p.wait(timeout=10)


if __name__ == "__main__":
    if len(sys.argv) == 3:
        child(sys.argv[1], Path(sys.argv[2]))
    else:
        run()
