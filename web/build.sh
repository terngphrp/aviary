#!/usr/bin/env bash
# build.sh — assemble the static landing page.
# Replaces every "<!-- INJECT:<name> -->" marker in index.template.html
# with the contents of sections/<name>.html, writing index.html.
# No deps beyond python3. Run from anywhere: ./web/build.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

python3 - "$here" <<'PY'
import re, sys, pathlib
root = pathlib.Path(sys.argv[1])
tpl  = (root / "index.template.html").read_text()

def inject(m):
    name = m.group(1).strip()
    f = root / "sections" / f"{name}.html"
    if not f.exists():
        return f"<!-- MISSING SECTION: {name} -->"
    return f.read_text().rstrip() + "\n"

out = re.sub(r"<!--\s*INJECT:([a-z0-9-]+)\s*-->", inject, tpl)
(root / "index.html").write_text(out)
print(f"built {root/'index.html'} ({len(out)} bytes)")
PY
