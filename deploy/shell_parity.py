#!/usr/bin/env python3
"""Shell parity: the classes and ids base.html puts on a page *in a given state*,
against the ones the port's shell ships in that same state.

Why not "every class in base.html": nearly every class in base.html sits inside a
Jinja branch. Measured 2026-11-11, all 32 classes and 15 ids the port's `/` was
missing were gated on a condition — `current_user.is_authenticated`,
`current_user.unread_notifications`, `active_parent == 'communities'`,
`show_explore()`, `current_user.font == 'dyslexic'`. Demanding them on an
anonymous `/` demands classes the reference does not render there either, so the
first version of this file reported 47 "gaps" that were not gaps.

The expected set is therefore computed per state: every token gets the stack of
`{% if %}` conditions enclosing it, each condition is evaluated against the named
state, and only the tokens whose conditions hold are required.

States are named after what the S0 gate must prove:
    anonymous      a logged-out visitor on `/`                  (comparable now)
    authenticated  a logged-in user, no notifications           (needs a session)
    unread         a logged-in user with unread notifications   (needs a session)
    community      a page that sets `community`                 (needs a session)
    admin          debug_mode on                                (needs a session)

A state the port cannot be put into is reported NOT COMPARABLE and exits 3. That
is deliberate: a state that reads green because neither side has the branch is
the false pass this harness exists to prevent.

Usage:
    deploy/shell_parity.py                       # anonymous, against the live port
    deploy/shell_parity.py --state unread        # says it cannot compare yet
    deploy/shell_parity.py --dump-expected       # token counts per state, no network

Exit: 0 match · 1 tokens missing · 2 port did not mount · 3 not comparable.
"""
import argparse, contextlib, json, os, re, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
BASE_HTML = os.environ.get("BASE_HTML", os.path.expanduser("~/code/python/pyfedi/app/templates/base.html"))
PORT = os.environ.get("PORT_BASE", "https://piefed.polarisocial.xyz")

CHROME_CANDIDATES = [
    os.environ.get("CHROME_BIN", ""),
    os.path.expanduser("~/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome"),
    os.path.expanduser("~/.cache/ms-playwright/chromium-1247/chrome-linux64/chrome"),
    "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/google-chrome",
]

ATTR = re.compile(r'\b(class|id)\s*=\s*(?:"([^"]*)"|\'([^\']*)\')', re.I)
IF_RE = re.compile(r"\{%-?\s*(if|elif|else|endif)\b\s*(.*?)\s*-?%\}")
DEBRIS = re.compile(r"^[\s'\"{}%|=().,\[\]]+|[\s'\"{}%|=().,\[\]]+$")
IDENT = re.compile(r"^[A-Za-z][A-Za-z0-9_-]*$")
# A `{% %}` tag my IF_RE splitter did not consume leaves its words in the text;
# they are template syntax, not classes.
JINJA_ANY = re.compile(r"\{[{%].*?[}%]\}", re.S)
JINJA_WORDS = {"if", "elif", "else", "endif", "for", "endfor", "in", "not", "and", "or",
               "is", "none", "true", "false", "endif", "set", "endset", "block"}

STATES = {
    # `current_user.is_anonymous` is what base.html branches on for the navbar's
    # two variants; leaving it out made every `{% else %}` (the signed-in menu)
    # count as true for a logged-out visitor.
    "anonymous": {"current_user.is_anonymous": True},
    "authenticated": {"current_user.is_authenticated": True},
    "unread": {"current_user.is_authenticated": True,
               "current_user.unread_notifications": True},
    "community": {"current_user.is_authenticated": True, "community": True},
    "admin": {"current_user.is_authenticated": True, "debug_mode": True},
}
LIVE_STATES = {"anonymous"}
# Values base.html branches on. A condition over one of these is false unless the
# state says otherwise; anything else is unknown and counts as true (over-demand).
KNOWN_DOMAINS = {"current_user", "community", "debug_mode", "show_explore",
                 "active_parent", "active_child", "roles_with", "site"}


def chrome() -> str:
    for c in CHROME_CANDIDATES:
        if c and os.path.isfile(c) and os.access(c, os.X_OK):
            return c
    sys.exit("no chrome binary found; set CHROME_BIN")


