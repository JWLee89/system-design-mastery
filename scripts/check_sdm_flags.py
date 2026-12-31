#!/usr/bin/env python3
"""Check that every `sdm <cmd> --flag` used in modules/**/*.md exists in the real CLI help.

Usage: cargo build --release (in tools/), then: python3 scripts/check_sdm_flags.py [path/to/sdm]
Exits 1 if any mismatch is found. Lines inside a '## Tool requests' section are skipped (they list wanted features)."""
import re, glob, subprocess, collections, sys
S = sys.argv[1] if len(sys.argv) > 1 else 'tools/target/release/sdm'
hc = {}
def h(parts):
    k = ' '.join(parts)
    if k not in hc:
        r = subprocess.run([S] + parts + ['--help'], capture_output=True, text=True, timeout=10)
        hc[k] = r.stdout + r.stderr
    return hc[k]
bad = collections.defaultdict(set)
for f in glob.glob('modules/**/*.md', recursive=True):
    treq = False
    for n, ln in enumerate(open(f), 1):
        if ln.startswith('#'):
            treq = ln.lstrip('#').strip().lower() == 'tool requests'
        if treq: continue
        for seg in re.split(r'&&|\|\||\||;|`', ln):
            m = re.search(r'\bsdm (gen|load|sim|util) ([a-z][a-z-]*)(.*)$', seg) or re.search(r'\bsdm (backend|proxy)()(.*)$', seg)
            if not m: continue
            parts = [m.group(1)] + ([m.group(2)] if m.group(2) else [])
            for fl in set(re.findall(r'(?<![\w-])(--[a-z][a-z0-9-]*)', m.group(3))):
                if fl != '--help' and fl not in h(parts):
                    bad[(' '.join(parts), fl)].add(f'{f}:{n}')
for (c, fl), locs in sorted(bad.items()):
    print(f'sdm {c} {fl}  <- {", ".join(sorted(locs)[:3])}{" ..." if len(locs) > 3 else ""}')
print(f'{len(bad)} mismatches')
sys.exit(1 if bad else 0)
