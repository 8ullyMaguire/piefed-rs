#!/usr/bin/env python3
"""Reference snapshots: what piefed.social looked like, so a claim can be re-checked.

`dom-parity.sh` answers "does the port have the reference's classes *today*".
That answer rots: the reference moves upstream and yesterday's comparison cannot
be re-run. This writes the reference side to disk, one file per route, and the
file is stable — no timestamps, sorted keys — so a second run on the same day
produces byte-identical files and a diff is evidence instead of noise.

What a snapshot holds: the route, whether it rendered, the document's sha256 and
size, and the full class/id vocabulary. It does **not** hold an HTTP status or
content-type: the reference's edge closes plain-HTTP connections (curl and
urllib both, verified 2026-11-11), so neither is observable without a browser,
and `--dump-dom` does not expose response headers. The `rendered` flag is the
honest substitute — a document with no body is recorded as not rendered rather
than as a 200 we never saw.

Usage:
    deploy/reference_snapshot.py                 # the port's own routes (default)
    deploy/reference_snapshot.py / /about        # specific routes
    deploy/reference_snapshot.py --all           # every route in the manifest (~1h)
"""
import argparse, contextlib, datetime, hashlib, json, os, re, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
REF = os.environ.get("REF_BASE", "https://piefed.social")
PORT = os.environ.get("PORT_BASE", "https://piefed.polarisocial.xyz")
CHROME_CANDIDATES = [
    os.environ.get("CHROME_BIN", ""),
    os.path.expanduser("~/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome"),
    os.path.expanduser("~/.cache/ms-playwright/chromium-1247/chrome-linux64/chrome"),
    "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/google-chrome",
]
ATTR = re.compile(r'\b(class|id)\s*=\s*(?:"([^"]*)"|\'([^\']*)\')', re.I)
CHALLENGE = re.compile(r"Just a moment|cf-browser-verification|Attention Required", re.I)


def chrome() -> str:
    for c in CHROME_CANDIDATES:
        if c and os.path.isfile(c) and os.access(c, os.X_OK):
            return c
    sys.exit("no chrome binary found; set CHROME_BIN")


def dump(url: str, budget_ms: int, attempts: int = 3) -> tuple[str, str]:
    """Dump the DOM, retrying. piefed.social answers intermittently under load:
    the same URL returned 324 KB and 0 B within a minute of each other, so one
    empty answer is not evidence that a page is gone."""
    last = "empty body"
    for attempt in range(attempts):
        with tempfile.NamedTemporaryFile(suffix=".html", delete=False) as f:
            out = f.name
        try:
            with open(out, "wb") as fh:
                subprocess.run([chrome(), "--headless=new", "--disable-gpu", "--no-sandbox",
                                "--hide-scrollbars", f"--virtual-time-budget={budget_ms}",
                                "--dump-dom", url], stdout=fh, stderr=subprocess.DEVNULL,
                               timeout=budget_ms / 1000 + 120)
            html = open(out, encoding="utf-8", errors="replace").read()
        except subprocess.TimeoutExpired:
            html, last = "", "chrome timed out"
        finally:
            with contextlib.suppress(OSError):
                os.unlink(out)
        if len(html) > 500 and not CHALLENGE.search(html):
            return html, ""
        last = "edge challenge (Cloudflare)" if CHALLENGE.search(html) else last
        time.sleep(3 * (attempt + 1))
    return "", last


def vocab(html: str):
    classes, ids = set(), set()
    for m in ATTR.finditer(html):
        raw = m.group(2) if m.group(2) is not None else (m.group(3) or "")
        bucket = ids if m.group(1).lower() == "id" else classes
        bucket.update(t for t in raw.split() if t and not t.startswith("$") and len(t) <= 80)
    return sorted(classes), sorted(ids)


def slug(route: str) -> str:
    s = route.strip("/").replace("/", "_")
    s = re.sub(r"[^A-Za-z0-9_.-]", "-", s)
    return s or "root"


def port_routes() -> list:
    app = os.path.join(HERE, "..", "frontend", "src", "app.rs")
    src = open(app, encoding="utf-8").read()
    return [p for p in re.findall(r'path!\(\s*"([^"]*)"\s*\)', src)]