def dump(url: str, budget_ms: int = 20000) -> str:
    with tempfile.NamedTemporaryFile(suffix=".html", delete=False) as f:
        out = f.name
    try:
        with open(out, "wb") as fh:
            subprocess.run([chrome(), "--headless=new", "--disable-gpu", "--no-sandbox",
                            "--hide-scrollbars", f"--virtual-time-budget={budget_ms}",
                            "--dump-dom", url], stdout=fh, stderr=subprocess.DEVNULL,
                           timeout=budget_ms / 1000 + 120)
        return open(out, encoding="utf-8", errors="replace").read()
    except subprocess.TimeoutExpired:
        return ""
    finally:
        with contextlib.suppress(OSError):
            os.unlink(out)


def evaluate(cond: str, state: dict) -> bool:
    """One base.html condition, reduced to what this port can know.

    Only the shapes the template uses are evaluated: attribute tests (`x.y`),
    equality (`a == 'b'`), calls (`f()`) and presence (`community`). A condition
    in a shape not recognised here counts as true, which over-demands rather than
    under-demands: a harness that drops a condition it cannot read is the failure
    mode this file exists to avoid.
    """
    cond = cond.strip()
    if not cond or cond == "else":
        return True
    m = re.match(r"^([\w.()]+)\s*==\s*'([^']*)'$", cond)
    if m:
        left, right = m.group(1), m.group(2)
        if left in state:
            return str(state[left]) == right
        # `active_parent == 'communities'` is route bookkeeping no page sets for
        # an anonymous home view; treat an unknown comparison as false.
        return False
    # A condition over one of the app's own values: absent from the state means
    # false, which is what an anonymous visitor sees. `current_user.is_admin()` and
    # friends fall here too — no state below grants them.
    head = re.match(r"^([\w]+)", cond)
    if head and head.group(1) in KNOWN_DOMAINS:
        for key, val in state.items():
            if cond.startswith(key) or head.group(1) == key.split(".")[0]:
                if cond.startswith(key):
                    return bool(val)
        return bool(state.get(head.group(1), False))
    return True


def expected_tokens(html: str, state: dict):
    """The (classes, ids) base.html emits in `state`."""
    lines = html.splitlines()
    stack, enclosing = [], []
    for line in lines:
        for m in IF_RE.finditer(line):
            kind, rest = m.group(1), m.group(2)
            if kind == "if":
                stack.append((rest, False))
            elif kind == "elif":
                if stack:
                    stack[-1] = (rest, False)
            elif kind == "else":
                # `{% else %}` is the *negation* of the branch before it: base.html
                # shows the bell with a count when there are unread notifications
                # and without one otherwise, so treating else as "always" would
                # demand both variants in every state.
                if stack:
                    stack[-1] = (stack[-1][0], not stack[-1][1])
            elif kind == "endif":
                if stack:
                    stack.pop()
        enclosing.append(list(stack))

    classes, ids = set(), set()
    for i, line in enumerate(lines):
        # Tags on this line, with their column, so an attribute that follows an
        # inline `{% if %}` is judged against it. base.html writes whole elements
        # as one-liners (`:301`, `:299`), and a stack snapshot taken only at the
        # start of the line would count the signed-in Settings link as required of
        # a logged-out visitor.
        events = [(m.start(), m.group(1), m.group(2)) for m in IF_RE.finditer(line)]
        for m in ATTR.finditer(line):
            stack_at = list(enclosing[i])
            for col, kind, rest in events:
                if col > m.start():
                    break
                stack_at = _apply(stack_at, kind, rest)
            outer = all(evaluate(c, state) != neg for c, neg in stack_at)
            raw = m.group(2) if m.group(2) is not None else (m.group(3) or "")
            bucket = ids if m.group(1).lower() == "id" else classes
            for tok in value_tokens(raw, state, outer):
                bucket.add(tok)
    return classes, ids


def _apply(stack, kind, rest):
    """One `{% %}` tag applied to a condition stack of (cond, negated) pairs."""
    stack = list(stack)
    if kind == "if":
        stack.append((rest, False))
    elif kind == "elif":
        if stack:
            stack[-1] = (rest, False)
    elif kind == "else":
        if stack:
            stack[-1] = (stack[-1][0], not stack[-1][1])
    elif kind == "endif":
        if stack:
            stack.pop()
    return stack


