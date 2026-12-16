# Current state — piefed-rs

Derived 2026-11-26 from a same-pass repository inventory, `git rev-parse`, and host-side `systemctl`/`ss`/`estate.toml` probes. Status lists elsewhere link here; none were deleted.

| fact | measured value | source |
|---|---|---|
| HEAD before this docs pass | `5ed5a868` | `git rev-parse --short=8 HEAD` |
| unit | `piefed.service` = `active` | `systemctl --user is-active` on thinkcentre |
| app/nginx ports observed | 8021, 8020, 8031 | host `ss -ltnp` + estate.toml probe |
| feature rows | 424 | `docs/FEATURES.csv` parsed |
| status breakdown | {'implemented': 353, 'documented': 48, 'planned': 23} | `docs/FEATURES.csv` parsed |
| plan cards | 3 | `docs/plans/cards/` |

## Estate context

- Manifest site: `piefed`
- Capabilities and routes: read `estate.toml` on the host; this file does not cache them.

## Current-state pointers

- [Feature ledger](FEATURE-LEDGER.md) — counts by status and regeneration command.
- [Architecture](architecture.md) — runtime, ports, data, boundaries, deploy chain.
- [Decisions](DECISIONS.md) — evidence-backed refusals only.
- [Plan index](plans/README.md) — translated execution cards.
- [Docs index](README.md) — every document in this repo.

## Repository-specific status lists (retained)

- [docs/PARITY_MATRIX.md](../docs/PARITY_MATRIX.md) — repo-specific detail; current estate-wide state is this file.
- [docs/SESSION_HANDOFF_2026-11-11.md](../docs/SESSION_HANDOFF_2026-11-11.md) — repo-specific detail; current estate-wide state is this file.

## Re-derive

```bash
git rev-parse --short=8 HEAD
git status --porcelain
systemctl --user is-active piefed.service
ss -ltnp | grep -E '127.0.0.1'
python3 -c "import csv,collections;print(collections.Counter(r['status'] for r in csv.DictReader(open('docs/FEATURES.csv',newline=''))))"
```
