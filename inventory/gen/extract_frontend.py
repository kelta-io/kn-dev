#!/usr/bin/env python3
"""Frontend, test and doc extractors for the Kelta feature inventory.

Reads a Kelta checkout (or a `git archive` snapshot with a `.ref-sha` file) and writes one JSON
array per kind into the output directory, plus `_meta_frontend.json`.

    python3 inventory/gen/extract_frontend.py --ref <kelta checkout> --out inventory/sources/

Stdlib + PyYAML only. Deterministic: items sorted by id, keys sorted, no timestamps. Extraction is
static (regex over comment/string-masked source), so anything built at run time (routes from
plugins, tests generated in loops, test ids built from variables) is reported as such, not
resolved. See extract_frontend.md for per-kind method, counts and known gaps.
"""
from __future__ import annotations

import argparse
import bisect
import json
import os
import re
import subprocess
import sys
from pathlib import Path

import yaml

KINDS = [
    "ui-routes",
    "ui-setup-entries",
    "ui-registries",
    "ui-nav-grammar",
    "i18n",
    "e2e-tests",
    "e2e-specs",
    "harness-tests",
    "router-goldens",
    "ci-scripts",
    "cli-commands",
    "sdk-exports",
    "status-rows",
    "docs",
    "testids",
]

UI_SRC = "kelta-ui/app/src"


# --------------------------------------------------------------------------------------------
# Source loading and masking
# --------------------------------------------------------------------------------------------

REGEX_PREV_CHARS = set("(,=:[!&|?{};+-*%<>~^")
REGEX_PREV_WORDS = {
    "return", "typeof", "case", "do", "else", "in", "of", "new", "delete", "void", "throw",
    "yield", "await", "instanceof",
}


def mask_js(text: str, jsx: bool = False):
    """Blank comments and the *contents* of string/template/regex literals (delimiters kept).

    Returns (masked, literals) where masked has the same length as text and literals maps the
    start offset of each literal (its opening delimiter) to (end_offset_exclusive, delimiter).
    A quote that is not closed on the same line is treated as plain text (JSX text apostrophes).
    """
    n = len(text)
    out = list(text)
    lits: dict[int, tuple[int, str]] = {}

    def blank(a: int, b: int) -> None:
        for k in range(a, min(b, n)):
            if out[k] != "\n":
                out[k] = " "

    def skip_string(i: int, q: str):
        j = i + 1
        while j < n:
            ch = text[j]
            if ch == "\\":
                j += 2
                continue
            if ch == q:
                return j + 1
            if ch == "\n":
                return None
            j += 1
        return None

    def skip_expr(j: int) -> int:
        depth = 1
        while j < n:
            ch = text[j]
            if ch in "\"'":
                e = skip_string(j, ch)
                j = e if e else j + 1
                continue
            if ch == "`":
                j = skip_template(j)
                continue
            if ch == "/" and j + 1 < n and text[j + 1] == "/":
                e = text.find("\n", j)
                j = n if e == -1 else e
                continue
            if ch == "/" and j + 1 < n and text[j + 1] == "*":
                e = text.find("*/", j + 2)
                j = n if e == -1 else e + 2
                continue
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0:
                    return j + 1
            j += 1
        return n

    def skip_template(i: int) -> int:
        j = i + 1
        while j < n:
            ch = text[j]
            if ch == "\\":
                j += 2
                continue
            if ch == "`":
                return j + 1
            if ch == "$" and j + 1 < n and text[j + 1] == "{":
                j = skip_expr(j + 2)
                continue
            j += 1
        return n

    def skip_regex(i: int):
        j = i + 1
        in_class = False
        while j < n:
            ch = text[j]
            if ch == "\\":
                j += 2
                continue
            if ch == "\n":
                return None
            if in_class:
                if ch == "]":
                    in_class = False
            elif ch == "[":
                in_class = True
            elif ch == "/":
                if j == i + 1:
                    return None
                j += 1
                while j < n and text[j].isalpha():
                    j += 1
                return j
            j += 1
        return None

    i = 0
    last_sig = ""
    last_word = ""
    while i < n:
        c = text[i]
        if c == "/" and i + 1 < n and text[i + 1] == "/":
            e = text.find("\n", i)
            e = n if e == -1 else e
            blank(i, e)
            i = e
            continue
        if c == "/" and i + 1 < n and text[i + 1] == "*":
            e = text.find("*/", i + 2)
            e = n if e == -1 else e + 2
            blank(i, e)
            i = e
            continue
        if c in "\"'":
            e = skip_string(i, c)
            if e is None:
                i += 1
                continue
            lits[i] = (e, c)
            blank(i + 1, e - 1)
            i = e
            last_sig, last_word = "L", ""
            continue
        if c == "`":
            e = skip_template(i)
            lits[i] = (e, c)
            blank(i + 1, e - 1)
            i = e
            last_sig, last_word = "L", ""
            continue
        if c == "/":
            is_re = last_sig == "" or last_sig in REGEX_PREV_CHARS or last_word in REGEX_PREV_WORDS
            if jsx and (last_sig == "<" or (i + 1 < n and text[i + 1] == ">")):
                is_re = False
            if is_re:
                e = skip_regex(i)
                if e is not None:
                    lits[i] = (e, "/")
                    blank(i + 1, e)
                    i = e
                    last_sig, last_word = "L", ""
                    continue
            last_sig, last_word = "/", ""
            i += 1
            continue
        if c.isspace():
            i += 1
            continue
        if c.isalnum() or c in "_$":
            j = i
            while j < n and (text[j].isalnum() or text[j] in "_$"):
                j += 1
            last_word = text[i:j]
            last_sig = "w"
            i = j
            continue
        last_sig, last_word = c, ""
        i += 1
    return "".join(out), lits


def mask_java(text: str):
    """Same contract as mask_js for Java: comments, strings, text blocks and char literals."""
    n = len(text)
    out = list(text)
    lits: dict[int, tuple[int, str]] = {}

    def blank(a: int, b: int) -> None:
        for k in range(a, min(b, n)):
            if out[k] != "\n":
                out[k] = " "

    i = 0
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            e = text.find("\n", i)
            e = n if e == -1 else e
            blank(i, e)
            i = e
            continue
        if text.startswith("/*", i):
            e = text.find("*/", i + 2)
            e = n if e == -1 else e + 2
            blank(i, e)
            i = e
            continue
        if text.startswith('"""', i):
            j = i + 3
            while j < n and not text.startswith('"""', j):
                j += 2 if text[j] == "\\" else 1
            e = min(n, j + 3)
            lits[i] = (e, '"""')
            blank(i + 3, e - 3)
            i = e
            continue
        if c in "\"'":
            j = i + 1
            while j < n and text[j] != c and text[j] != "\n":
                j += 2 if text[j] == "\\" else 1
            e = min(n, j + 1)
            lits[i] = (e, c)
            blank(i + 1, e - 1)
            i = e
            continue
        i += 1
    return "".join(out), lits


def unescape(raw: str) -> str:
    return re.sub(r"\\(.)", lambda m: {"n": "\n", "t": "\t"}.get(m.group(1), m.group(1)), raw)


class Src:
    """A loaded source file with its masked twin, literal table and line index."""

    def __init__(self, ref: Path, relpath: str, lang: str = "js", jsx: bool = False):
        self.rel = relpath
        self.path = ref / relpath
        self.text = self.path.read_text(encoding="utf-8", errors="replace")
        if lang == "java":
            self.masked, self.lits = mask_java(self.text)
        elif lang == "js":
            self.masked, self.lits = mask_js(self.text, jsx=jsx)
        else:
            self.masked, self.lits = self.text, {}
        self.line_starts = [0] + [m.end() for m in re.finditer(r"\n", self.text)]

    def line(self, idx: int) -> int:
        return bisect.bisect_right(self.line_starts, idx)

    def lit_at(self, idx: int):
        """(value, end, delim) for a literal whose opening delimiter is at idx, else None."""
        if idx not in self.lits:
            return None
        end, delim = self.lits[idx]
        dl = len(delim)
        raw = self.text[idx + dl:end - dl] if end - idx >= 2 * dl else ""
        if delim == "/":
            raw = self.text[idx:end]
            return raw, end, delim
        if delim == "`":
            return raw, end, delim
        return unescape(raw), end, delim

    def lit_after(self, idx: int):
        """Literal starting at the first non-space char at/after idx."""
        j = idx
        while j < len(self.masked) and self.masked[j] in " \t\r\n":
            j += 1
        return self.lit_at(j)

    def literals_in(self, a: int, b: int):
        for start in sorted(k for k in self.lits if a <= k < b):
            v = self.lit_at(start)
            if v:
                yield start, v[0], v[1], v[2]


def match_close(masked: str, i: int) -> int:
    """Index of the bracket closing the one at i (same kind), or len-1 if unbalanced."""
    pairs = {"(": ")", "[": "]", "{": "}"}
    o = masked[i]
    c = pairs[o]
    depth = 0
    for j in range(i, len(masked)):
        ch = masked[j]
        if ch == o:
            depth += 1
        elif ch == c:
            depth -= 1
            if depth == 0:
                return j
    return len(masked) - 1


def split_top(masked: str, a: int, b: int, sep: str = ","):
    """Split masked[a:b] at depth-0 separators; yields (start, end) spans."""
    depth = 0
    start = a
    for j in range(a, b):
        ch = masked[j]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth -= 1
        elif ch == sep and depth == 0:
            yield start, j
            start = j + 1
    yield start, b


def str_expr(s: Src, a: int, b: int):
    """Value of a string expression in [a,b): one literal, or literals joined with `+`."""
    parts = []
    pos = a
    for start, val, end, delim in s.literals_in(a, b):
        between = s.masked[pos:start]
        if between.strip() not in ("", "+"):
            return None
        parts.append(val)
        pos = end
    if not parts or s.masked[pos:b].strip() not in ("",):
        return None
    return "".join(parts)


def object_props(s: Src, open_idx: int, close_idx: int) -> dict:
    """Top-level properties of an object literal {open..close}: name -> dict(value, literal, pos)."""
    props: dict = {}
    for a, b in split_top(s.masked, open_idx + 1, close_idx):
        seg = s.masked[a:b]
        if not seg.strip():
            continue
        lead = len(seg) - len(seg.lstrip())
        p = a + lead
        if s.masked.startswith("...", p):
            props.setdefault("...", []).append(s.text[p + 3:b].strip())
            continue
        m = re.match(r"(\w+|'\s*'|\"\s*\")\s*(\??):", s.masked[p:b])
        if m:
            key = m.group(1)
            if key[0] in "'\"":
                lv = s.lit_at(p)
                key = lv[0] if lv else key
            vstart = p + m.end()
            val = str_expr(s, vstart, b)
            props[key] = {
                "value": val if val is not None else s.text[vstart:b].strip(),
                "literal": val is not None,
                "pos": p,
            }
            continue
        m = re.match(r"(\w+)\s*$", s.masked[p:b])
        if m:  # shorthand
            props[m.group(1)] = {"value": m.group(1), "literal": False, "pos": p}
            continue
        m = re.match(r"(?:async\s+)?(\w+)\s*\(", s.masked[p:b])
        if m:  # method
            props[m.group(1)] = {"value": "<method>", "literal": False, "pos": p}
    return props


def enclosing_open(masked: str, idx: int, ch: str = "{") -> int:
    """Index of the innermost unclosed `ch` bracket before idx, or -1."""
    close = {"{": "}", "(": ")", "[": "]"}[ch]
    depth = 0
    for j in range(idx - 1, -1, -1):
        c = masked[j]
        if c == close:
            depth += 1
        elif c == ch:
            if depth == 0:
                return j
            depth -= 1
    return -1


