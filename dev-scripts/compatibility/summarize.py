#!/usr/bin/env python3
"""Produce one conservative table; screenshots require human review."""
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])
games = json.loads(Path('dev-scripts/compatibility/games.json').read_text())
results = {}
for path in root.rglob('result.json'):
    result = json.loads(path.read_text())
    results[result['id']] = result
rows = ['| Game | Status | Headless exit | Menu | Gameplay | Evidence / reason |', '|---|---|---:|---|---|---|']
for game in games:
    r = results.get(game['id'], {})
    reason = r.get('reason', 'Screenshots require review' if r else 'No matrix result (job failed or was cancelled)')
    rows.append('| {} | {} | {} | {} | {} | {} |'.format(game['name'].replace('|', '\\|'), r.get('status', 'missing'), r.get('headless_exit', '—'), r.get('menu', 'unknown'), r.get('gameplay', 'unknown'), reason.replace('|', '\\|').replace('\n', ' ')))
print('\n'.join(rows))
print('\nExit 124 means the headless run reached its time limit; it does not prove success. Menu, gameplay, freezes, visual defects and lag require screenshot/log review and interaction.')
