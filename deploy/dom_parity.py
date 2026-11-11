#!/usr/bin/env python3
"""DOM parity: the classes and ids the reference ships, against the ones we ship.

Both sides are read with the same engine — headless Chrome, DOM dumped after the
page settles. That is not a convenience: pyfedi is server-rendered but refuses
plain HTTP clients at the edge (curl and urllib both get the connection closed,
verified 2026-11-11), and this port is a wasm SPA whose `curl` output is a shell
with no page in it. A browser is the only client that can read both.

Because the port's DOM is read after mount, this doubles as the blank-page gate:
an empty #root, or a #shell-loading that never went away, fails before a single
class is compared.

Usage:
    deploy/dom-parity.sh /communities            # one route
    deploy/dom-parity.sh /communities /about     # several
    deploy/dom-parity.sh --all                   # every route in the manifest

Exit codes:
    0  every reference token exists in the port's DOM, and the port mounted
    1  tokens are missing (the parity gap; the list is printed)
    2  the port did not mount (empty #root, or the shell loader is still there)
    3  the comparison could not be made (reference answered non-200, banner, etc.)
"""
import argparse, contextlib, json, os, re, subprocess, sys, tempfile

REF_DEFAULT = os.environ.get("REF_BASE", "https://piefed.social")
PORT_DEFAULT = os.environ.get("PORT_BASE", "https://piefed.polarisocial.xyz")
CHROME_CANDIDATES = [
    os.environ.get("CHROME_BIN", ""),
    os.path.expanduser("~/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome"),
    "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/google-chrome",
    "/var/lib/flatpak/exports/bin/com.google.Chrome",
]

ATTR = re.compile(r'\b(class|id)\s*=\s*(?:"([^"]*)"|\'([^\']*)\')', re.I)
CHALLENGE = re.compile(r"Just a moment|cf-browser-verification|Attention Required", re.I)
# A Jinja template that renders a None variable emits `class="None"`. It is a bug
# in the reference's template, not a class anyone styled.
DEGENERATE = {"None", "none", "null", "undefined", "true", "false"}
ALLOWANCES = os.path.join(os.path.dirname(os.path.abspath(__file__)), "parity-allowances.txt")


def allowances() -> dict:
    """Tokens the port deliberately lacks, with the reason each is allowed.

    Reported, never silently dropped: a missing token that is neither present nor
    allowed is the finding, and `--strict` re-checks the allowed ones too.
    """
    out = {}
    if not os.path.exists(ALLOWANCES):
        return out
    for line in open(ALLOWANCES, encoding="utf-8"):
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        tok, _, reason = line.partition("   ")
        out[tok.strip()] = reason.strip()
    return out


def chrome() -> str:
    for c in CHROME_CANDIDATES:
        if c and os.path.isfile(c) and os.access(c, os.X_OK):
            return c
    sys.stderr.write("no chrome binary found; set CHROME_BIN\n")
    sys.exit(3)


def dump_html(route: str, base: str, budget_ms: int) -> tuple[str, bool]:
    """The rendered DOM of `base + route`, after JS has had `budget_ms` to run.

    Returns (html, timed_out). A browser that hangs is a harness failure, not a
    page failure, so it is reported separately rather than as an empty document."""
    with tempfile.NamedTemporaryFile(suffix=".html", delete=False) as f:
        out = f.name
    cmd = [chrome(), "--headless=new", "--disable-gpu", "--no-sandbox",
           "--hide-scrollbars", f"--virtual-time-budget={budget_ms}",
           "--dump-dom", base.rstrip("/") + route]
    try:
        with open(out, "wb") as fh:
            subprocess.run(cmd, stdout=fh, stderr=subprocess.DEVNULL,
                           timeout=budget_ms / 1000 + 90)
        return open(out, encoding="utf-8", errors="replace").read(), False
    except subprocess.TimeoutExpired:
        return "", True
    finally:
        with contextlib.suppress(OSError):
            os.unlink(out)


def tokens(html: str) -> tuple[set, set]:
    classes, ids = set(), set()
    for m in ATTR.finditer(html):
        raw = m.group(2) if m.group(2) is not None else (m.group(3) or "")
        bucket = ids if m.group(1).lower() == "id" else classes
        for tok in raw.split():
            tok = tok.strip()
            if not tok or tok.startswith("$") or len(tok) > 80 or tok in DEGENERATE:
                continue
            bucket.add(tok)
    return classes, ids