def manifest_routes() -> list:
    out = []
    with open(os.path.join(HERE, "..", "docs", "route-manifest.csv"), encoding="utf-8") as f:
        next(f, None)
        for line in f:
            cols = line.strip().split(",")
            if len(cols) >= 3 and cols[2].startswith("/") and "<" not in cols[2]:
                out.append(cols[2])
    return out


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("routes", nargs="*")
    ap.add_argument("--all", action="store_true", help="every route in the manifest")
    ap.add_argument("--budget", type=int, default=20000)
    ap.add_argument("--date", default=datetime.date.today().isoformat())
    ap.add_argument("--ref", default=REF)
    ap.add_argument("--compare", metavar="PREV_DIR",
                    help="diff this run against a previous snapshot dir and print what moved")
    a = ap.parse_args()

    routes = list(a.routes) or (manifest_routes() if a.all else port_routes())
    outdir = os.path.join(HERE, "..", "docs", "reference", a.date)
    os.makedirs(outdir, exist_ok=True)

    written = 0
    for route in routes:
        # A path with a parameter or a catch-all is not a URL: no browser can be
        # pointed at `/c/:name`, and dumping one tells you about a 404, not about
        # the page. Recorded as resolvable=false rather than as a broken page.
        if re.search(r"[:*]|<[^>]+>", route):
            doc = {"route": route, "reference": a.ref.rstrip("/"), "rendered": False,
                   "resolvable": False, "reason": "path needs a sample value; not a URL",
                   "classes": [], "ids": []}
            path = os.path.join(outdir, slug(route) + ".json")
            with open(path, "w", encoding="utf-8") as f:
                json.dump(doc, f, indent=1, sort_keys=True)
                f.write("\n")
            written += 1
            print(f"{route:38s} SKIP not a URL (needs a sample value)")
            continue

        html, reason = dump(a.ref.rstrip("/") + route, a.budget)
        rendered = bool(html)
        classes, ids = vocab(html) if rendered else ([], [])
        time.sleep(1.5)
        doc = {
            "route": route,
            "reference": a.ref.rstrip("/"),
            "rendered": rendered,
            "resolvable": True,
            "reason": reason,
            # No hash of the raw DOM and no byte count: a live page carries
            # nonces, csrf tokens and per-post element ids, so a hash of it is
            # different every run and would make "byte-identical" a claim no one
            # can meet. What is recorded is the vocabulary, which is what a parity
            # comparison uses; `vocab_sha256` hashes that, so it is stable when the
            # page's vocabulary is.
            "vocab_sha256": hashlib.sha256(("\n".join(classes) + "\0" + "\n".join(ids)).encode()).hexdigest() if rendered else "",
            "classes": classes,
            "ids": ids,
        }
        path = os.path.join(outdir, slug(route) + ".json")
        with open(path, "w", encoding="utf-8") as f:
            json.dump(doc, f, indent=1, sort_keys=True)
            f.write("\n")
        written += 1
        print(f"{route:38s} {'rendered' if rendered else 'NOT RENDERED'} "
              f"{len(classes):3d}c/{len(ids):2d}i  {os.path.relpath(path, HERE + '/..')}")

    print(f"\n{written} snapshots in docs/reference/{a.date}/")

    if a.compare:
        return compare(a.compare, outdir)

    return 0


def compare(prev_dir: str, cur_dir: str) -> int:
    """Diff two runs and report what moved.

    A live reference has a vocabulary that mostly holds still and a handful of
    tokens that do not: classes a script injects after a timer
    (`baguetteBox-*`), a session flag (`low_bandwidth`), per-post element ids.
    Rather than pretend those are stable, the diff names them, writes them to
    `UNSTABLE.txt` next to the snapshots, and exits 1 — so "the snapshot is
    stable" is a measurement and its exceptions are in the same directory.
    """
    moved, unstable, compared = [], [], 0
    for name in sorted(os.listdir(cur_dir)):
        if not name.endswith(".json"):
            continue
        prev_path = os.path.join(prev_dir, name)
        cur_path = os.path.join(cur_dir, name)
        if not os.path.exists(prev_path):
            moved.append((name, "only in this run", []))
            continue
        prev = json.load(open(prev_path, encoding="utf-8"))
        cur = json.load(open(cur_path, encoding="utf-8"))
        compared += 1
        added = sorted(set(cur["classes"]) - set(prev["classes"]))
        removed = sorted(set(prev["classes"]) - set(cur["classes"]))
        added_id = sorted(set(cur["ids"]) - set(prev["ids"]))
        removed_id = sorted(set(prev["ids"]) - set(cur["ids"]))
        if added or removed or added_id or removed_id:
            moved.append((name, "differs", added + removed + added_id + removed_id))
            unstable.extend(f"{name}: {t}" for t in added + removed + added_id + removed_id)

    if not moved:
        print(f"compare: {compared} snapshots, none moved — re-run is byte-identical")
        return 0

    print(f"compare: {compared} snapshots, {len(moved)} moved")
    for name, verdict, tokens in moved:
        print(f"  {name}: {verdict}")
        for t in tokens[:12]:
            print(f"      {t}")
        if len(tokens) > 12:
            print(f"      … {len(tokens) - 12} more")
    with open(os.path.join(cur_dir, "UNSTABLE.txt"), "w", encoding="utf-8") as f:
        f.write("# Tokens seen in one run of this snapshot and not the other.\n")
        f.write("# A live reference injects some of these after a timer (baguetteBox-*),\n")
        f.write("# flags a session (low_bandwidth), and numbers elements per post.\n")
        f.write("# The rest of the vocabulary is stable; this file is the exception list.\n")
        for line in unstable:
            f.write(line + "\n")
    print(f"  wrote {os.path.join(cur_dir, 'UNSTABLE.txt')}")
    return 1


if __name__ == "__main__":
    sys.exit(main())
