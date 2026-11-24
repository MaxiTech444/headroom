#!/usr/bin/env python3
"""Fail if a Markdown file links to a repository path that does not exist."""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
broken = []
for md in sorted(ROOT.rglob("*.md")):
    if any(part in ("target", "node_modules", ".git") for part in md.parts):
        continue
    for target in LINK.findall(md.read_text(encoding="utf-8")):
        if re.match(r"^[a-z]+:", target) or target.startswith("#"):
            continue
        path = target.split("#", 1)[0]
        if path and not (md.parent / path).exists():
            broken.append(f"{md.relative_to(ROOT)}: {target}")
print("\n".join(broken) if broken else "all relative links resolve")
sys.exit(1 if broken else 0)