def value_tokens(value: str, state: dict, outer: bool):
    """Tokens of one attribute value, honouring `{% if %}` written inside it."""
    local, emit = [], []   # local entries are (cond, negated)
    pieces = IF_RE.split(value)          # text, kind, cond, text, kind, cond, …, text
    emit.append((pieces[0], list(local)))
    for k in range(1, len(pieces), 3):
        kind, cond, text = pieces[k], pieces[k + 1], pieces[k + 2] if k + 2 < len(pieces) else ""
        if kind == "if":
            local.append((cond, False))
        elif kind == "elif":
            if local:
                local[-1] = (cond, False)
        elif kind == "else":
            if local:
                local[-1] = (local[-1][0], not local[-1][1])
        elif kind == "endif":
            if local:
                local.pop()
        emit.append((text, list(local)))
    out = []
    for text, conds in emit:
        if not outer or not all(evaluate(c, state) != neg for c, neg in conds):
            continue
        # `class="alert alert-{{ category }}"` renders as `alert-danger`, never as
        # `alert-`: a literal glued to an expression is a prefix, not a class, so
        # the pieces either side of the marker are dropped rather than kept.
        for tok in JINJA_ANY.sub("\x00", text).split():
            if "\x00" in tok:
                continue
            tok = DEBRIS.sub("", tok)
            if IDENT.match(tok) and len(tok) <= 60 and tok.lower() not in JINJA_WORDS:
                out.append(tok)
    return out


def dom_tokens(html: str):
    classes, ids = set(), set()
    for m in ATTR.finditer(html):
        raw = m.group(2) if m.group(2) is not None else (m.group(3) or "")
        bucket = ids if m.group(1).lower() == "id" else classes
        for tok in raw.split():
            tok = DEBRIS.sub("", tok)
            if IDENT.match(tok) and len(tok) <= 60:
                bucket.add(tok)
    return classes, ids


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--state", default="anonymous", choices=sorted(STATES))
    ap.add_argument("--route", default="/")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--dump-expected", action="store_true")
    a = ap.parse_args()

    src = open(BASE_HTML, encoding="utf-8").read()

    if a.dump_expected:
        for name in sorted(STATES):
            c, i = expected_tokens(src, STATES[name])
            print(f"{name:14s} {len(c):3d} classes {len(i):2d} ids")
        c, i = expected_tokens(src, STATES[a.state])
        print(f"\n-- {a.state}:")
        for t in sorted(c):
            print(f"class {t}")
        for t in sorted(i):
            print(f"id    {t}")
        return 0

    exp_c, exp_i = expected_tokens(src, STATES[a.state])
    if a.state not in LIVE_STATES:
        print(f"NOT COMPARABLE — the port cannot be put into the '{a.state}' state "
              f"yet (no logged-in shell); base.html expects {len(exp_c)}c/{len(exp_i)}i there")
        return 3

    html = dump(PORT.rstrip("/") + a.route)
    if not html:
        print("FAIL the port's DOM could not be read (chrome got nothing)")
        return 2
    port_c, port_i = dom_tokens(html)

    missing_c, missing_i = sorted(exp_c - port_c), sorted(exp_i - port_i)
    report = {"state": a.state, "route": a.route, "expected_classes": len(exp_c),
              "expected_ids": len(exp_i), "port_classes": len(port_c),
              "port_ids": len(port_i), "missing_classes": missing_c,
              "missing_ids": missing_i, "missing_total": len(missing_c) + len(missing_i)}
    if a.json:
        print(json.dumps(report, indent=1))
    else:
        print(f"state {a.state}, route {a.route}: base.html expects "
              f"{len(exp_c)} classes / {len(exp_i)} ids")
        print(f"port ships {len(port_c)} classes / {len(port_i)} ids")
        if report["missing_total"]:
            print(f"\nMISSING {report['missing_total']} ({len(missing_c)} classes, "
                  f"{len(missing_i)} ids):")
            for t in missing_c:
                print(f"  class {t}")
            for t in missing_i:
                print(f"  id    {t}")
        else:
            print("\nok — the port's shell matches base.html in this state")
    return 0 if report["missing_total"] == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