def function_spans(s: Src) -> dict:
    """Top-level `function Name(...) { ... }` spans: name -> (body_open, body_close)."""
    spans = {}
    for m in re.finditer(r"\bfunction\s+(\w+)\s*(?:<[^>]*>)?\s*\(", s.masked):
        pclose = match_close(s.masked, m.end() - 1)
        brace = s.masked.find("{", pclose)
        if brace == -1:
            continue
        spans.setdefault(m.group(1), (brace, match_close(s.masked, brace)))
    return spans


def resolve_module(base_file: Path, spec: str, alias_root: Path | None = None) -> Path | None:
    if spec.startswith("@/") and alias_root is not None:
        base = alias_root / spec[2:]
    elif spec.startswith("."):
        base = (base_file.parent / spec).resolve()
    else:
        return None
    cands = []
    stem = str(base)
    if stem.endswith(".js"):
        cands += [Path(stem[:-3] + ".ts"), Path(stem[:-3] + ".tsx")]
    cands += [Path(stem + ext) for ext in (".ts", ".tsx", ".js", ".mjs")]
    cands += [base / f"index{ext}" for ext in (".ts", ".tsx", ".js")]
    cands.append(base)
    for c in cands:
        if c.is_file():
            return c
    return None


def relpath(ref: Path, p: Path) -> str:
    return os.path.relpath(p.resolve(), ref.resolve()).replace(os.sep, "/")


def files_under(ref: Path, rel: str, exts: tuple, skip_tests: bool = True) -> list[str]:
    root = ref / rel
    found = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if d not in ("node_modules", "dist", "__snapshots__"))
        for fn in sorted(filenames):
            if not fn.endswith(exts):
                continue
            if skip_tests and re.search(r"\.(test|spec)\.[cm]?[jt]sx?$", fn):
                continue
            found.append(relpath(ref, Path(dirpath) / fn))
    return sorted(found)


def trunc(s: str | None, n: int) -> str | None:
    if s is None:
        return None
    s = re.sub(r"\s+", " ", s).strip()
    return s if len(s) <= n else s[: n - 1] + "…"


# --------------------------------------------------------------------------------------------
# 1. ui-routes
# --------------------------------------------------------------------------------------------

ROUTE_WRAPPERS = {
    "AdminPageRoute", "ProtectedRoute", "RequirePermission", "RequireUserManagementAccess",
    "React.Suspense", "Suspense", "TenantProvider",
}


def ui_imports(s: Src, ref: Path) -> dict:
    """Component name -> {spec, file, export, loading} for App.tsx's eager and lazy imports."""
    alias = ref / UI_SRC
    out = {}
    for m in re.finditer(r"\bconst\s+(\w+)\s*=\s*React\.lazy\(", s.masked):
        close = match_close(s.masked, m.end() - 1)
        seg = s.text[m.end() - 1:close + 1]
        mm = re.search(r"import\(\s*['\"]([^'\"]+)['\"]\s*\)", seg)
        ex = re.search(r"default:\s*\w+\.(\w+)", seg)
        if mm:
            f = resolve_module(s.path, mm.group(1), alias)
            out[m.group(1)] = {
                "spec": mm.group(1),
                "file": relpath(ref, f) if f else None,
                "export": ex.group(1) if ex else "default",
                "loading": "lazy",
            }
    for m in re.finditer(r"^import\s+\{([^}]*)\}\s+from\s+['\"]([^'\"]+)['\"]", s.text, re.M):
        spec = m.group(2)
        f = resolve_module(s.path, spec, alias)
        for name in m.group(1).split(","):
            name = name.strip()
            if not name or name.startswith("type "):
                continue
            local = name.split(" as ")[-1].strip()
            out.setdefault(local, {
                "spec": spec,
                "file": relpath(ref, f) if f else None,
                "export": name.split(" as ")[0].strip(),
                "loading": "eager",
            })
    return out


def join_route(base: str, seg: str) -> str:
    if seg.startswith("/"):
        return seg
    if not seg:
        return base or "/"
    return (base.rstrip("/") + "/" + seg) if base else "/" + seg


def resolve_rel(base: str, to: str) -> str:
    if to.startswith("/") or to.startswith("$"):
        return to
    parts = [p for p in base.split("/") if p]
    for p in to.split("/"):
        if p == "..":
            parts = parts[:-1]
        elif p and p != ".":
            parts.append(p)
    return "/" + "/".join(parts)


def extract_ui_routes(ref: Path):
    rel = f"{UI_SRC}/App.tsx"
    s = Src(ref, rel, jsx=True)
    imports = ui_imports(s, ref)
    funcs = function_spans(s)
    m_ = s.masked

    # local redirect helpers: function X() { ... <Navigate to={`...`} ... }
    local_redirects = {}
    for fname, (a, b) in funcs.items():
        nav = re.search(r"<Navigate\b[^>]*?\bto=", m_[a:b])
        if nav:
            p = a + nav.end()
            if m_[p] == "{":
                lv = s.lit_after(p + 1)
            else:
                lv = s.lit_at(p)
            if lv:
                local_redirects[fname] = lv[0]

    def owner(idx: int) -> str | None:
        best = None
        for fname, (a, b) in funcs.items():
            if a <= idx <= b and (best is None or a > funcs[best][0]):
                best = fname
        return best

    def attr(tag_a: int, tag_b: int, name: str):
        """Depth-0 attribute in a JSX opening tag: ('lit', value) | ('expr', (open, close)) | ('bare', True)."""
        depth = 0
        j = tag_a
        while j < tag_b:
            ch = m_[j]
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
            elif depth == 0 and m_.startswith(name, j) and not (m_[j - 1].isalnum() or m_[j - 1] in "_-"):
                k = j + len(name)
                if k < tag_b and (m_[k].isalnum() or m_[k] in "_-"):
                    j += 1
                    continue
                if m_[k] == "=":
                    if m_[k + 1] == "{":
                        return ("expr", (k + 1, match_close(m_, k + 1)))
                    lv = s.lit_at(k + 1)
                    return ("lit", lv[0] if lv else None)
                return ("bare", True)
            j += 1
        return None

    tokens = sorted(
        [(m.start(), "open", m.end()) for m in re.finditer(r"<Route\b", m_)]
        + [(m.start(), "close", m.end()) for m in re.finditer(r"</Route\s*>", m_)]
    )
    stack: list[dict] = []
    routes = []
    for pos, kind, end in tokens:
        if kind == "close":
            if stack:
                stack.pop()
            continue
        depth = 0
        j = end
        self_closing = False
        while j < len(m_):
            ch = m_[j]
            if ch == "{":
                depth += 1
            elif ch == "}":
                depth -= 1
            elif depth == 0 and ch == "/" and m_[j + 1] == ">":
                self_closing = True
                j += 2
                break
            elif depth == 0 and ch == ">":
                j += 1
                break
            j += 1
        tag_a, tag_b = end, j
        path_attr = attr(tag_a, tag_b, "path")
        seg = path_attr[1] if path_attr and path_attr[0] == "lit" else None
        is_index = bool(attr(tag_a, tag_b, "index"))
        el = attr(tag_a, tag_b, "element")
        fn = owner(pos)
        parent = stack[-1] if stack else None

        comps, permission, redirect_to = [], None, None
        if el and el[0] == "expr":
            ea, eb = el[1]
            # tags inside a `fallback={...}` (Suspense loader) are not the routed page
            skip = []
            for fm in re.finditer(r"\bfallback=\{", m_[ea:eb]):
                fo = ea + fm.end() - 1
                skip.append((fo, match_close(m_, fo)))
            for tm in re.finditer(r"<([A-Z][\w.]*)", m_[ea:eb]):
                if any(a <= ea + tm.start() <= b for a, b in skip):
                    continue
                comps.append(tm.group(1))
            pm = re.search(r"<RequirePermission\b[^>]*?\bpermission=", m_[ea:eb])
            if pm:
                lv = s.lit_at(ea + pm.end())
                permission = lv[0] if lv else None
            nm = re.search(r"<Navigate\b[^>]*?\bto=", m_[ea:eb])
            if nm:
                lv = s.lit_at(ea + nm.end())
                redirect_to = lv[0] if lv else None
        page = next((c for c in comps if c not in ROUTE_WRAPPERS), None)
        wrappers = sorted({c for c in comps if c in ROUTE_WRAPPERS and c not in ("React.Suspense", "Suspense")})

        scope = "tenant" if fn == "TenantRoutes" else "root"
        if parent is not None:
            base = parent["path"]
        else:
            base = "/:tenantSlug" if scope == "tenant" else ""
        if scope == "root":
            full = seg if seg is not None else "/"
        elif is_index:
            full = base
        else:
            full = join_route(base, seg or "")
        if page and page in local_redirects:
            redirect_to = local_redirects[page]
        redirect_full = None
        if redirect_to is not None:
            redirect_full = resolve_rel(base if scope == "tenant" else "/", redirect_to)

        if parent is not None:
            inherited_perm = parent.get("permission")
            inherited_wrappers = set(parent.get("wrappers", []))
        else:
            inherited_perm, inherited_wrappers = None, set()
        eff_wrappers = sorted(set(wrappers) | inherited_wrappers)

        # area
        segs = [p for p in full.split("/") if p and p != ":tenantSlug"]
        first = segs[0] if segs else ""
        mount = scope == "root" and page in ("TenantProvider", "TenantScopedApp", None) or (
            scope == "root" and "TenantProvider" in comps
        )
        if scope == "root":
            area = "shell"
        elif first == "app":
            area = "app"
        elif "AdminPageRoute" in eff_wrappers or (permission or inherited_perm):
            area = "setup"  # admin layout, or a permission-gated full-screen admin tool
        elif first in ("login", "unauthorized"):
            area = "public"
        elif first == "auth":
            area = "auth"
        elif redirect_full and first and not full.endswith("/*"):
            area = "setup"  # legacy setup paths redirecting into the monitoring hub
        elif not first:
            area = "app"  # tenant root redirects to the end-user app
        else:
            area = "public"

        comp_name = page
        if scope == "root" and "TenantProvider" in comps:
            comp_name = next((c for c in comps if c not in ROUTE_WRAPPERS), "TenantScopedApp")
        imp = imports.get(comp_name or "", None)
        if comp_name and not imp and comp_name in funcs:
            imp = {"spec": None, "file": rel, "export": comp_name, "loading": "local"}
        if comp_name and not imp and comp_name in ("Navigate", "Outlet"):
            imp = {"spec": "react-router-dom", "file": None, "export": comp_name, "loading": "library"}

        rid = f"ui-route:{full}" + (" [mount]" if scope == "root" and "TenantProvider" in comps else "") + (
            " [index]" if is_index else "")
        if scope == "root" and "TenantProvider" in comps:
            area = "shell"
        item = {
            "id": rid,
            "file": rel,
            "line": s.line(pos),
            "path": full,
            "segment": seg,
            "index": is_index,
            "parentPath": parent["path"] if parent else None,
            "area": area,
            "routerScope": scope,
            "component": comp_name,
            "componentFile": imp["file"] if imp else None,
            "componentExport": imp["export"] if imp else None,
            "loading": imp["loading"] if imp else None,
            "redirectTo": redirect_full,
            "permission": permission or inherited_perm,
            "wrappers": eff_wrappers,
            "adminLayout": "AdminPageRoute" in eff_wrappers,
            "authRequired": bool({"AdminPageRoute", "ProtectedRoute"} & set(eff_wrappers)),
            "hasChildren": not self_closing,
        }
        routes.append(item)
        if not self_closing:
            stack.append({"path": full, "permission": permission or inherited_perm, "wrappers": eff_wrappers})
    # disambiguate any duplicate ids deterministically (by line)
    seen: dict = {}
    for r in sorted(routes, key=lambda r: r["line"]):
        if r["id"] in seen:
            seen[r["id"]] += 1
            r["id"] = f'{r["id"]}#{seen[r["id"]]}'
        else:
            seen[r["id"]] = 1
    return routes


