#!/usr/bin/env python3
"""Aggregate the matrix evidence and retain per-game diagnostic counts."""

from collections import Counter, defaultdict
import csv
import json
import os
from pathlib import Path
import re
import sys

DIAGNOSTIC = re.compile(
    r"\b(?:error|warn(?:ing)?|unimplemented|unsupported|stub(?:bed)?|todo|panic(?:ked)?|"
    r"fatal signal|assertion|not implemented|not supported|unhandled|unrecognized|"
    r"failed|failure|exception raised|slow path|invalid memory|underrun|ignored|"
    r"missing (?:symbol|class|selector)|undefinedinstruction|cannot|could not|"
    r"not found|uninitialized|abort\(\)|app called exit)\b"
    r"|STALL-DIAG no frame|glGetError\(\)|^\s+0\. .*\(PC\)|^\s+1\. .*\(LR\)", re.I)
FATAL = re.compile(r"panicked at|PANIC in thread|Guest received fatal signal|"
                   r"FATAL SIGNAL|Guest application stopped|HyperHLE errored", re.I)
PROFILE = re.compile(r"RUNTIME-PROFILE category=(\S+) calls=(\d+) self_ms=([\d.]+)")
TIMESTAMP = re.compile(r"^\[\s*\d+\.\d+\] ")


def clean(line):
    return TIMESTAMP.sub("", line.rstrip())


def signature(line):
    # Preserve crash PCs, GL error values and symbols while grouping runtime pointers.
    line = re.sub(r"(unhandled external relocation \"[^\"]+\") in .+$", r"\1", line)
    line = re.sub(r"^(thread '[^']+') \(\d+\) (panicked at)", r"\1 \2", line)
    line = re.sub(r'\b(receiver|object|key|view|layer|at|drawable=)\s+(0x[\da-f]+)',
                  r'\1 <address>', line, flags=re.I)
    line = re.sub(r'\[(\d+)/\d+\]', '[rate limited]', line)
    line = re.sub(r'no frame presented for \d+ ms', 'no frame presented', line)
    line = re.sub(r'\b(FP|SP)=0x[\da-f]+\b', r'\1=<address>', line)
    return line


def inspect_logs(paths):
    counts = Counter()
    evidence = {}
    flags = set()
    for path in paths:
        if not path.exists():
            continue
        current = Counter()
        panic_location = False
        with path.open(errors="replace") as stream:
            for number, raw in enumerate(stream, 1):
                line = clean(raw)
                if "CPU emulation begins now." in line:
                    flags.add("launched")
                if FATAL.search(line):
                    flags.add("fatal")
                if "STALL-DIAG no frame" in line:
                    flags.add("stall")
                if "App called exit(" in line:
                    flags.add("exit")
                if DIAGNOSTIC.search(line) or (panic_location and line.strip()):
                    key = signature(line)
                    if key not in evidence:
                        evidence[key] = {"file": path.name, "line": number, "text": line}
                    current[key] += 1
                panic_location = "panicked at" in line
        # The emulator writes many of the same events to both console and its log.
        counts |= current
    return counts, evidence, flags


def append_diagnostics(index, paths, game, mode):
    counts, evidence, flags = inspect_logs(paths)
    for key, count in counts.items():
        index[key][mode][game] = {"count": count, **evidence[key]}
    return flags


def read_profiles(path, game):
    totals = defaultdict(lambda: [0, 0.0, 0.0, 0])
    if path.exists():
        with path.open(errors="replace") as stream:
            for line in stream:
                match = PROFILE.search(line)
                if match:
                    name, calls, ms = match.groups()
                    calls, ms = int(calls), float(ms)
                    total = totals[name]
                    total[0] += calls
                    total[1] += ms
                    total[2] = max(total[2], ms)
                    total[3] += 1
    return [
        (game, name, calls, round(ms, 3), round(peak, 3), windows)
        for name, (calls, ms, peak, windows) in totals.items()
    ]


def cell(text):
    return str(text).replace("|", "\\|").replace("\n", " ")


def visual_outcome(result, flags):
    metrics = result.get("metrics", {})
    if "fatal" in flags:
        return "Fatal logged"
    if "exit" in flags:
        return "Guest exit call logged"
    exit_code = metrics.get("emulator_exit_before_cleanup")
    if exit_code is not None:
        return f"Emulator exited ({exit_code})"
    if metrics.get("window_found") is False:
        return "No window; probe stopped emulator"
    if result["tap_exit"] == 124:
        return "Probe time limit"
    if "guest_exit" in result:
        # Legacy artifacts used the post-cleanup process return code.
        return f"Legacy exit code {result['guest_exit']} (origin unknown)"
    if result["tap_exit"] != 0:
        return f"Probe failed ({result['tap_exit']})"
    return "Probe completed"


