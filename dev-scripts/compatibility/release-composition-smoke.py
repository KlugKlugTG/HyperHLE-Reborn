#!/usr/bin/env python3
"""Branch-only smoke check, with no downloads of test assets and no emulator."""

from hashlib import sha256
import json
import os
from pathlib import Path
import plistlib
import subprocess
import sys
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from PIL import Image


BASE = "84da01af3a5948e8ce63b450673ff7f83c8474d9"
PINS = (
    "7781f2de50ef2fd52311a9c9fe21b727b3b0331d",  # selector
    "de6576bb9d849ae1b6a1cdcaaca012beb8fa30cd",  # visual evidence
    "55825929f8db2fd9fadc732b7a1d8f5b1d3b4f58",  # identity
    "fb1949d573825889d9f6df2ef04968407eb38717",  # strict gate
)
C = Path("dev-scripts/compatibility")
SUMMARY = (C / "summarize.py").as_posix()


def git(*command, cwd=None):
    return subprocess.check_output(["git", *command], cwd=cwd, text=True)


def span(text, start, stop):
    start = text.index(start)
    return text[start:text.index(stop, start)]


def combined_summary(cwd):
    base, ours, theirs = [git("show", f"{ref}:{SUMMARY}", cwd=cwd)
                          for ref in (BASE, *PINS[:2])]
    start = "def write_contact_sheets("
    addition = span(theirs, "def visual_outcome(", start)
    assert ours.count(start) == 1
    merged = ours.replace(start, addition + start)
    for start, stop in (
        ("    rows = [", "    complete = True"),
        ('        if "fatal" in flags:', "    rows += ["),
    ):
        old = span(base, start, stop)
        new_start = (
            "        exit_reason = visual_outcome(" if "fatal" in start else start
        )
        new = span(theirs, new_start, stop)
        assert merged.count(old) == 1
        merged = merged.replace(old, new)
    return merged


def compose(cwd):
    git("worktree", "add", "--detach", str(cwd), BASE)
    git("config", "user.name", "Synthetic composition CI", cwd=cwd)
    git("config", "user.email", "synthetic-ci@example.invalid", cwd=cwd)
    expected_summary = combined_summary(cwd)
    for idx, ref in enumerate(PINS):
        assert git("rev-parse", ref, cwd=cwd).strip() == ref
        subprocess.run(["git", "merge-base", "--is-ancestor", BASE, ref], cwd=cwd, check=True)
        merge = subprocess.run(["git", "merge", "--no-edit", "--no-ff", ref], cwd=cwd)
        if merge.returncode != 0:
            unmerged = git("diff", "--name-only", "--diff-filter=U", cwd=cwd).splitlines()
            if idx != 1 or unmerged != [SUMMARY]:
                raise RuntimeError(f"unexpected conflict {ref[:8]}: {unmerged}")
            print("Transient summarize.py overlap: replayed the pinned visual hunks "
                  "on the subset summary", flush=True)
            (cwd / SUMMARY).write_text(expected_summary, encoding="utf-8")
            git("add", "--", SUMMARY, cwd=cwd)
            git("commit", "--no-edit", cwd=cwd)
        else:
            print(f"Clean transient merge {ref}", flush=True)
        subprocess.run(["git", "merge-base", "--is-ancestor", ref, "HEAD"], cwd=cwd,
                       check=True)
        for path in git("diff", "--name-only", BASE, ref, cwd=cwd).splitlines():
            if idx == 1 and path == SUMMARY:
                continue
            selected_blob = git("rev-parse", f"{ref}:{path}", cwd=cwd)
            composed_blob = git("rev-parse", f"HEAD:{path}", cwd=cwd)
            assert composed_blob == selected_blob, path
    assert (cwd / SUMMARY).read_text(encoding="utf-8") == expected_summary


def dump(file, value):
    file.write_text(json.dumps(value), encoding="utf-8")