# --------------------------------------------------------------------------------------------
# 2. ui-setup-entries
# --------------------------------------------------------------------------------------------

def load_en(ref: Path) -> dict:
    p = ref / UI_SRC / "i18n/translations/en.json"
    return json.loads(p.read_text(encoding="utf-8")) if p.is_file() else {}


def i18n_get(d: dict, key: str):
    cur = d
    for part in key.split("."):
        if not isinstance(cur, dict) or part not in cur:
            return None
        cur = cur[part]
    return cur if isinstance(cur, str) else None


def array_objects(s: Src, a: int, b: int):
    """Depth-0 `{...}` objects inside an array span (a = '[' index)."""
    for sa, sb in split_top(s.masked, a + 1, b):
        seg = s.masked[sa:sb]
        k = seg.find("{")
        if k != -1 and not seg[:k].strip():
            o = sa + k
            yield o, match_close(s.masked, o)


def extract_ui_setup_entries(ref: Path, routes: list):
    rel = f"{UI_SRC}/pages/SetupHomePage/SetupHomePage.tsx"
    s = Src(ref, rel, jsx=True)
    en = load_en(ref)
    m = re.search(r"\bconst\s+CATEGORIES\b[^=]*=\s*\[", s.masked)
    if not m:
        return []
    arr = m.end() - 1
    arr_close = match_close(s.masked, arr)
    group_of = {}
    gm = re.search(r"\bconst\s+GROUP_OF\b[^=]*=\s*\{", s.masked)
    if gm:
        go = gm.end() - 1
        for k, v in object_props(s, go, match_close(s.masked, go)).items():
            group_of[k] = v["value"]
    route_paths = {r["path"] for r in routes}
    items = []
    for co, cc in array_objects(s, arr, arr_close):
        cprops = object_props(s, co, cc)
        ckey = cprops.get("key", {}).get("value")
        title_key = cprops.get("titleKey", {}).get("value")
        im = re.search(r"\bitems\s*:\s*\[", s.masked[co:cc])
        if not im:
            continue
        ia = co + im.end() - 1
        for io, ic in array_objects(s, ia, match_close(s.masked, ia)):
            p = object_props(s, io, ic)
            path = p.get("path", {}).get("value")
            full = "/:tenantSlug" + path if path else None
            items.append({
                "id": f"ui-setup-entry:{ckey}:{path}",
                "file": rel,
                "line": s.line(io),
                "category": ckey,
                "categoryLabel": i18n_get(en, title_key) if title_key else None,
                "group": group_of.get(ckey),
                "label": p.get("name", {}).get("value"),
                "targetPath": path,
                "fullPath": full,
                "description": p.get("description", {}).get("value"),
                "permission": p.get("permission", {}).get("value"),
                "icon": p.get("icon", {}).get("value"),
                "routeFound": full in route_paths,
            })
    return items


# --------------------------------------------------------------------------------------------
# 3. ui-registries
# --------------------------------------------------------------------------------------------

def reg_item(registry, key, file, line, **extra):
    d = {"id": f"ui-registry:{registry}:{key}", "registry": registry, "key": key, "file": file, "line": line}
    d.update(extra)
    return d


def extract_ui_registries(ref: Path):
    items = []

    # 3a. page-builder widgets: generated catalogue + where each type is declared in the UI
    builtins_dir = f"{UI_SRC}/pages/PageBuilderPage/widgets/builtins"
    declared = {}
    for rel in files_under(ref, builtins_dir, (".ts", ".tsx")):
        s = Src(ref, rel, jsx=True)
        for m in re.finditer(r"\btype\s*:\s*(?=['\"])", s.masked):
            lv = s.lit_at(m.end())
            if not lv:
                continue
            o = enclosing_open(s.masked, m.start())
            if o == -1:
                continue
            props = object_props(s, o, match_close(s.masked, o))
            if "label" in props and ("category" in props or "Render" in props or "..." in props):
                declared.setdefault(lv[0], (rel, s.line(m.start()), props.get("label", {}).get("value")))
        for m in re.finditer(r"\binputDescriptor\(\s*(?=['\"])", s.masked):
            lv = s.lit_at(m.end())
            if lv:
                lab = s.lit_after(lv[1] + 1) if s.masked[lv[1]:lv[1] + 3].strip().startswith(",") else None
                declared.setdefault(lv[0], (rel, s.line(m.start()), lab[0] if lab else None))
    cat_rel = "kelta-worker/src/main/resources/page-widgets.json"
    cat_path = ref / cat_rel
    catalogue = json.loads(cat_path.read_text(encoding="utf-8")).get("widgets", []) if cat_path.is_file() else []
    seen = set()
    for w in catalogue:
        t = w.get("type")
        seen.add(t)
        d = declared.get(t)
        items.append(reg_item(
            "page-widgets", t, cat_rel, None,
            label=w.get("label"), category=w.get("category"),
            acceptsChildren=w.get("acceptsChildren"),
            propKeys=sorted(p.get("key") for p in w.get("propSchema", []) if p.get("key")),
            source=w.get("source"), inCatalogue=True,
            declaredIn=f"{d[0]}:{d[1]}" if d else None,
        ))
    for t, (rel, line, label) in sorted(declared.items()):
        if t not in seen:
            items.append(reg_item("page-widgets", t, rel, line, label=label, inCatalogue=False,
                                  declaredIn=f"{rel}:{line}"))

    # 3b. FieldControl per field type
    rel = f"{UI_SRC}/components/fieldControl/controls.tsx"
    if (ref / rel).is_file():
        s = Src(ref, rel, jsx=True)
        m = re.search(r"\bexport\s+const\s+CONTROLS\b[^=]*=\s*\{", s.masked)
        if m:
            o = m.end() - 1
            for k, v in object_props(s, o, match_close(s.masked, o)).items():
                if k == "...":
                    continue
                items.append(reg_item("field-controls", k, rel, s.line(v["pos"]), control=trunc(v["value"], 120)))

    # 3c. record rail blocks (RailBlockDto union) + editor labels
    rel = f"{UI_SRC}/hooks/usePageLayout.ts"
    labels = {}
    lrel = f"{UI_SRC}/pages/PageLayoutsPage/components/RailBlocksEditor.tsx"
    if (ref / lrel).is_file():
        ls_ = Src(ref, lrel, jsx=True)
        lm = re.search(r"\bconst\s+KIND_LABELS\b[^=]*=\s*\{", ls_.masked)
        if lm:
            o = lm.end() - 1
            labels = {k: v["value"] for k, v in object_props(ls_, o, match_close(ls_.masked, o)).items()}
    if (ref / rel).is_file():
        s = Src(ref, rel)
        m = re.search(r"\bexport\s+type\s+RailBlockDto\s*=", s.masked)
        if m:
            end = s.masked.find("\nexport ", m.end())
            end = len(s.masked) if end == -1 else end
            for km in re.finditer(r"\bkind\s*:\s*(?=')", s.masked[m.end():end]):
                lv = s.lit_at(m.end() + km.end())
                if lv:
                    items.append(reg_item("record-rail-blocks", lv[0], rel, s.line(m.end() + km.start()),
                                          label=labels.get(lv[0])))

    # 3d. dashboard widget (component) types rendered by the end-user dashboard view
    rel = f"{UI_SRC}/pages/app/DashboardViewPage/DashboardViewPage.tsx"
    if (ref / rel).is_file():
        s = Src(ref, rel, jsx=True)
        m = re.search(r"switch\s*\(\s*component\.componentType\s*\)\s*\{", s.masked)
        if m:
            o = m.end() - 1
            body = s.masked[o:match_close(s.masked, o)]
            for cm in re.finditer(r"\bcase\s+(?=')", body):
                lv = s.lit_at(o + cm.end())
                if lv:
                    items.append(reg_item("dashboard-widget-types", lv[0], rel, s.line(o + cm.start())))

    # 3e. flow designer: state-type property forms, task param forms, task resources, canvas nodes
    fd = f"{UI_SRC}/pages/FlowDesignerPage"
    rel = f"{fd}/components/PropertiesPanel.tsx"
    if (ref / rel).is_file():
        s = Src(ref, rel, jsx=True)
        m = re.search(r"switch\s*\(\s*stateType\s*\)\s*\{", s.masked)
        if m:
            o = m.end() - 1
            c = match_close(s.masked, o)
            cases = [(o + cm.start(), o + cm.end()) for cm in re.finditer(r"\bcase\s+(?=')", s.masked[o:c])]
            for idx, (cs, ce) in enumerate(cases):
                lv = s.lit_at(ce)
                nxt = cases[idx + 1][0] if idx + 1 < len(cases) else c
                comp = re.search(r"<([A-Z]\w*)", s.masked[ce:nxt])
                if lv:
                    items.append(reg_item("flow-state-properties", lv[0], rel, s.line(cs),
                                          component=comp.group(1) if comp else None))
    rel = f"{fd}/components/properties/TaskProperties.tsx"
    params_forms = {}
    if (ref / rel).is_file():
        s = Src(ref, rel, jsx=True)
        for m in re.finditer(r"\bresource\s*===\s*(?=')", s.masked):
            lv = s.lit_at(m.end())
            if not lv:
                continue
            comp = re.match(r"\s*&&\s*\(\s*<([A-Z]\w*)", s.masked[lv[1]:])
            if comp:
                params_forms[lv[0]] = comp.group(1)
                items.append(reg_item("flow-task-params", lv[0], rel, s.line(m.start()), component=comp.group(1)))
        mm = re.search(r"\bselectedModuleAction\s*&&\s*\(\s*<([A-Z]\w*)", s.masked)
        if mm:
            items.append(reg_item("flow-task-params", "module-action:*", rel, s.line(mm.start()),
                                  component=mm.group(1),
                                  note="any ACTIVE module action; form built from its configSchema"))
    rel = f"{fd}/types.ts"
    if (ref / rel).is_file():
        s = Src(ref, rel)
        m = re.search(r"\bexport\s+const\s+RESOURCE_GROUPS\b[^=]*=\s*\[", s.masked)
        if m:
            arr = m.end() - 1
            for go, gc in array_objects(s, arr, match_close(s.masked, arr)):
                gp = object_props(s, go, gc)
                om = re.search(r"\boptions\s*:\s*\[", s.masked[go:gc])
                if not om:
                    continue
                oa = go + om.end() - 1
                for oo, oc in array_objects(s, oa, match_close(s.masked, oa)):
                    op = object_props(s, oo, oc)
                    v = op.get("value", {}).get("value")
                    items.append(reg_item("flow-task-resources", v, rel, s.line(oo),
                                          label=op.get("label", {}).get("value"),
                                          group=gp.get("label", {}).get("value"),
                                          paramsForm=params_forms.get(v)))
    rel = f"{fd}/components/FlowCanvas.tsx"
    if (ref / rel).is_file():
        s = Src(ref, rel, jsx=True)
        m = re.search(r"\bconst\s+NODE_TYPES\b[^=]*=\s*\{", s.masked)
        if m:
            o = m.end() - 1
            for k, v in object_props(s, o, match_close(s.masked, o)).items():
                items.append(reg_item("flow-canvas-node-types", k, rel, s.line(v["pos"]), component=v["value"]))

    # 3f. open (plugin) extension points — the registries themselves, not their members
    for rel, pattern in (
        (f"{UI_SRC}/services/componentRegistry.ts", r"^\s+(register\w+)\s*\("),
        (f"{UI_SRC}/components/fieldControl/registry.tsx", r"\bexport\s+function\s+(register\w+)\s*\("),
        (f"{UI_SRC}/pages/PageBuilderPage/widgets/registry.tsx", r"^\s+(register)\s*\(\s*descriptor"),
    ):
        if not (ref / rel).is_file():
            continue
        s = Src(ref, rel, jsx=True)
        for m in re.finditer(pattern, s.masked, re.M):
            owner_name = Path(rel).stem if Path(rel).stem != "registry" else Path(rel).parent.name
            key = f"{owner_name}.{m.group(1)}"
            items.append(reg_item("plugin-extension-points", key, rel, s.line(m.start(1))))

    # 3g. shell overlays / chrome: components rendered by the shells' final return
    for rel, fname in (
        (f"{UI_SRC}/shells/EndUserShell/EndUserShell.tsx", "EndUserShell"),
        (f"{UI_SRC}/App.tsx", "TenantScopedApp"),
        (f"{UI_SRC}/App.tsx", "AdminLayout"),
    ):
        if not (ref / rel).is_file():
            continue
        s = Src(ref, rel, jsx=True)
        span = function_spans(s).get(fname)
        if not span:
            continue
        a, b = span
        ret = s.masked.rfind("return (", a, b)
        if ret == -1:
            continue
        rc = match_close(s.masked, ret + len("return "))
        seen_tags = set()
        for tm in re.finditer(r"<([A-Z][\w.]*)", s.masked[ret:rc]):
            tag = tm.group(1)
            if tag in seen_tags:
                continue
            seen_tags.add(tag)
            role = ("provider" if tag.endswith("Provider") else
                    "outlet" if tag in ("Outlet", "TenantRoutes") else "chrome")
            items.append(reg_item("shell-overlays", f"{fname}/{tag}", rel, s.line(ret + tm.start()),
                                  shell=fname, component=tag, role=role))

    # 3h. end-user header items (TopNavBar): custom components, labelled buttons, test ids
    rel = f"{UI_SRC}/shells/EndUserShell/TopNavBar.tsx"
    if (ref / rel).is_file():
        s = Src(ref, rel, jsx=True)
        custom = set()
        for im in re.finditer(r"^import\s+\{([^}]*)\}\s+from\s+'([^']+)'", s.text, re.M):
            spec = im.group(2)
            if spec.startswith(".") or (spec.startswith("@/components/") and not spec.startswith("@/components/ui")):
                custom |= {n.strip().split(" as ")[-1] for n in im.group(1).split(",") if n.strip()}
        span = function_spans(s).get("TopNavBar")
        if span:
            a, b = span
            for tm in re.finditer(r"<([A-Z]\w*)\b", s.masked[a:b]):
                if tm.group(1) in custom:
                    items.append(reg_item("header-items", tm.group(1), rel, s.line(a + tm.start()),
                                          kind="component"))
            for am in re.finditer(r"\baria-label=(?=['\"])", s.masked[a:b]):
                lv = s.lit_at(a + am.end())
                if lv:
                    items.append(reg_item("header-items", f"button:{lv[0]}", rel, s.line(a + am.start()),
                                          kind="labelled-control"))
            for dm in re.finditer(r"\bdata-testid=\{?(?=['\"`])", s.masked[a:b]):
                lv = s.lit_at(a + dm.end())
                if lv:
                    items.append(reg_item("header-items", f"testid:{lv[0]}", rel, s.line(a + dm.start()),
                                          kind="testid", dynamic="${" in lv[0]))
    # dedupe ids (first occurrence wins)
    out, seen_ids = [], set()
    for it in items:
        if it["id"] in seen_ids:
            continue
        seen_ids.add(it["id"])
        out.append(it)
    return out


