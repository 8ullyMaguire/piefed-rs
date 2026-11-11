#!/usr/bin/env python3
"""Route manifest: every route pyfedi registers, as CSV, extracted from the spec.

Parsed with `ast`, not grep. A regex over decorator text counts commented-out
decorators and decorators quoted inside docstrings, and the spec has both
(`app/community/routes.py:264` and `app/feed/routes.py:342` are `# @bp.route(...)`
notes to the reader). `ast` sees only real decorators and resolves the blueprint
name, the path, the methods and the function in one pass.

One row per decorator, because a function with three `@bp.route` lines serves
three routes and a manifest that says "one" hides two of them.

Columns: file,line,path,methods,function,blueprint

Usage:
    deploy/route_manifest.py            # write docs/route-manifest.csv
    deploy/route_manifest.py --count    # print the row count (the gate)
    deploy/route_manifest.py --check    # exit 1 if the CSV on disk is stale
"""
import argparse, ast, csv, io, os, sys

SPEC = os.environ.get("PYFEDI", os.path.expanduser("~/code/python/pyfedi"))
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "docs", "route-manifest.csv")
FIELDS = ["file", "line", "path", "methods", "function", "blueprint"]


def _decorator_rows(tree: ast.AST, relpath: str):
    for node in ast.walk(tree):
        if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            continue
        for dec in node.decorator_list:
            if not (isinstance(dec, ast.Call) and isinstance(dec.func, ast.Attribute)
                    and dec.func.attr == "route"):
                continue
            owner = dec.func.value
            blueprint = owner.id if isinstance(owner, ast.Name) else ast.unparse(owner)
            path = ""
            if dec.args and isinstance(dec.args[0], ast.Constant) and isinstance(dec.args[0].value, str):
                path = dec.args[0].value
            methods = "GET"
            for kw in dec.keywords:
                if kw.arg == "methods" and isinstance(kw.value, (ast.List, ast.Tuple, ast.Set)):
                    vals = [e.value for e in kw.value.elts
                            if isinstance(e, ast.Constant) and isinstance(e.value, str)]
                    if vals:
                        methods = ",".join(sorted(vals))
            yield {"file": relpath, "line": dec.lineno, "path": path, "methods": methods,
                   "function": node.name, "blueprint": blueprint}


def rows():
    out = []
    for root, _dirs, files in os.walk(os.path.join(SPEC, "app")):
        for name in sorted(files):
            if not name.endswith(".py"):
                continue
            path = os.path.join(root, name)
            try:
                tree = ast.parse(open(path, encoding="utf-8").read(), filename=path)
            except (SyntaxError, OSError):
                continue
            out.extend(_decorator_rows(tree, os.path.relpath(path, SPEC)))
    out.sort(key=lambda r: (r["file"], r["line"]))
    return out


def render(data) -> str:
    buf = io.StringIO()
    w = csv.DictWriter(buf, fieldnames=FIELDS, lineterminator="\n")
    w.writeheader()
    w.writerows(data)
    return buf.getvalue()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--count", action="store_true")
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--out", default=OUT)
    a = ap.parse_args()

    data = rows()
    if a.count:
        print(len(data))
        return 0

    body = render(data)
    if a.check:
        current = open(a.out, encoding="utf-8").read() if os.path.exists(a.out) else ""
        if current != body:
            print(f"STALE — {a.out} does not match what the spec registers ({len(data)} routes)")
            return 1
        print(f"ok — {len(data)} routes in {os.path.relpath(a.out)}")
        return 0

    with open(a.out, "w", encoding="utf-8", newline="") as f:
        f.write(body)
    files = len({r["file"] for r in data})
    pages = sum(1 for r in data if "GET" in r["methods"].split(","))
    print(f"wrote {os.path.relpath(a.out)}: {len(data)} routes across {files} files ({pages} answer GET)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
