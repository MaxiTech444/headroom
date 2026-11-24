#!/usr/bin/env python3
"""Re-run every scenario behind evidence/*.cert.json and compare measurement hashes.

    python3 scripts/check-evidence.py [path/to/headroom]

A measurement hash covers only what was measured, so it must be identical on
any machine. Any difference means the committed evidence no longer holds.
"""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
binary = sys.argv[1] if len(sys.argv) > 1 else str(ROOT / "target/release/headroom")
failed = False
with tempfile.TemporaryDirectory() as tmp:
    for cert_path in sorted((ROOT / "evidence").glob("*.cert.json")):
        committed = json.loads(cert_path.read_text())
        name = committed["scenario"]["definition"]["name"]
        proc = subprocess.run(
            [binary, "run", "--quiet", "--out", tmp, committed["scenario"]["path"]],
            cwd=ROOT, capture_output=True, text=True,
        )
        fresh_path = Path(tmp) / f"{name}.cert.json"
        if not fresh_path.exists():
            print(f"FAIL {name}: run produced no certificate\n{proc.stderr}")
            failed = True
            continue
        fresh = json.loads(fresh_path.read_text())
        same = fresh["measurement_hash"] == committed["measurement_hash"]
        print(f"{'ok  ' if same else 'FAIL'} {name}: {fresh['measurement_hash'][:16]} vs committed {committed['measurement_hash'][:16]}")
        failed |= not same
sys.exit(1 if failed else 0)