# --------------------------------------------------------------------------------------------
# 4. ui-nav-grammar
# --------------------------------------------------------------------------------------------

def preceding_doc(s: Src, idx: int) -> str | None:
    """`/** ... */` or `//` comment block directly above the line containing idx."""
    line_start = s.text.rfind("\n", 0, idx) + 1
    before = s.text[:line_start].rstrip()
    m = re.search(r"/\*\*?((?:(?!\*/).)*)\*/$", before, re.S)
    if m and before.endswith("*/"):
        body = re.sub(r"^\s*\*\s?", "", m.group(1), flags=re.M)
        return trunc(body, 300)
    lines = []
    for ln in reversed(before.split("\n")):
        if ln.strip().startswith("//"):
            lines.append(ln.strip()[2:].strip())
        else:
            break
    return trunc(" ".join(reversed(lines)), 300) if lines else None


def extract_ui_nav_grammar(ref: Path):
    rel = f"{UI_SRC}/shells/EndUserShell/navTabs.ts"
    if not (ref / rel).is_file():
        return []
    s = Src(ref, rel)
    fn = re.search(r"\bexport\s+function\s+menuItemToTab\b", s.masked)
    fstart = fn.start() if fn else 0
    fspan = function_spans(s).get("menuItemToTab", (0, len(s.masked)))
    items = []

    def kind_after(pos: int):
        km = re.search(r"\bkind\s*:\s*(?=')", s.masked[pos:fspan[1]])
        if not km:
            return None
        lv = s.lit_at(pos + km.end())
        return lv[0] if lv else None

    # group headers
    gm = re.search(r"item\.children\s*&&\s*item\.children\.length\s*>\s*0", s.masked[fspan[0]:fspan[1]])
    if gm:
        p = fspan[0] + gm.start()
        items.append({
            "id": "ui-nav-grammar:group", "file": rel, "line": s.line(p), "kind": kind_after(p) or "group",
            "pattern": "<menu item with non-empty children>", "regex": None,
            "description": "Group header (dropdown); own path ignored; one level deep; dropped if no child maps.",
        })
    for sm in re.finditer(r"\bpath\.startsWith\(\s*(?=')", s.masked[fspan[0]:fspan[1]]):
        p = fspan[0] + sm.start()
        lv = s.lit_at(fspan[0] + sm.end())
        if not lv:
            continue
        k = kind_after(p)
        items.append({
            "id": f"ui-nav-grammar:{k}", "file": rel, "line": s.line(p), "kind": k,
            "pattern": f"{lv[0]}<{'collection' if k == 'collection' else 'segment'}>[?query]",
            "regex": None, "prefix": lv[0],
            "description": preceding_doc(s, s.masked.find("export function parseResourcePath")) if k == "collection" else None,
        })
    for cm in re.finditer(r"\bconst\s+(\w+_RE)\s*=\s*(?=/)", s.masked):
        name = cm.group(1)
        lv = s.lit_at(cm.end())
        use = re.search(rf"\b{name}\.(exec|test)\(", s.masked[fstart:])
        k = kind_after(fstart + use.start()) if use else None
        rx = lv[0] if lv else None
        body = re.sub(r"^/|/[a-z]*$", "", rx) if rx else None
        pattern = None
        if body:
            pattern = body.replace("([^/]+)", "<id>").replace("^\\/(?:app\\/)?", "[/app]/")
            pattern = pattern.replace("\\/?$", "[/]").replace("\\/", "/").lstrip("^").rstrip("$")
        doc = preceding_doc(s, cm.start())
        if doc is None and items and items[-1].get("constant") and items[-1]["line"] == s.line(cm.start()) - 1:
            doc = items[-1]["description"]
        items.append({
            "id": f"ui-nav-grammar:{k or name}", "file": rel, "line": s.line(cm.start()), "kind": k,
            "pattern": pattern, "regex": body, "constant": name, "description": doc,
        })
    return items


# --------------------------------------------------------------------------------------------
# 5. i18n
# --------------------------------------------------------------------------------------------

def leaf_keys(d, prefix=""):
    out = set()
    for k, v in d.items():
        key = f"{prefix}.{k}" if prefix else k
        if isinstance(v, dict):
            out |= leaf_keys(v, key)
        else:
            out.add(key)
    return out


def extract_i18n(ref: Path):
    tdir = f"{UI_SRC}/i18n/translations"
    root = ref / tdir
    if not root.is_dir():
        return []
    registered = set()
    ctx = ref / UI_SRC / "context/I18nContext.tsx"
    if ctx.is_file():
        registered = set(re.findall(r"i18n/translations/(\w+)\.json", ctx.read_text(encoding="utf-8")))
    bundles = {}
    for f in sorted(root.glob("*.json")):
        bundles[f.stem] = json.loads(f.read_text(encoding="utf-8"))
    en_keys = leaf_keys(bundles.get("en", {}))
    items = []
    for loc, data in sorted(bundles.items()):
        keys = leaf_keys(data)
        ns_counts = {ns: (len(leaf_keys(v)) if isinstance(v, dict) else 1) for ns, v in data.items()}
        items.append({
            "id": f"i18n:{loc}", "file": f"{tdir}/{loc}.json", "line": None, "locale": loc,
            "keyCount": len(keys), "namespaceCount": len(data), "namespaces": sorted(data),
            "namespaceKeyCounts": dict(sorted(ns_counts.items())),
            "missingVsEn": len(en_keys - keys) if loc != "en" else 0,
            "extraVsEn": len(keys - en_keys) if loc != "en" else 0,
            "registeredInI18nContext": loc in registered,
        })
    return items


# --------------------------------------------------------------------------------------------
# 6/14. e2e tests, specs and test ids
# --------------------------------------------------------------------------------------------

E2E = "e2e-tests"
TESTID_SELECTOR = re.compile(r"\[\s*data-testid\s*([\^$*~|]?)=\s*[\"']?([^\"'\]]+)[\"']?\s*\]")
NON_DECL_MODS = {"configure", "use", "info", "step", "beforeEach", "afterEach", "beforeAll",
                 "afterAll", "extend", "expect", "setTimeout"}


def testid_refs(s: Src):
    """Test ids referenced in an e2e TS file: list of dicts(value, match, dynamic, line), unresolved count."""
    refs, unresolved = [], 0
    for m in re.finditer(r"(?:\bgetByTestId|\.testId)\s*\(\s*", s.masked):
        lv = s.lit_at(m.end())
        if not lv or lv[2] == "/":
            unresolved += 1
            continue
        value, dynamic = lv[0], (lv[2] == "`" and "${" in lv[0])
        if re.match(r"\s*\+", s.masked[lv[1]:]):  # 'prefix-' + id
            value, dynamic = value + "${…}", True
        refs.append({"value": value, "match": "exact", "dynamic": dynamic, "line": s.line(m.start())})
    sym = {"": "exact", "^": "prefix", "*": "contains", "$": "suffix", "~": "word", "|": "dash"}
    for start, val, end, delim in s.literals_in(0, len(s.text)):
        if delim == "/" or "data-testid" not in val:
            continue
        for sm in TESTID_SELECTOR.finditer(val):
            v = sm.group(2).strip()
            refs.append({"value": v, "match": sym.get(sm.group(1), "exact"),
                         "dynamic": delim == "`" and "${" in v, "line": s.line(start)})
        bare = re.match(r"^data-testid=([^\s\]]+)$", val.strip())
        if bare:
            refs.append({"value": bare.group(1), "match": "exact", "dynamic": False, "line": s.line(start)})
    return refs, unresolved


