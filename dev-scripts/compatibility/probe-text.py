"""Inspect the guest's text stream and capture the Retina device profile."""

from collections import deque
import importlib
import json
import os
from pathlib import Path
import re
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time
import zipfile

compatibility = importlib.import_module("run-game")
display = importlib.import_module("run-display-geometry")
ROOT = compatibility.ROOT


def inspect(ipa, temp, out):
    with zipfile.ZipFile(ipa) as archive, (out / "fixture-text.log").open("w") as report:
        exe = temp / "Thor"
        exe.write_bytes(archive.read("Payload/Thor.app/Thor"))
        for name in sorted(archive.namelist()):
            if re.search(r"/text__[^/]+\.bin$", name, re.I):
                data = archive.read(name)
                print(name, len(data), data[:16].hex(), file=report)
    with (out / "entry-points.log").open("w") as report:
        symbols = subprocess.run(["llvm-nm", "-n", "--demangle", str(exe)],
                                 text=True, capture_output=True, check=False)
        for line in symbols.stdout.splitlines():
            if re.search(
                r"EndOfStream|[lL]ocali[sz]|Stream.*[rR]ead|_f(read|seek|get|open|close)"
                r"|_ungetc|_read|_lseek|_stat|_iconv|_mmap", line
            ):
                print(line, file=report)
        print(symbols.stderr, file=report)
        result = subprocess.run(["llvm-objdump", "--macho", "--indirect-symbols", str(exe)],
                                text=True, capture_output=True, check=False)
        for line in result.stdout.splitlines():
            if re.search(r"_f(read|seek|get|open|close)|_ungetc|_read|_lseek|_stat|_iconv|_mmap", line):
                print(line, file=report)
    with (out / "read-stack.log").open("w") as report:
        for address in (0x10B128, 0x10D4FC, 0x10D64C, 0x111390, 0x229ED0, 0x22A000, 0x22A6A8):
            command = ["llvm-objdump", "--disassemble", "--symbolize-operands",
                       f"--start-address={address - 192:#x}",
                       f"--stop-address={address + 64:#x}", str(exe)]
            result = subprocess.run(command, text=True, capture_output=True, check=False)
            print(f"Frame {address:#x}", file=report)
            for line in result.stdout.splitlines():
                match = re.match(r"\s*([0-9a-f]+):", line)
                if match and address - 192 <= int(match[1], 16) <= address + 64:
                    print(line, file=report)
            print(result.stderr[:512], file=report)


class Debugger:
    def __init__(self, sock):
        self.sock = sock
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        sock.sendall(b"+")
        self.stream = sock.makefile("rb")
        self.breakpoints = {}

    def command(self, body):
        body = body.encode()
        self.sock.sendall(b"$" + body + f"#{sum(body) & 255:02x}".encode())
        while (byte := self.stream.read(1)) != b"$":
            if not byte:
                raise EOFError("Debugger disconnected")
        packet = bytearray()
        while (byte := self.stream.read(1)) != b"#":
            if not byte:
                raise EOFError("Incomplete debugger packet")
            packet.extend(byte)
        checksum = int(self.stream.read(2), 16)
        assert sum(packet) & 255 == checksum
        self.sock.sendall(b"+")
        return packet.decode()

    def get_memory(self, address, size):
        return bytes.fromhex(self.command(f"m{address:x},{size:x}"))

    def put_memory(self, address, data):
        assert self.command(f"M{address:x},{len(data):x}:{data.hex()}") == "OK"

    def add_break(self, target):
        address = target & ~1
        trap = bytes.fromhex("00be" if target & 1 else "fedeffe7")
        self.breakpoints[address] = self.get_memory(address, len(trap))
        self.put_memory(address, trap)

    def remove_break(self, address):
        self.put_memory(address, self.breakpoints.pop(address))

    def resume(self):
        signal = self.command("c")
        if signal != "S05":
            raise RuntimeError(f"Unexpected debugger stop {signal}")
        regs = struct.unpack("<16I", bytes.fromhex(self.command("g")))
        if regs[15] not in self.breakpoints:
            raise RuntimeError(f"Unexpected breakpoint at {regs[15]:#x}")
        return regs

    def skip_break(self, target, keep=True):
        self.remove_break(target & ~1)
        assert self.command(f"s{target:x}") == "S05"
        if keep:
            self.add_break(target)