def write_contact_sheets(captures, output):
    if not captures:
        return
    from PIL import Image, ImageDraw

    # Keep the overview small. The individual game artifacts have every capture.
    width, height = 220, 172
    games_per_page = 8
    for offset in range(0, len(captures), games_per_page):
        page = captures[offset:offset + games_per_page]
        sheet = Image.new("RGB", (width * 4, height * len(page)), "#e7e7e7")
        draw = ImageDraw.Draw(sheet)
        for row, (name, frames) in enumerate(page):
            y = row * height
            draw.text((7, y + 5), name, fill="black")
            for column, (folder, frame) in enumerate(frames):
                x = column * width
                with Image.open(folder / frame["name"]) as image:
                    image.thumbnail((width - 12, height - 38))
                    sheet.paste(image.convert("RGB"), (x + (width - image.width) // 2, y + 21))
                draw.text((x + 7, y + height - 15), frame["name"], fill="black")
        sheet.save(output / f"screens-{offset // games_per_page + 1:02d}.jpg", quality=77)


def summarize(root, out, selection_json=None):
    games = json.loads(Path("dev-scripts/compatibility/games.json").read_text())
    if selection_json is not None:
        selected_ids = json.loads(selection_json)
        by_id = {game["id"]: game for game in games}
        if (
            not isinstance(selected_ids, list)
            or not selected_ids
            or any(not isinstance(key, str) or key not in by_id for key in selected_ids)
            or len(set(selected_ids)) != len(selected_ids)
        ):
            raise ValueError("expected a nonempty JSON array of unique known fixture IDs")
        games = [by_id[key] for key in selected_ids]
    paths = {path.parent.name.removeprefix("compatibility-game-"): path
             for path in root.rglob("result.json")}
    diagnostics = defaultdict(lambda: {"visual": {}, "headless": {}})
    profiles = []
    rows = [
        "| Game | Startup | Menu | Gameplay | Visual probe | Frame stall | Final screen | Sound | Frame p95 |",
        "|---|---|---|---|---|---|---|---|---:|",
    ]
    complete = True
    reviewed = {}
    captures = []
    for game in games:
        name = game["name"]
        path = paths.get(game["id"])
        if path is None:
            rows.append(f"| {cell(name)} | No matrix result | — | — | — | — | — | — | — |")
            complete = False
            continue
        result = json.loads(path.read_text())
        reviewed[game["id"]] = result
        if result["status"] != "observed":
            reason = cell(result.get("reason", result["status"]))
            rows.append(f"| {cell(name)} | {cell(result['status'])} | — | — | — | — | {reason} | — | — |")
            complete &= result["status"] == "skipped"
            continue

        folder = path.parent
        append_diagnostics(diagnostics, [folder / "headless.log", folder / "headless-internal.log"],
                           game["id"], "headless")
        flags = append_diagnostics(diagnostics,
                                   [folder / "shots/emulator.log", folder / "visual-internal.log"],
                                   game["id"], "visual")
        profiles.extend(read_profiles(folder / "shots/emulator.log", game["id"]))
        profiles_for_game = result.get("metrics", {})
        p95 = profiles_for_game.get("p95_ms")
        final = next((frame["screen"] for frame in result["frames"] if frame["name"] == "final.png"), "—")
        frames = result["frames"]
        if frames:
            indices = sorted({0, len(frames) // 3, 2 * len(frames) // 3, len(frames) - 1})
            captures.append((name, [(folder / "shots", frames[i]) for i in indices]))
        exit_reason = visual_outcome(result, flags)
        reviewed[game["id"]]["visual_outcome"] = exit_reason
        reviewed[game["id"]]["visual_signals"] = sorted(flags)
        rows.append("| " + " | ".join(map(cell, (
            name, "Guest CPU" if "launched" in flags else "No CPU launch marker",
            "Review", "Review", exit_reason, "Logged" if "stall" in flags else "—",
            final, result["audio"]["status"], f"{p95:.1f} ms" if p95 is not None else "—",
        ))) + " |")
    rows += [
        "",
        "Menu, gameplay, graphical defects and actual freezes require screenshot or input review.",
        "A quiet sample means the virtual audio sink received no observed signal during this run.",
        "Frame timings are from software rendering with diagnostics enabled.",
        "",
        "| Distinct diagnostic | Games (Xvfb) | Games (strict headless) |",
        "|---|---:|---:|",
    ]
    ranked = sorted(diagnostics.items(), key=lambda item: (
        -len(item[1]["visual"]), -len(item[1]["headless"]), item[0],
    ))
    for message, counts in ranked[:25]:
        rows.append(f"| {cell(message[:260])} | {len(counts['visual'])} | {len(counts['headless'])} |")

    out.mkdir(parents=True, exist_ok=True)
    write_contact_sheets(captures, out)
    (out / "results.md").write_text("\n".join(rows) + "\n")
    (out / "results.json").write_text(json.dumps(reviewed, indent=2) + "\n")
    (out / "diagnostics.json").write_text(json.dumps(dict(ranked), indent=2) + "\n")
    with (out / "profile.csv").open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(("game", "category", "calls", "self_ms", "peak_window_ms", "windows"))
        writer.writerows(sorted(profiles))
    print("\n".join(rows))
    return 0 if complete else 1


if __name__ == "__main__":
    try:
        status = summarize(
            Path(sys.argv[1]), Path(sys.argv[2]), os.environ.get("SELECTED_FIXTURE_IDS")
        )
    except ValueError as exc:
        print(f"Could not summarize compatibility fixtures: {exc}", file=sys.stderr)
        status = 1
    raise SystemExit(status)