def local_imports(s: Src, ref: Path) -> list[str]:
    out = []
    for m in re.finditer(r"\b(?:import|export)\b[^;]*?\bfrom\s+(?=['\"])", s.masked):
        lv = s.lit_at(m.end())
        if lv and lv[0].startswith("."):
            f = resolve_module(s.path, lv[0])
            if f:
                out.append(relpath(ref, f))
    return sorted(set(out))


def parse_spec(s: Src):
    """Return (tests, describes, modifiers) for a Playwright spec."""
    m_ = s.masked
    loops = []
    for lm in re.finditer(r"\bfor\s*\(", m_):
        hc = match_close(m_, lm.end() - 1)
        j = hc + 1
        while j < len(m_) and m_[j].isspace():
            j += 1
        if j < len(m_) and m_[j] == "{":
            loops.append((lm.start(), match_close(m_, j)))
        else:
            e = m_.find(";", j)
            loops.append((lm.start(), e if e != -1 else len(m_)))
    for lm in re.finditer(r"\.(?:forEach|map|flatMap)\s*\(", m_):
        loops.append((lm.start(), match_close(m_, lm.end() - 1)))
    loop_vars = []  # (start, end, var, iterable)
    for lm in re.finditer(r"\bfor\s*\(\s*(?:const|let|var)\s+(\w+)\s+of\s+([\w.]+)\s*\)", m_):
        span = next(((a, b) for a, b in loops if a == lm.start()), None)
        if span:
            loop_vars.append((span[0], span[1], lm.group(1), lm.group(2)))

    nodes = []
    for cm in re.finditer(r"(?<![\w$.])test((?:\.\w+)*)\s*\(", m_):
        mods = [x for x in cm.group(1).split(".") if x]
        if any(x in NON_DECL_MODS for x in mods):
            continue
        open_p = cm.end() - 1
        close_p = match_close(m_, open_p)
        args = list(split_top(m_, open_p + 1, close_p))
        title = None
        title_dynamic = False
        if args:
            a0 = args[0][0]
            lv = s.lit_after(a0)
            first = s.masked[a0:args[0][1]].strip()
            if lv and lv[2] in "\"'`" and first.startswith(("'", '"', "`")):
                title = lv[0]
                title_dynamic = lv[2] == "`" and "${" in lv[0]
            elif re.fullmatch(r"[\w.]+", first) and len(args) >= 2:
                title, title_dynamic = "{" + first + "}", True
        has_fn = len(args) >= 2 and re.search(r"=>|\bfunction\b", m_[args[-1][0]:args[-1][1]]) is not None
        if "describe" in mods:
            kind = "describe"
        elif not mods or mods == ["only"]:
            kind = "test"
        elif mods[0] in ("skip", "fixme", "fail", "slow") and title is not None and has_fn:
            kind = "test"
        elif mods[0] in ("skip", "fixme", "fail", "slow"):
            kind = "modifier"
        else:
            kind = "other"
        nodes.append({
            "kind": kind, "mods": mods, "title": title, "titleDynamic": title_dynamic,
            "start": cm.start(), "end": close_p, "line": s.line(cm.start()),
            "cond": trunc(s.text[open_p + 1:close_p], 160) if kind == "modifier" else None,
            "inLoop": any(a < cm.start() < b for a, b in loops),
            "loops": [(v, it) for a, b, v, it in loop_vars if a < cm.start() < b],
        })

    def parents(n):
        ps = [p for p in nodes if p is not n and p["kind"] in ("describe", "test") and p["start"] < n["start"] <= p["end"]]
        return sorted(ps, key=lambda p: p["start"])

    for n in nodes:
        n["parents"] = parents(n)
    configure = [trunc(s.text[cm.end():match_close(m_, cm.end() - 1)], 120)
                 for cm in re.finditer(r"(?<![\w$.])test\.describe\.configure\s*\(", m_)]
    return nodes, configure


def resolve_string_array(name: str, srcs: list) -> list | None:
    """Values of `const NAME = ["a", "b"]` (string literals only) in any of srcs."""
    for s in srcs:
        m = re.search(rf"\bconst\s+{re.escape(name)}\b[^=]*=\s*\[", s.masked)
        if not m:
            continue
        o = m.end() - 1
        c = match_close(s.masked, o)
        vals = []
        for a, b in split_top(s.masked, o + 1, c):
            if not s.masked[a:b].strip():
                continue
            v = str_expr(s, a, b)
            if v is None:
                return None
            vals.append(v)
        return vals
    return None


def extract_e2e(ref: Path):
    tests_root = f"{E2E}/tests"
    spec_files = [f for f in files_under(ref, tests_root, (".spec.ts",), skip_tests=False)]
    support_files = [f for f in files_under(ref, E2E, (".ts",), skip_tests=False)
                     if not f.startswith(tests_root + "/") and "/node_modules/" not in f]

    srcs: dict[str, Src] = {}

    def load(rel):
        if rel not in srcs:
            srcs[rel] = Src(ref, rel)
        return srcs[rel]

    file_refs: dict[str, list] = {}
    file_unresolved: dict[str, int] = {}
    file_imports: dict[str, list] = {}
    for rel in spec_files + support_files:
        s = load(rel)
        file_refs[rel], file_unresolved[rel] = testid_refs(s)
        file_imports[rel] = [i for i in local_imports(s, ref) if i.startswith(E2E + "/")]

    def closure(rel):
        seen, todo = set(), list(file_imports.get(rel, []))
        while todo:
            f = todo.pop()
            if f in seen:
                continue
            seen.add(f)
            todo += file_imports.get(f, [])
        return sorted(seen)

    def tid_key(r):
        pre = {"exact": "", "prefix": "^", "contains": "*", "suffix": "$"}.get(r["match"], r["match"] + ":")
        return f"{pre}{r['value']}"

    tests, specs = [], []
    for rel in spec_files:
        s = load(rel)
        nodes, configure = parse_spec(s)
        scope_srcs = [s] + [load(f) for f in closure(rel) if f in srcs or (ref / f).is_file()]
        runtime_total = 0
        direct = sorted({tid_key(r) for r in file_refs[rel]})
        via = sorted({tid_key(r) for f in closure(rel) for r in file_refs.get(f, [])} - set(direct))
        short = rel[len(tests_root) + 1:]
        file_mods = [n for n in nodes if n["kind"] == "modifier" and not n["parents"]]
        case_count = 0
        ids_seen: dict = {}
        for n in nodes:
            if n["kind"] != "test":
                continue
            describes = [p for p in n["parents"] if p["kind"] == "describe"]
            dpath = [p["title"] if p["title"] is not None else "<anonymous>" for p in describes]
            mods_in_scope = [x for x in nodes if x["kind"] == "modifier" and (
                (x["parents"] and x["parents"][-1] is n) or
                (x["parents"] and x["parents"][-1] in describes) or (not x["parents"]))]
            flags = {}
            for flag in ("skip", "fixme", "fail", "slow", "only"):
                val = None
                if n["mods"] and n["mods"][0] == flag:
                    val = "declared"
                elif any(flag in d["mods"] for d in describes):
                    val = "describe"
                elif any(x["mods"][0] == flag for x in mods_in_scope):
                    val = "conditional"
                flags[flag] = val
            title = n["title"] if n["title"] is not None else "<untitled>"
            loop_info = []
            instances = 1
            for var, it in n["loops"]:
                vals = resolve_string_array(it.split(".")[-1], scope_srcs)
                loop_info.append({"var": var, "of": it, "values": vals})
                instances = instances * len(vals) if (vals is not None and instances is not None) else None
            if n["inLoop"] and not n["loops"]:
                instances = None  # .forEach/.map or a non `for…of` loop
            if runtime_total is not None:
                runtime_total = runtime_total + instances if instances is not None else None
            base_id = "e2e:" + " › ".join([short] + dpath + [title])
            ids_seen[base_id] = ids_seen.get(base_id, 0) + 1
            tid = base_id if ids_seen[base_id] == 1 else f"{base_id} #{ids_seen[base_id]}"
            case_count += 1
            tests.append({
                "id": tid, "file": rel, "line": n["line"], "spec": short,
                "describePath": dpath, "title": title, "titleDynamic": n["titleDynamic"],
                "skip": flags["skip"], "fixme": flags["fixme"], "fail": flags["fail"],
                "only": flags["only"], "slow": flags["slow"],
                "conditions": sorted({x["cond"] for x in mods_in_scope if x["cond"]}),
                "parameterized": n["inLoop"],
                "loops": loop_info,
                "runtimeInstances": instances,
                "describeModes": sorted({m for d in describes for m in d["mods"] if m != "describe"}),
            })
        specs.append({
            "id": f"e2e-spec:{short}", "file": rel, "line": None, "spec": short,
            "area": short.split("/")[0] if "/" in short else "(root)",
            "caseCount": case_count,
            "runtimeCaseCount": runtime_total,
            "configure": configure,
            "describeCount": sum(1 for n in nodes if n["kind"] == "describe"),
            "parameterized": any(t["parameterized"] for t in tests if t["file"] == rel),
            "fileLevelConditions": sorted({x["cond"] for x in file_mods if x["cond"]}),
            "testids": direct, "testidsViaImports": via,
            "unresolvedTestidCalls": file_unresolved[rel],
            "imports": closure(rel),
        })

    # testids
    ui_index = build_literal_index(ref, [UI_SRC])
    kw_index = build_literal_index(ref, ["kelta-web/packages"])
    agg: dict = {}
    for rel, refs in file_refs.items():
        for r in refs:
            k = tid_key(r)
            a = agg.setdefault(k, {"value": r["value"], "match": r["match"], "dynamic": r["dynamic"],
                                   "files": set(), "specs": set(), "first": (rel, r["line"])})
            a["files"].add(rel)
            a["first"] = min(a["first"], (rel, r["line"]))
    for sp in specs:
        for k in sp["testids"] + sp["testidsViaImports"]:
            if k in agg:
                agg[k]["specs"].add(sp["file"])
    testids = []
    for k, a in agg.items():
        ui_match, ui_files = lookup_literal(ui_index, a["value"], a["match"], a["dynamic"])
        kw_match, _ = lookup_literal(kw_index, a["value"], a["match"], a["dynamic"])
        testids.append({
            "id": f"testid:{k}", "file": a["first"][0], "line": a["first"][1],
            "value": a["value"], "match": a["match"], "dynamic": a["dynamic"],
            "staticPrefix": a["value"].split("${")[0] if a["dynamic"] else None,
            "files": sorted(a["files"]), "specs": sorted(a["specs"]),
            "foundInUi": ui_match, "uiFiles": ui_files[:5],
            "foundInKeltaWebPackages": kw_match,
        })
    return tests, specs, testids


def build_literal_index(ref: Path, roots: list[str]):
    """Plain string literals and template-literal patterns in non-test TS/TSX under roots."""
    plain: dict[str, set] = {}
    templates = []  # (static_prefix, compiled_regex, raw, file, shape)
    for root in roots:
        for rel in files_under(ref, root, (".ts", ".tsx")):
            if "/test/" in rel or "/__tests__/" in rel or rel.endswith(".d.ts"):
                continue
            try:
                s = Src(ref, rel, jsx=rel.endswith(".tsx"))
            except OSError:
                continue
            for start, val, end, delim in s.literals_in(0, len(s.text)):
                if delim in "\"'":
                    plain.setdefault(val, set()).add(rel)
                elif delim == "`":
                    if "${" not in val:
                        plain.setdefault(val, set()).add(rel)
                        continue
                    parts = re.split(r"\$\{(?:[^{}]|\{[^{}]*\})*\}", val)
                    rx = ".+".join(re.escape(p) for p in parts)
                    try:
                        templates.append((parts[0], re.compile("^" + rx + "$"), val, rel, "${}".join(parts)))
                    except re.error:
                        pass
    return {"plain": plain, "templates": templates}


