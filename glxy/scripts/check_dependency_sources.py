"""Reject packages resolved from multiple Cargo sources, regardless of version."""

import sys
import tomllib
from collections import defaultdict
from pathlib import Path

lockfile = Path(__file__).resolve().parents[1] / "Cargo.lock"
with lockfile.open("rb") as stream:
    packages = tomllib.load(stream)["package"]

sources = defaultdict(set)
for package in packages:
    # Each source-less entry is a distinct local package. A single path cannot
    # provide two versions of the same crate in one resolution.
    origin = package.get("source", f"path ({package['version']})")
    sources[package["name"]].add(origin)

conflicts = {name: origins for name, origins in sources.items() if len(origins) > 1}
for name, origins in sorted(conflicts.items()):
    print(f"{name} has multiple sources", file=sys.stderr)
    for origin in sorted(origins):
        print(f"  {origin}", file=sys.stderr)
if conflicts:
    sys.exit(1)
print(f"Verified one source per package name across {len(packages)} locked packages.")