def exercise(cwd, fixture_dir):
    def cli(script, *args, code=0, env=None):
        proc = subprocess.run([sys.executable, str(C / script), *map(str, args)],
                              cwd=cwd, capture_output=True, text=True, env=env)
        assert proc.returncode == code, (script, proc.returncode, proc.stdout, proc.stderr)
        return proc.stdout

    # Borrow an ID as an inert label only; no manifest URL is fetched or used.
    manifest = json.loads((cwd / C / "games.json").read_text(encoding="utf-8"))
    fixture_id = manifest[0]["id"]
    selection = cli("select_fixtures.py",
                    env={**os.environ, "REQUESTED_FIXTURE_IDS": fixture_id}).strip()
    assert json.loads(selection) == [fixture_id]

    # A locally generated ZIP with only Info.plist metadata; no app executable.
    fixture = fixture_dir / "synthetic.ipa"
    with ZipFile(fixture, "w") as archive:
        archive.writestr("Payload/Synthetic.app/Info.plist", plistlib.dumps({
            "CFBundleIdentifier": "example.synthetic", "CFBundleShortVersionString": "1.0",
            "CFBundleVersion": "7",
        }))
    pins = {"bundle_id": "example.synthetic", "version": "1.0", "build": "7",
            "sha256": sha256(fixture.read_bytes()).hexdigest()}
    identity = json.loads(cli("fixture_identity.py", fixture, *[
        token for field, value in pins.items()
        for token in ("--expect-" + field.replace("_", "-"), value)
    ]))
    plan_file, id_file, evidence_file = [
        fixture_dir / name for name in ("plan.json", "identity.json", "evidence.json")
    ]
    dump(plan_file, {fixture_id: pins})
    dump(id_file, identity)
    verified = json.loads(cli("playable_release_gate.py", "preflight", plan_file,
                              fixture_id, id_file))
    assert verified == {"id": fixture_id, "status": "identity-verified"}
    dump(id_file, {**identity, "expected": {"sha256": pins["sha256"]}})
    assert json.loads(cli("playable_release_gate.py", "preflight", plan_file, fixture_id,
                          id_file, code=1))["status"] == "blocked"

    results_root = fixture_dir / "raw"
    folder = results_root / f"compatibility-game-{fixture_id}"
    shots = folder / "shots"
    shots.mkdir(parents=True)
    frame_names = ("step01.png", "step03.png", "final.png")
    for idx, name in enumerate(frame_names):
        image = Image.new("RGB", (8, 8), (60, 40 + 10 * idx, 30))
        image.putpixel((idx, idx), (200, 10, 50))
        image.save(shots / name)
    (shots / "emulator.log").write_text("CPU emulation begins now.\n", encoding="utf-8")
    report = fixture_dir / "report"
    selection_env = {**os.environ, "SELECTED_FIXTURE_IDS": selection}
    result = {
        "id": fixture_id, "status": "observed", "sha256": pins["sha256"],
        "tap_exit": 0, "audio": {"status": "unavailable"}, "gameplay": "not assessed",
        "metrics": {"window_found": True, "emulator_exit_before_cleanup": None},
        "frames": [{"name": name, "screen": "visible"} for name in frame_names],
    }

    def summarize_then_evaluate(overrides, expect_code, expect_status):
        dump(folder / "result.json", {**result, **overrides})
        cli("summarize.py", results_root, report, env=selection_env)
        summarized = json.loads((report / "results.json").read_text(encoding="utf-8"))
        assert list(summarized) == [fixture_id]
        dump(evidence_file, {fixture_id: {
            "identity_report": identity, "result": summarized[fixture_id],
            "required_checks": {"touch_delivery": True, "frame_content": True,
                                "frame_change": True},
            "review_frames": dict(zip(("menu", "in_game", "after_input"), frame_names)),
        }})
        outcome = json.loads(cli("playable_release_gate.py", "evaluate", plan_file,
                                 evidence_file, code=expect_code))
        assert outcome["status"] == expect_status, outcome

    summarize_then_evaluate({"status": "skipped"}, 1, "blocked")
    summarize_then_evaluate({"tap_exit": 124}, 1, "blocked")
    summarize_then_evaluate({}, 3, "awaiting-human-review")
    print("Exact selector -> identity -> subset/visual summary -> strict gate smoke passed.")


if __name__ == "__main__":
    with TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as folder:
        cwd = Path(folder) / "composed"
        compose(cwd)
        for test in ("test_select_fixtures.py", "test_summarize_selection.py",
                     "test_probe_evidence.py", "test_fixture_identity.py",
                     "test_playable_release_gate.py"):
            subprocess.run([sys.executable, "-m", "unittest", "discover", "-s", str(C),
                            "-p", test, "-v"], cwd=cwd, check=True)
        exercise(cwd, Path(folder))