def lookup_literal(index, value: str, match: str, dynamic: bool):
    plain, templates = index["plain"], index["templates"]
    if dynamic:
        prefix = value.split("${")[0]
        shape = "${}".join(re.split(r"\$\{(?:[^{}]|\{[^{}]*\})*\}", value))
        files = sorted({f for (_p, _rx, _raw, f, sh) in templates if sh == shape})
        if files:
            return "template-shape", files
        files = sorted({f for (p, _rx, _raw, f, _sh) in templates if p and p == prefix})
        if files:
            return "template-prefix", files
        files = sorted({f for v, fs in plain.items() if prefix and v.startswith(prefix) for f in fs})
        return ("literal-prefix", files) if files else ("none", [])
    if match == "exact":
        if value in plain:
            return "literal", sorted(plain[value])
        files = sorted({f for (p, rx, _raw, f, _sh) in templates if value.startswith(p) and rx.match(value)})
        return ("template", files) if files else ("none", [])
    # prefix/contains/suffix selectors
    test = {
        "prefix": lambda v: v.startswith(value),
        "contains": lambda v: value in v,
        "suffix": lambda v: v.endswith(value),
    }.get(match, lambda v: v == value)
    files = sorted({f for v, fs in plain.items() if test(v) for f in fs})
    if files:
        return "literal", files
    files = sorted({f for (p, _rx, raw, f, _sh) in templates if (p.startswith(value) or value.startswith(p)) and p}
                   ) if match == "prefix" else sorted({f for (p, _rx, raw, f, _sh) in templates if value in raw})
    return ("template", files) if files else ("none", [])


# --------------------------------------------------------------------------------------------
# 7. harness-tests
# --------------------------------------------------------------------------------------------

SQL_TOKENS = re.compile(r"\b(JdbcTemplate|NamedParameterJdbcTemplate|DataSource|DriverManager|"
                        r"PreparedStatement|CallableStatement|Statement|ResultSet|Connection|"
                        r"openDbConnection|openAppDbConnection)\b")
HTTP_TOKENS = re.compile(r"\b(RestClient|WebClient|HttpClient|HttpRequest|RestTemplate|MockMvc|"
                         r"workerClient|gatewayClient|gatewayClientWithToken|authClient)\b")
SQL_TEXT = re.compile(r"\b(SELECT\s+.+?\s+FROM|INSERT\s+INTO|UPDATE\s+\w+\s+SET|DELETE\s+FROM)\b", re.I | re.S)


def java_classes(s: Src):
    spans = []
    for m in re.finditer(r"\b(class|record|enum|interface)\s+(\w+)", s.masked):
        b = s.masked.find("{", m.end())
        if b == -1:
            continue
        spans.append((m.group(2), m.start(), b, match_close(s.masked, b)))
    return spans


def annotation_region(s: Src, pos: int, end: int) -> str:
    a = max(s.masked.rfind(";", 0, pos), s.masked.rfind("}", 0, pos), s.masked.rfind("{", 0, pos)) + 1
    return a, end


def display_name(s: Src, a: int, b: int):
    m = re.search(r"@DisplayName\s*\(\s*", s.masked[a:b])
    if not m:
        return None
    lv = s.lit_at(a + m.end())
    return lv[0] if lv else None


def method_access(code: str, after_params: int) -> str:
    """sql/http signals inside one method body (helpers it calls are not followed)."""
    b = code.find("{", after_params)
    if b == -1:
        return "none"
    body = code[b:match_close(code, b)]
    sql = bool(SQL_TOKENS.search(body))
    http = bool(HTTP_TOKENS.search(body)) or bool(re.search(r"\b(auth|tenants)\.\w+\(", body))
    return "sql+http" if sql and http else "sql" if sql else "http" if http else "none"


def extract_harness(ref: Path):
    root = "kelta-test-harness/src/test/java"
    items = []
    for rel in files_under(ref, root, (".java",), skip_tests=False):
        s = Src(ref, rel, lang="java")
        if not re.search(r"@Test\b", s.masked):
            continue
        classes = java_classes(s)
        code = s.masked
        lits_text = " ".join(v for _st, v, _e, _d in s.literals_in(0, len(s.text)))
        sql_tokens = sorted(set(SQL_TOKENS.findall(code)))
        http_tokens = sorted(set(HTTP_TOKENS.findall(code)))
        sql_text = bool(SQL_TEXT.search(lits_text))
        ext = re.search(r"\bclass\s+\w+\s+extends\s+(\w+)", code)
        sql = bool(sql_tokens) or sql_text
        http = bool(http_tokens) or (ext is not None and ext.group(1) == "ScenarioBase" and
                                     re.search(r"\b(auth|tenants)\.\w+\(", code) is not None)
        access = "sql+http" if sql and http else "sql" if sql else "http" if http else "none"
        for tm in re.finditer(r"@Test(?![\w])", code):
            mm = re.search(r"\bvoid\s+(\w+)\s*\(", code[tm.end():])
            if not mm:
                continue
            mpos = tm.end() + mm.start(1)
            inner = [c for c in classes if c[2] < tm.start() < c[3]]
            inner.sort(key=lambda c: c[2])
            cls_path = ".".join(c[0] for c in inner)
            ra, rb = annotation_region(s, tm.start(), mpos)
            annos = sorted(set(re.findall(r"@(\w+)", code[ra:rb])))
            outer_cls = inner[-1] if inner else None
            cdn = None
            if outer_cls:
                ca, cb = annotation_region(s, outer_cls[1], outer_cls[1])
                cdn = display_name(s, ca, outer_cls[1])
            items.append({
                "id": f"harness:{cls_path}#{mm.group(1)}", "file": rel, "line": s.line(tm.start()),
                "class": cls_path, "method": mm.group(1), "displayName": display_name(s, ra, rb),
                "classDisplayName": cdn, "annotations": annos, "nested": len(inner) > 1,
                "extends": ext.group(1) if ext else None, "access": access,
                "sqlTokens": sql_tokens, "sqlText": sql_text, "httpTokens": http_tokens,
                "suite": "failsafe" if re.search(r"(ScenarioTest|IT)\.java$", rel) else "surefire",
                "methodAccess": method_access(code, tm.end() + mm.end()),
            })
    return items


# --------------------------------------------------------------------------------------------
# 8. router-goldens
# --------------------------------------------------------------------------------------------