def trace_stream(ipa, out):
    reader, seek, ungetc, throw = 0x10B118, 0x2B5D24, 0x2B5FF4, 0x10D648
    text_entry = 0x229E5C
    command = [*display.DISPLAY, str(ROOT / "emulator" / "HyperHLE"), str(ipa),
               "--no-error-popup", "--overlay=off", "--gdb=127.0.0.1:9342"]
    env = dict(os.environ, ALSOFT_DRIVERS="null", LIBGL_ALWAYS_SOFTWARE="1",
               TOUCHHLE_TRACE_OPEN="1")
    with (out / "emulator.log").open("w") as log, (out / "reads.log").open("w") as report:
        proc = subprocess.Popen(command, env=env, cwd=ROOT / "emulator",
                                stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        try:
            for _ in range(80):
                try:
                    sock = socket.create_connection(("127.0.0.1", 9342), timeout=0.5)
                    break
                except OSError:
                    if proc.poll() is not None:
                        raise RuntimeError(f"Emulator exited with code {proc.returncode}")
                    time.sleep(0.25)
            else:
                raise RuntimeError("The guest debugger did not start")
            with sock:
                sock.settimeout(45)
                debugger = Debugger(sock)
                assert debugger.command("?") == "S00"
                debugger.add_break(text_entry)
                assert debugger.resume()[15] == text_entry
                debugger.remove_break(text_entry)
                for point in (reader, seek, ungetc, throw):
                    debugger.add_break(point)
                print("Entered TextManager::loadBlockText", file=report, flush=True)
                calls = 0
                returned_bytes = 0
                recent = deque(maxlen=35)
                for _ in range(30000):
                    regs = debugger.resume()
                    address = regs[15]
                    if address == throw:
                        print(f"EndOfStream after {calls} reads, {returned_bytes} bytes returned",
                              file=report)
                        for line in recent:
                            print(line, file=report)
                        break
                    if address != reader:
                        print(f"stdio {address:#x} args={regs[:4]} caller={regs[14]:#x}",
                              file=report, flush=True)
                        debugger.skip_break(address)
                        continue
                    calls += 1
                    return_address = regs[14]
                    debugger.skip_break(address)
                    debugger.add_break(return_address)
                    result = debugger.resume()
                    assert result[15] == return_address & ~1, (result, regs)
                    debugger.remove_break(return_address & ~1)
                    returned_bytes += result[0]
                    prefix = debugger.get_memory(regs[1], min(result[0], 4)).hex() if result[0] else ""
                    line = (f"read #{calls} {regs[2:4]} -> {result[0]} "
                            f"total={returned_bytes} caller={return_address:#x} prefix={prefix}")
                    if calls <= 24:
                        print(line, file=report, flush=True)
                    recent.append(line)
                else:
                    raise RuntimeError("Text read limit reached before the exception")
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(timeout=10)


def main(mode):
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise SystemExit("Game probes require GitHub Actions.")
    temp = Path(os.environ["RUNNER_TEMP"]) / "thor-text"
    temp.mkdir(exist_ok=True)
    out = ROOT / "results" / mode
    out.mkdir(parents=True)
    ipa = temp / "game.ipa"
    if mode == "inspect":
        game = next(g for g in json.loads((ROOT / "dev-scripts/compatibility/games.json")
                                           .read_text()) if g["id"] == "thor")
        game["parallel_download"] = True
        with (out / "download.log").open("w") as log:
            ipa, url, sha = compatibility.download(game, temp, log)
        (out / "fixture.json").write_text(json.dumps({"url": url, "sha256": sha}) + "\n")
        inspect(ipa, temp, out)
    elif mode == "stream":
        trace_stream(ipa, out)
    else:
        with tempfile.TemporaryDirectory(dir=temp) as path:
            result = display.capture(
                out, Path(path), ipa, "iphone-4s",
                ["4:-", "8:-", "7:-", "13:0.041,0.055", "4:-"],
                ["--device-family=iphone-4s"], flags={"TOUCHHLE_TRACE_OPEN": "1"},
                checks=["--require-touch-delivery", "--require-frame-content"],
            )
        raise SystemExit(result)


if __name__ == "__main__":
    main(sys.argv[1])
