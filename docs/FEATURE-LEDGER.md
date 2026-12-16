# Feature ledger — piefed-rs

Derived from `docs/FEATURES.csv (translated from repo facts)` on 2026-11-26. The CSV is the machine-readable input; this ledger is
generated, never hand-edited. Counts are recomputed from the CSV by the command below.

<!-- COUNTS:BEGIN -->
Rows derived from docs/FEATURES.csv on 2026-11-26: **424** total.

| status | rows |
|---|---:|
| documented | 48 |
| implemented | 353 |
| planned | 23 |
<!-- COUNTS:END -->

## What the statuses mean

`implemented` — a source module, script or declared route exists in the tree.
`documented` — a capability is described in a repository document.
`planned` — a capability appears only in a plan/roadmap document.
`decided` — a recorded decision/ADR, not a shipped surface.

Every row names its own source file (and line where applicable) in the CSV.
Current product state: [docs/STATUS.md](STATUS.md).

## Regenerate

```bash
python3 - <<'PY'
import csv, collections, datetime, pathlib, re
rows = list(csv.DictReader(open('docs/FEATURES.csv', newline='')))
counts = collections.Counter(row['status'] for row in rows)
date = datetime.date.today().isoformat()
block = ('<!-- COUNTS:BEGIN -->\nRows derived from docs/FEATURES.csv on ' + date +
         ': **' + str(len(rows)) + '** total.\n\n| status | rows |\n|---|---:|\n' +
         ''.join('| ' + k + ' | ' + str(v) + ' |\n' for k, v in sorted(counts.items())) +
         '<!-- COUNTS:END -->')
ledger = pathlib.Path('docs/FEATURE-LEDGER.md')
text = ledger.read_text()
ledger.write_text(re.sub(r'<!-- COUNTS:BEGIN -->.*?<!-- COUNTS:END -->', block, text, count=1, flags=re.S))
PY
```

Running it again is idempotent: it only replaces the marked counts block.

## Evidence

Derivation sources: `docs/route-manifest.csv`, `docs/API_REFERENCE.md`, `docs/plan`.
No counts are taken from prose in this or any other document.