def extract_router_goldens(ref: Path):
    gdir = "kelta-platform/runtime/runtime-core/src/test/resources/router-golden"
    tdir = "kelta-platform/runtime/runtime-core/src/test/java/io/kelta/runtime/router"
    calls = {}
    for rel in files_under(ref, tdir, (".java",), skip_tests=False):
        s = Src(ref, rel, lang="java")
        for m in re.finditer(r"\bgolden\(\s*(?=\")", s.masked):
            lv = s.lit_at(m.end())
            if not lv:
                continue
            open_p = m.end() - 1
            while s.masked[open_p] != "(":
                open_p -= 1
            close_p = match_close(s.masked, open_p)
            seg_m = s.masked[lv[1]:close_p]
            rq = re.search(r"\b(get|post|put|patch|delete|options|head)\(\s*(?=\")", seg_m)
            method = path = None
            if rq:
                method = rq.group(1).upper()
                pv = s.lit_at(lv[1] + rq.end())
                path = pv[0] if pv else None
            params = []
            for pm in re.finditer(r"\.param\(\s*(?=\")", seg_m):
                kv = s.lit_at(lv[1] + pm.end())
                if kv:
                    vv = s.lit_after(kv[1] + 1)
                    params.append(f"{kv[0]}={vv[0] if vv else '?'}")
            tenant = re.search(r"\b(tenant\w+)\(", seg_m)
            calls.setdefault(lv[0], {"testFile": rel, "testLine": s.line(m.start()), "method": method,
                                     "path": path, "query": "&".join(params) or None,
                                     "tenantWrapper": tenant.group(1) if tenant else None})
    items = []
    root = ref / gdir
    for f in sorted(root.glob("*.json")) if root.is_dir() else []:
        name = f.stem
        try:
            doc = json.loads(f.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            doc = {}
        c = calls.get(name, {})
        body = doc.get("body") if isinstance(doc, dict) else None
        err_codes = []
        if isinstance(body, dict) and isinstance(body.get("errors"), list):
            err_codes = sorted({e.get("code") for e in body["errors"] if isinstance(e, dict) and e.get("code")})
        items.append({
            "id": f"router-golden:{name}", "file": f"{gdir}/{f.name}", "line": None, "name": name,
            "status": doc.get("status") if isinstance(doc, dict) else None,
            "method": c.get("method"), "path": c.get("path"), "query": c.get("query"),
            "tenantWrapper": c.get("tenantWrapper"),
            "testFile": c.get("testFile"), "testLine": c.get("testLine"),
            "mappedFromTest": bool(c),
            "storageOps": sorted({x.get("op") for x in doc.get("calls", []) if isinstance(x, dict) and x.get("op")})
            if isinstance(doc, dict) else [],
            "errorCodes": err_codes,
        })
    return items


# --------------------------------------------------------------------------------------------
# 9. ci-scripts
# --------------------------------------------------------------------------------------------

LIVE_SIGNALS = {
    "curl": r"\bcurl\s", "wget": r"\bwget\s", "fetch": r"\bfetch\(", "psql": r"\bpsql\b",
    "docker": r"\bdocker\s+[a-z]|\$\{?DOCKER\}?\"?\s+[a-z]", "kubectl": r"\bkubectl\s",
    "playwright": r"\bnpx\s+playwright\b",
    "kelta-cli": r"\$KELTA\b|\bkelta\s+(api|records|collections|metadata|auth|fields|menus|pages)\b",
    "service-url": r"\b(GATEWAY_URL|AUTH_URL|KELTA_URL|MCP_URL|WORKER_URL)\b", "git-push": r"\bgit(\s+-C\s+\S+)?\s+push\b",
}


def header_comment(text: str, lang: str) -> str | None:
    lines = text.split("\n")
    i = 0
    if lines and lines[0].startswith("#!"):
        i = 1
    marker = "#" if lang == "sh" else "//"
    buf = []
    if lang != "sh" and i < len(lines) and lines[i].strip().startswith("/*"):
        block = []
        for ln in lines[i:]:
            block.append(re.sub(r"^\s*/?\*+/?\s?", "", ln))
            if "*/" in ln:
                break
        buf = [b for b in block if b.strip()]
    else:
        while i < len(lines) and not lines[i].strip():
            i += 1
        while i < len(lines) and lines[i].strip().startswith(marker):
            body = lines[i].strip()[len(marker):].strip()
            if not body and buf:
                break
            if body:
                buf.append(body)
            i += 1
    if buf and len(buf) == 1 and re.match(r"^(node|bash|sh|npx|bun)\s", buf[0]):
        # first paragraph is only a usage line — take the next comment paragraph instead
        rest = []
        while i < len(lines) and lines[i].strip().startswith(marker):
            body = lines[i].strip()[len(marker):].strip()
            if not body and rest:
                break
            if body:
                rest.append(body)
            i += 1
        buf = rest or buf
    if not buf:
        return None
    if len(buf) > 1 and re.match(r"^(node|bash|sh|npx|bun)\s", buf[0]):
        buf = buf[1:]
    text = " ".join(buf)
    m = re.match(r"(.+?[.:])(\s|$)", text)
    return trunc(m.group(1) if m and len(m.group(1)) > 40 else text, 240)


def extract_ci_scripts(ref: Path):
    groups = [("ci", "ci"), ("scripts", "scripts")]
    items = []
    exts = (".sh", ".mjs", ".ts", ".js")
    for root, category in groups:
        for rel in files_under(ref, root, exts):
            if re.search(r"\.test\.(sh|ts|mjs|js)$", rel) or "/fixtures/" in rel:
                continue
            items.append(script_item(ref, rel, category))
    extra = sorted(
        [relpath(ref, p) for p in (ref / "examples/templates").glob("*/install.sh")] +
        [relpath(ref, p) for p in (ref / "docker").rglob("*.sh")] +
        [relpath(ref, p) for p in (ref / "kelta-cli-downloads").glob("install.*")]
    )
    for rel in extra:
        cat = ("template-install" if rel.startswith("examples/") else
               "stack-bootstrap" if rel.startswith("docker/") else "distribution")
        items.append(script_item(ref, rel, cat))
    return items


def script_item(ref: Path, rel: str, category: str):
    text = (ref / rel).read_text(encoding="utf-8", errors="replace")
    lang = "sh" if rel.endswith(".sh") else ("ps1" if rel.endswith(".ps1") else "js")
    purpose = header_comment(text, "sh" if lang in ("sh", "ps1") else "js")
    stem = re.sub(r"\.(sh|mjs|ts|js|ps1)$", "", rel)
    test_file = next((f"{stem}.test.{e}" for e in ("sh", "ts", "mjs", "js") if (ref / f"{stem}.test.{e}").is_file()), None)
    code = "\n".join(ln for ln in text.split("\n") if not ln.lstrip().startswith(("#", "//")))
    signals = sorted(k for k, rx in LIVE_SIGNALS.items() if re.search(rx, code))
    return {
        "id": f"ci-script:{rel}", "file": rel, "line": 1, "name": Path(rel).name, "category": category,
        "language": {"sh": "bash/sh", "js": Path(rel).suffix.lstrip("."), "ps1": "powershell"}[lang],
        "purpose": purpose, "liveStack": bool(signals), "liveSignals": signals, "testFile": test_file,
    }


# --------------------------------------------------------------------------------------------
# 10. cli-commands
# --------------------------------------------------------------------------------------------

def extract_cli_commands(ref: Path):
    cli = "kelta-web/packages/cli"
    doc_rel = f"{cli}/COMMANDS.md"
    source = {}
    for rel in files_under(ref, f"{cli}/src", (".ts",)):
        s = Src(ref, rel)
        funcs = function_spans(s)
        for m in re.finditer(r"\bdefineCommand\s*\(\s*\{", s.masked):
            o = m.end() - 1
            p = object_props(s, o, match_close(s.masked, o))
            dangerous = p.get("dangerous", {}).get("value")
            base = {
                "file": rel, "line": s.line(m.start()),
                "dangerous": None if dangerous is None else ("predicate" if dangerous not in ("true", "false") else dangerous == "true"),
                "requiresAuth": p.get("requiresAuth", {}).get("value", "true") != "false",
            }
            bindings = [{}]
            if not all(p.get(k, {}).get("literal") for k in ("name",)):
                # factory: function f(name: string, summary: string, ...) { return defineCommand({...}) }
                owner = next((fn for fn, (a, b) in funcs.items() if a < m.start() < b), None)
                if owner is None:
                    continue
                hdr = re.search(rf"\bfunction\s+{owner}\s*\(", s.masked)
                pc = match_close(s.masked, hdr.end() - 1)
                params = [re.match(r"\s*(\w+)", s.masked[a:b]).group(1)
                          for a, b in split_top(s.masked, hdr.end(), pc) if s.masked[a:b].strip()]
                bindings = []
                for call in re.finditer(rf"(?<![\w.]){owner}\s*\(", s.masked):
                    if call.start() == hdr.start() + hdr.group(0).index(owner):
                        continue
                    cc = match_close(s.masked, call.end() - 1)
                    vals = [str_expr(s, a, b) for a, b in split_top(s.masked, call.end(), cc)]
                    bindings.append({"_line": s.line(call.start()), **dict(zip(params, vals))})
            for bnd in bindings:
                def val(k):
                    pv = p.get(k)
                    if pv is None:
                        return None
                    return pv["value"] if pv["literal"] else bnd.get(pv["value"])
                g, n = val("group") or "", val("name")
                if n is None:
                    continue
                key = f"{g} {n}".strip()
                entry = dict(base, summary=val("summary"), viaFactory=bool(bnd))
                if bnd.get("_line"):
                    entry["line"] = bnd["_line"]
                source.setdefault(key, entry)
    items = []
    doc_path = ref / doc_rel
    doc_cmds = {}
    if doc_path.is_file():
        lines = doc_path.read_text(encoding="utf-8").split("\n")
        group = None
        cur = None
        for idx, ln in enumerate(lines, 1):
            gm = re.match(r"^##\s+(\S.*)$", ln)
            if gm and not ln.startswith("###"):
                group = gm.group(1).strip()
                cur = None
                continue
            cm = re.match(r"^###\s+`kelta\s+([^`]*)`(.*)$", ln)
            if cm:
                words = cm.group(1).split()
                path_words = [w for w in words if not w.startswith(("<", "["))]
                positionals = [w for w in words if w.startswith(("<", "["))]
                key = " ".join(path_words)
                cur = {"group": group, "path": key, "positionals": positionals, "line": idx,
                       "destructive": "destructive" in cm.group(2), "summary": None, "options": [],
                       "examples": 0}
                doc_cmds.setdefault(key, cur)
                continue
            if cur is None:
                continue
            if cur["summary"] is None and ln.strip() and not ln.startswith(("-", "```", "#")):
                summ = ln.strip()
                if "(destructive" in summ:
                    cur["destructive"] = True
                    summ = re.sub(r"\s*\*\*\(destructive[^)]*\)\*\*\s*$", "", summ)
                cur["summary"] = summ
            om = re.match(r"^- `(--?[\w-]+)", ln)
            if om:
                cur["options"].append(om.group(1))
            if ln.startswith("kelta ") or re.match(r"^kelta\s", ln.strip()):
                cur["examples"] += 1
    keys = sorted(set(doc_cmds) | set(source))
    for k in keys:
        d = doc_cmds.get(k)
        sc = source.get(k)
        items.append({
            "id": f"cli-command:{k}",
            "file": doc_rel if d else sc["file"],
            "line": d["line"] if d else sc["line"],
            "command": f"kelta {k}",
            "group": (d["group"] if d else (k.split(" ")[0] if " " in k else "")),
            "positionals": d["positionals"] if d else [],
            "options": sorted(d["options"]) if d else [],
            "summary": (d["summary"] if d and d["summary"] else (sc["summary"] if sc else None)),
            "destructive": (d["destructive"] if d else bool(sc and sc["dangerous"])),
            "dangerousSource": sc["dangerous"] if sc else None,
            "requiresAuth": sc["requiresAuth"] if sc else None,
            "inCommandsMd": d is not None,
            "inSource": sc is not None,
            "sourceFile": sc["file"] if sc else None,
            "sourceLine": sc["line"] if sc else None,
            "viaFactory": sc.get("viaFactory", False) if sc else None,
            "summaryMismatch": bool(d and sc and d["summary"] and sc["summary"] and d["summary"] != sc["summary"]),
        })
    return items


# --------------------------------------------------------------------------------------------
# 11. sdk-exports
# --------------------------------------------------------------------------------------------

DECL_RE = re.compile(r"\bexport\s+(?:declare\s+)?(default\s+)?(?:async\s+)?"
                     r"(const|let|var|function\*?|abstract\s+class|class|interface|type|enum|namespace)\s+(\w+)")


class ExportResolver:
    def __init__(self, ref: Path):
        self.ref = ref
        self.cache: dict[Path, dict] = {}

    def exports(self, path: Path, stack=()) -> dict:
        """name -> {kind, typeOnly, definedIn, line(entry-level), file}"""
        if path in self.cache:
            return self.cache[path]
        if path in stack or len(stack) > 12:
            return {}
        s = Src(self.ref, relpath(self.ref, path), jsx=path.suffix == ".tsx")
        out: dict = {}
        stars = []
        for m in DECL_RE.finditer(s.masked):
            kind = re.sub(r"\s+", " ", m.group(2)).replace("abstract class", "class").rstrip("*")
            name = "default" if m.group(1) else m.group(3)
            out[name] = {"kind": kind, "typeOnly": kind in ("interface", "type"),
                         "definedIn": relpath(self.ref, path), "line": s.line(m.start())}
        for m in re.finditer(r"\bexport\s+default\s+(?!(?:async\s+)?(?:function|class|abstract|interface|enum)\b)", s.masked):
            out.setdefault("default", {"kind": "value", "typeOnly": False,
                                       "definedIn": relpath(self.ref, path), "line": s.line(m.start())})
        imports = {}
        for m in re.finditer(r"\bimport\s+(type\s+)?\{([^}]*)\}\s*from\s*(?=['\"])", s.masked):
            lv = s.lit_at(m.end())
            if not lv:
                continue
            for part in m.group(2).split(","):
                part = part.strip()
                if not part:
                    continue
                part = re.sub(r"^type\s+", "", part)
                orig, _, alias = part.partition(" as ")
                imports[(alias or orig).strip()] = (orig.strip(), lv[0])
        for m in re.finditer(r"\bexport\s+(type\s+)?\{([^}]*)\}(\s*from\s*(?=['\"]))?", s.masked):
            type_only_all = bool(m.group(1))
            target = None
            if m.group(3):
                lv = s.lit_at(m.end())
                target = lv[0] if lv else None
            sub = {}
            if target:
                tf = resolve_module(path, target)
                sub = self.exports(tf, stack + (path,)) if tf else {}
            for part in m.group(2).split(","):
                part = part.strip()
                if not part:
                    continue
                t_only = type_only_all or part.startswith("type ")
                part = re.sub(r"^type\s+", "", part)
                orig, _, alias = part.partition(" as ")
                orig, alias = orig.strip(), (alias.strip() or orig.strip())
                info = None
                if target:
                    info = sub.get(orig)
                elif orig in out:
                    info = out[orig]
                elif orig in imports:
                    io, ispec = imports[orig]
                    tf = resolve_module(path, ispec)
                    info = self.exports(tf, stack + (path,)).get(io) if tf else None
                else:
                    dm = re.search(rf"\b(const|let|var|function|class|interface|type|enum)\s+{re.escape(orig)}\b", s.masked)
                    if dm:
                        k = dm.group(1)
                        info = {"kind": k, "typeOnly": k in ("interface", "type"), "definedIn": relpath(self.ref, path)}
                out[alias] = {
                    "kind": info["kind"] if info else "unknown",
                    "typeOnly": t_only or bool(info and info["typeOnly"]),
                    "definedIn": info["definedIn"] if info else (target or None),
                    "line": s.line(m.start()),
                }
        for m in re.finditer(r"\bexport\s+\*\s*(?:as\s+(\w+)\s*)?from\s*(?=['\"])", s.masked):
            lv = s.lit_at(m.end())
            if not lv:
                continue
            tf = resolve_module(path, lv[0])
            if m.group(1):
                out[m.group(1)] = {"kind": "namespace", "typeOnly": False,
                                   "definedIn": relpath(self.ref, tf) if tf else lv[0], "line": s.line(m.start())}
            else:
                stars.append((tf, s.line(m.start())))
        for tf, line in stars:
            if not tf:
                continue
            for k, v in self.exports(tf, stack + (path,)).items():
                if k != "default" and k not in out:
                    out[k] = dict(v, line=line)
        self.cache[path] = out
        return out


def extract_sdk_exports(ref: Path):
    pkgs = ref / "kelta-web/packages"
    resolver = ExportResolver(ref)
    items = []
    for pj in sorted(pkgs.glob("*/package.json")):
        data = json.loads(pj.read_text(encoding="utf-8"))
        name = data.get("name")
        pdir = pj.parent
        entries = {}
        exp = data.get("exports")
        if isinstance(exp, dict):
            for sub, target in exp.items():
                t = target.get("import") or target.get("types") if isinstance(target, dict) else target
                if t:
                    entries[sub] = t
        elif data.get("main"):
            entries["."] = data["main"]
        for sub, target in sorted(entries.items()):
            stem = re.sub(r"\.(d\.ts|js|cjs|mjs)$", "", target.replace("./dist/", "./src/"))
            src = None
            for c in (stem + ".ts", stem + ".tsx", stem + "/index.ts", stem + "/index.tsx"):
                if (pdir / c).is_file():
                    src = (pdir / c).resolve()
                    break
            if src is None:
                continue
            entry_name = name if sub == "." else f"{name}/{sub[2:] if sub.startswith('./') else sub}"
            for ex, info in sorted(resolver.exports(src).items()):
                items.append({
                    "id": f"sdk-export:{entry_name}:{ex}", "file": relpath(ref, src), "line": info.get("line"),
                    "package": name, "entry": entry_name, "name": ex, "kind": info["kind"],
                    "typeOnly": info["typeOnly"], "definedIn": info.get("definedIn"),
                })
    return items


# --------------------------------------------------------------------------------------------
# 12. status-rows
# --------------------------------------------------------------------------------------------

def split_md_row(line: str) -> list[str]:
    cells, cur, in_code = [], [], False
    s = line.strip()
    if s.startswith("|"):
        s = s[1:]
    if s.endswith("|") and not s.endswith("\\|"):
        s = s[:-1]
    i = 0
    while i < len(s):
        ch = s[i]
        if ch == "\\" and i + 1 < len(s) and s[i + 1] == "|":
            cur.append("|")
            i += 2
            continue
        if ch == "`":
            in_code = not in_code
        if ch == "|" and not in_code:
            cells.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
        i += 1
    cells.append("".join(cur).strip())
    return cells


def slug(s: str) -> str:
    s = re.sub(r"[`*_]", "", s)
    return re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")


def extract_status_rows(ref: Path):
    rel = ".claude/docs/status.md"
    p = ref / rel
    if not p.is_file():
        return []
    lines = p.read_text(encoding="utf-8").split("\n")
    section, emoji, header = None, None, None
    items, ids = [], {}
    for idx, ln in enumerate(lines, 1):
        hm = re.match(r"^(#{2,6})\s+(.*)$", ln)
        if hm:
            section = hm.group(2).strip()
            em = re.match(r"^(✅|🟡|🔴|⚪)", section)
            emoji = em.group(1) if em else None
            header = None
            continue
        if not ln.strip().startswith("|"):
            header = None if not ln.strip() else header
            continue
        cells = split_md_row(ln)
        if all(re.fullmatch(r":?-{3,}:?", c) for c in cells if c):
            continue
        if header is None:
            header = cells
            continue
        name = re.sub(r"\*\*", "", cells[0]).strip()
        row_emoji = next((e for e in ("✅", "🟡", "🔴", "⚪") if e in ln), None)
        base = f"status-row:{slug(name)}"
        ids[base] = ids.get(base, 0) + 1
        rid = base if ids[base] == 1 else f"{base}#{ids[base]}"
        cols = {header[i] if i < len(header) else f"col{i}": cells[i] for i in range(1, len(cells))}
        items.append({
            "id": rid, "file": rel, "line": idx, "section": section, "status": emoji or row_emoji,
            "capability": name, "remainder": trunc(" | ".join(cells[1:]), 200),
            "spec": trunc(cols.get("Spec"), 200) if "Spec" in cols else None,
            "entryPoints": next((trunc(v, 200) for k, v in cols.items() if k.startswith("Entry points")), None),
            "columns": header, "fromProse": False,
        })
    # prose sections (the ⚪ Planned list is a `·`-separated paragraph, not a table)
    section, emoji, para = None, None, []

    def flush(end_line):
        if not para or emoji is None:
            return
        text = " ".join(x for _l, x in para)
        if section and not any(it["section"] == section for it in items) and "·" in text:
            for part in [x.strip() for x in text.split("·") if x.strip()]:
                base = f"status-row:{slug(part)[:80]}"
                items.append({
                    "id": base, "file": rel, "line": para[0][0], "section": section, "status": emoji,
                    "capability": trunc(part, 200), "remainder": None, "spec": None, "entryPoints": None,
                    "columns": None, "fromProse": True,
                })

    for idx, ln in enumerate(lines, 1):
        hm = re.match(r"^(#{2,6})\s+(.*)$", ln)
        if hm:
            flush(idx)
            section = hm.group(2).strip()
            em = re.match(r"^(✅|🟡|🔴|⚪)", section)
            emoji = em.group(1) if em else None
            para = []
            continue
        if emoji and ln.strip() and not ln.strip().startswith(("|", "-", ">")):
            para.append((idx, ln.strip()))
        elif not ln.strip() and para:
            flush(idx)
            para = []
    flush(len(lines))
    return items


# --------------------------------------------------------------------------------------------
# 13. docs
# --------------------------------------------------------------------------------------------

STATUS_LINE = re.compile(r"^\s*>?\s*(?:\*\*|__)?Status(?:\*\*|__)?\s*:?\s*(?:\*\*|__)?\s*:?\s*(.+)$", re.I)


def extract_docs(ref: Path):
    groups = []
    for root, group in (("docs", None), (".claude/docs", None)):
        base = ref / root
        if not base.is_dir():
            continue
        for p in sorted(base.rglob("*")):
            if not p.is_file():
                continue
            rel = relpath(ref, p)
            if rel.startswith("docs/authoring/"):
                g = "authoring"
            elif rel.startswith("docs/"):
                g = "docs-other"
            elif rel.startswith(".claude/docs/specs/_archive/"):
                g = "spec-archive"
            elif rel.startswith(".claude/docs/specs/"):
                g = "spec-active"
            elif rel.startswith(".claude/docs/_archive/"):
                g = "reference-archive"
            else:
                g = "reference"
            groups.append((rel, g, p))
    items = []
    for rel, g, p in groups:
        text = p.read_text(encoding="utf-8", errors="replace")
        lines = text.split("\n")
        heading, status = None, None
        if p.suffix in (".yaml", ".yml"):
            try:
                y = yaml.safe_load(text)
                heading = (y.get("info") or {}).get("title") if isinstance(y, dict) else None
            except yaml.YAMLError:
                heading = None
        else:
            for ln in lines:
                hm = re.match(r"^#{1,6}\s+(.*)$", ln)
                if hm:
                    heading = hm.group(1).strip()
                    break
            in_fence = False
            for ln in lines[:60]:
                if ln.strip().startswith("```"):
                    in_fence = not in_fence
                    continue
                if in_fence:
                    continue
                sm = STATUS_LINE.match(ln)
                if sm:
                    status = trunc(re.sub(r"\*\*|__", "", sm.group(1)), 300)
                    break
        parts = rel.split("/")
        area = None
        if g in ("spec-archive", "spec-active"):
            sub = parts[4:] if g == "spec-archive" else parts[3:]
            area = sub[0] if len(sub) > 1 else Path(sub[0]).stem
        hint = None
        if status is None and p.suffix == ".md":
            hm = re.search(r"\b(partially shipped|SHIPPED|shipped|superseded|abandoned|planned|draft|"
                           r"proposed|in progress|not started)\b", "\n".join(lines[:15]))
            hint = hm.group(1).lower() if hm else None
        items.append({
            "id": f"doc:{rel}", "file": rel, "line": None, "group": g, "area": area,
            "firstHeading": heading, "status": status, "statusHint": hint, "lineCount": len(lines),
        })
    return items


# --------------------------------------------------------------------------------------------
# main
# --------------------------------------------------------------------------------------------

def ref_sha(ref: Path) -> str | None:
    f = ref / ".ref-sha"
    if f.is_file():
        return f.read_text().strip() or None
    head = ref / ".git/HEAD"
    if head.is_file():
        h = head.read_text().strip()
        if h.startswith("ref: "):
            r = h[5:]
            rf = ref / ".git" / r
            if rf.is_file():
                return rf.read_text().strip()
            packed = ref / ".git/packed-refs"
            if packed.is_file():
                for ln in packed.read_text().split("\n"):
                    if ln.endswith(" " + r):
                        return ln.split(" ")[0]
            return None
        return h
    try:  # a worktree's `.git` is a file, so ask git
        out = subprocess.run(["git", "-C", str(ref), "rev-parse", "HEAD"],
                             capture_output=True, text=True, check=True)
    except (OSError, subprocess.CalledProcessError):
        return None
    return out.stdout.strip() or None


def write_kind(out: Path, kind: str, items: list) -> None:
    for it in items:
        for k in ("id", "file", "line"):
            if k not in it:
                raise SystemExit(f"{kind}: item missing {k}: {it}")
    ids = [it["id"] for it in items]
    dupes = sorted({i for i in ids if ids.count(i) > 1})
    if dupes:
        raise SystemExit(f"{kind}: duplicate ids: {dupes[:5]}")
    items = sorted(items, key=lambda it: it["id"])
    (out / f"{kind}.json").write_text(
        json.dumps(items, indent=2, ensure_ascii=False, sort_keys=True) + "\n", encoding="utf-8")


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--ref", required=True, help="Kelta checkout or snapshot root")
    ap.add_argument("--out", required=True, help="output directory (sources/)")
    args = ap.parse_args(argv)
    ref = Path(args.ref).resolve()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    if not (ref / "kelta-ui").is_dir():
        print(f"not a Kelta checkout: {ref}", file=sys.stderr)
        return 2

    results: dict[str, list] = {}
    routes = extract_ui_routes(ref)
    results["ui-routes"] = routes
    results["ui-setup-entries"] = extract_ui_setup_entries(ref, routes)
    results["ui-registries"] = extract_ui_registries(ref)
    results["ui-nav-grammar"] = extract_ui_nav_grammar(ref)
    results["i18n"] = extract_i18n(ref)
    tests, specs, testids = extract_e2e(ref)
    results["e2e-tests"] = tests
    results["e2e-specs"] = specs
    results["testids"] = testids
    results["harness-tests"] = extract_harness(ref)
    results["router-goldens"] = extract_router_goldens(ref)
    results["ci-scripts"] = extract_ci_scripts(ref)
    results["cli-commands"] = extract_cli_commands(ref)
    results["sdk-exports"] = extract_sdk_exports(ref)
    results["status-rows"] = extract_status_rows(ref)
    results["docs"] = extract_docs(ref)

    for kind in KINDS:
        write_kind(out, kind, results.get(kind, []))
    meta = {"refSha": ref_sha(ref), "counts": {k: len(results.get(k, [])) for k in KINDS}}
    (out / "_meta_frontend.json").write_text(json.dumps(meta, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    for k in KINDS:
        print(f"{k:18} {meta['counts'][k]}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
