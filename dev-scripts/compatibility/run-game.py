#!/usr/bin/env python3
"""Run one fixture in CI; never infer menu/gameplay from FPS or liveness."""
import json
import os
from pathlib import Path
import subprocess
import sys
import urllib.parse
import urllib.request
import zipfile

ROOT = Path(__file__).resolve().parents[2]
game = next(g for g in json.loads((ROOT / 'dev-scripts/compatibility/games.json').read_text()) if g['id'] == sys.argv[1])
out = ROOT / 'results' / game['id']
out.mkdir(parents=True, exist_ok=True)
result = {'id': game['id'], 'name': game['name'], 'menu': 'unknown', 'gameplay': 'unknown', 'visual_review': 'pending'}


def save():
    (out / 'result.json').write_text(json.dumps(result, indent=2) + '\n')


def truckers_url():
    # Search identifiers, then inspect filenames; never substitute another version.
    query = urllib.parse.urlencode({'q': '"Truckers Delight"', 'fl[]': 'identifier', 'rows': 50, 'output': 'json'})
    with urllib.request.urlopen('https://archive.org/advancedsearch.php?' + query, timeout=30) as r:
        docs = json.load(r)['response']['docs']
    for doc in docs:
        ident = doc['identifier']
        with urllib.request.urlopen('https://archive.org/metadata/' + urllib.parse.quote(ident), timeout=30) as r:
            files = json.load(r).get('files', [])
        for entry in files:
            name = entry['name']
            if ('truckers' in name.lower() and '1.0.3' in name.lower()
                    and name.lower().endswith('.ipa') and '.rar/' not in name.lower()):
                return 'https://archive.org/download/' + urllib.parse.quote(ident) + '/' + urllib.parse.quote(name, safe='/')
    return None

try:
    if 'skip' in game:
        result.update(status='skipped', reason=game['skip'])
    else:
        try:
            url = game.get('url') or truckers_url()
            if not url:
                raise ValueError('Exact Truckers 1.0.3 IPA not found in archive.org search')
            ipa = Path(os.environ['RUNNER_TEMP']) / 'game.ipa'
            download = subprocess.run(['curl', '-fLSs', '--retry', '2', '--connect-timeout', '20', '--max-time', '600', url, '-o', str(ipa)])
            if download.returncode or not zipfile.is_zipfile(ipa):
                raise ValueError('Download failed or is not a valid IPA zip')
            result['download_url'] = url
        except (OSError, ValueError, KeyError) as exc:
            result.update(status='skipped', reason=str(exc))
        else:
            env = dict(os.environ, ALSOFT_DRIVERS='null', LIBGL_ALWAYS_SOFTWARE='1', RUST_BACKTRACE='1')
            emulator = ROOT / 'emulator'
            headless = ['xvfb-run', '-a', '-s', '-screen 0 1280x960x24', 'timeout', '60s', str(emulator / 'touchHLE'), str(ipa), '--headless', '--no-error-popup']
            with (out / 'headless.log').open('w') as log:
                result['headless_exit'] = subprocess.run(headless, cwd=emulator, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
            shots = ['xvfb-run', '-a', '-s', '-screen 0 1280x960x24', 'timeout', '180s', 'python3', str(ROOT / 'dev-scripts/ai-tap-sequence.py'), str(ipa), '--exe', str(emulator / 'touchHLE'), '--cwd', str(emulator), '--out', str(out / 'shots'), '--step', '10:-', '--step', '25:-', '--final-wait', '5', '--', '--no-error-popup', '--overlay=off']
            with (out / 'tap.log').open('w') as log:
                result['tap_exit'] = subprocess.run(shots, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT).returncode
            result['status'] = 'captured' if list((out / 'shots').glob('*.png')) else 'no screenshot'
finally:
    save()