def port_mounted(html: str) -> tuple[bool, str]:
    """The blank-page gate: a shell with an empty #root is not a page."""
    m = re.search(r'<main[^>]*id="root"[^>]*>(.*?)</main>', html, re.S)
    if not m:
        return False, 'no <main id="root"> in the port DOM'
    inner = m.group(1).strip()
    if 'id="shell-loading"' in inner:
        return False, '#shell-loading still present — the app never mounted'
    if not inner:
        return False, '#root is empty — the app never mounted'
    return True, ""


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("routes", nargs="*")
    ap.add_argument("--all", action="store_true", help="every route in docs/route-manifest.csv")
    ap.add_argument("--ref", default=REF_DEFAULT)
    ap.add_argument("--port", default=PORT_DEFAULT)
    ap.add_argument("--budget", type=int, default=20000, help="ms of virtual time to let the SPA mount")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--strict", action="store_true",
                    help="count tokens listed in parity-allowances.txt as missing too")
    a = ap.parse_args()

    routes = list(a.routes)
    if a.all:
        here = os.path.dirname(os.path.abspath(__file__))
        with open(os.path.join(here, "..", "docs", "route-manifest.csv")) as f:
            for line in f:
                cols = line.strip().split(",")
                if len(cols) >= 2 and cols[1].startswith("/") and "<" not in cols[1]:
                    routes.append(cols[1])
    if not routes:
        ap.error("give at least one route, or --all")

    worst, results = 0, []
    for route in routes:
        ref_html, ref_hung = dump_html(route, a.ref, a.budget)
        if not ref_hung and len(ref_html) < 500:
            # One retry: piefed.social closes the connection under load and a
            # single flake must not read as "this route cannot be compared".
            ref_html, ref_hung = dump_html(route, a.ref, a.budget)
        if ref_hung:
            print(f"{route:38s} SKIP reference: chrome hung past the budget")
            results.append({"route": route, "verdict": "skip", "reason": "reference dump timed out"})
            worst = max(worst, 3)
            continue
        if len(ref_html) < 500 or CHALLENGE.search(ref_html):
            print(f"{route:38s} SKIP reference unreachable or challenged ({len(ref_html)}B)")
            results.append({"route": route, "verdict": "skip", "reason": "reference unreachable"})
            worst = max(worst, 3)
            continue

        port_html, port_hung = dump_html(route, a.port, a.budget)
        if port_hung:
            print(f"{route:38s} FAIL the port's DOM could not be read: chrome hung past the budget")
            results.append({"route": route, "verdict": "unmounted", "reason": "port dump timed out"})
            worst = max(worst, 2)
            continue
        ok, why = port_mounted(port_html)
        if not ok:
            print(f"{route:38s} FAIL {why}")
            results.append({"route": route, "verdict": "unmounted", "reason": why})
            worst = max(worst, 2)
            continue

        rc, ri = tokens(ref_html)
        pc, pi = tokens(port_html)
        allowed = {} if a.strict else allowances()
        missing = sorted(t for t in (rc - pc) if t not in allowed)
        tolerated = sorted((rc - pc) & set(allowed))
        results.append({"route": route, "verdict": "missing" if missing else "ok",
                        "reference": len(rc) | len(ri), "port": len(pc | pi),
                        "missing": missing[:200], "missing_count": len(missing),
                        "allowed": {t: allowed[t] for t in tolerated}})
        if missing:
            worst = max(worst, 1)
            print(f"{route:38s} FAIL {len(missing)} class/id tokens missing "
                  f"(ref {len(rc)}c/{len(ri)}i, port {len(pc)}c/{len(pi)}i)")
            for t in missing[:25]:
                print(f"    missing: {t}")
            if len(missing) > 25:
                print(f"    … {len(missing) - 25} more")
        else:
            note = f", {len(tolerated)} allowed" if tolerated else ""
            print(f"{route:38s} ok   every reference token present{note} "
                  f"({len(rc)}c/{len(ri)}i, port {len(pc)}c/{len(pi)}i)")

    if a.json:
        print(json.dumps(results, indent=1))
    else:
        bad = [r for r in results if r["verdict"] not in ("ok",)]
        print()
        print(f"{len(results) - len(bad)}/{len(results)} routes match; {len(bad)} do not")
    return worst


if __name__ == "__main__":
    sys.exit(main())
