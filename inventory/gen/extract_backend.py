#!/usr/bin/env python3
"""Backend feature-inventory extractors for the Kelta platform.

    python3 gen/extract_backend.py --ref <kelta checkout> --out sources/

Reads a Kelta checkout (read-only) and writes one JSON array per kind to
``<out>/<kind>.json`` plus ``<out>/_meta_backend.json``. Every item carries a
kind-prefixed stable ``id``, a repo-relative ``file`` and a ``line`` (int or
null). Output is deterministic: items sorted by id, nested lists sorted, no
timestamps. Stdlib + PyYAML only.

Extraction is lexical (regex over Java with comments and string contents
masked, YAML via PyYAML, SQL via regex). What each extractor can and cannot see
is documented in gen/extract_backend.md.
"""
from __future__ import annotations

import argparse
import bisect
import json
import re
import subprocess
import sys
from pathlib import Path

import yaml

# ---------------------------------------------------------------------------------------------
# Generic helpers
# ---------------------------------------------------------------------------------------------

WARNINGS: list[str] = []


def warn(msg: str) -> None:
    WARNINGS.append(msg)


def read_text(path: Path) -> str:
    # Some sources carry a stray NUL byte (kelta-mcp ApplyMenuTool.java); keep offsets stable.
    return path.read_bytes().decode("utf-8", errors="replace").replace("\x00", " ")


_NON_NL = re.compile(r"[^\n]")


def blank(s: str) -> str:
    return _NON_NL.sub(" ", s)


def line_index(text: str) -> list[int]:
    return [m.start() for m in re.finditer("\n", text)]


def line_of(nl: list[int], offset: int) -> int:
    return bisect.bisect_left(nl, offset) + 1


def squash(s: str) -> str:
    return re.sub(r"\s+", " ", s).strip()


# ---------------------------------------------------------------------------------------------
# Java lexical model
# ---------------------------------------------------------------------------------------------

_JAVA_TOKEN = re.compile(
    r'//[^\n]*|/\*[\s\S]*?(?:\*/|\Z)|"""[\s\S]*?(?:"""|\Z)|"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\''
)


def mask_java(src: str) -> tuple[str, str]:
    """Two same-length views: ``code`` (comments blanked) and ``masked`` (comments and the
    contents of string/char literals blanked, delimiters kept)."""
    code: list[str] = []
    masked: list[str] = []
    last = 0
    for m in _JAVA_TOKEN.finditer(src):
        s, e = m.span()
        tok = m.group()
        code.append(src[last:s])
        masked.append(src[last:s])
        if tok.startswith("//") or tok.startswith("/*"):
            b = blank(tok)
            code.append(b)
            masked.append(b)
        elif tok.startswith('"""'):
            code.append(tok)
            inner_end = len(tok) - 3 if tok.endswith('"""') and len(tok) >= 6 else len(tok)
            masked.append('"""' + blank(tok[3:inner_end]) + tok[inner_end:])
        else:
            code.append(tok)
            if len(tok) >= 2:
                masked.append(tok[0] + blank(tok[1:-1]) + tok[-1])
            else:
                masked.append(tok)
        last = e
    code.append(src[last:])
    masked.append(src[last:])
    return "".join(code), "".join(masked)


_BRACKET_PAIRS = {"(": ")", "{": "}", "[": "]"}
_BRACKET_RE = {o: re.compile(re.escape(o) + "|" + re.escape(c)) for o, c in _BRACKET_PAIRS.items()}


def match_bracket(masked: str, open_: int) -> int:
    opener = masked[open_]
    if opener not in _BRACKET_PAIRS:
        return open_
    depth = 0
    for m in _BRACKET_RE[opener].finditer(masked, open_):
        if m.group() == opener:
            depth += 1
        else:
            depth -= 1
            if depth == 0:
                return m.start()
    return len(masked)


def skip_space(s: str, i: int) -> int:
    n = len(s)
    while i < n and s[i].isspace():
        i += 1
    return i


def split_top_level(code_s: str, masked_s: str, sep: str = ",") -> list[tuple[str, str]]:
    parts: list[tuple[str, str]] = []
    depth = 0
    start = 0
    for i, c in enumerate(masked_s):
        if c in "({[":
            depth += 1
        elif c in ")}]":
            depth -= 1
        elif c == sep and depth == 0:
            parts.append((code_s[start:i], masked_s[start:i]))
            start = i + 1
    parts.append((code_s[start:], masked_s[start:]))
    out = []
    for c, m in parts:
        if c.strip():
            out.append((c.strip(), m.strip()))
    return out


_STRING_LIT = re.compile(r'^"((?:[^"\\]|\\.)*)"$')
_CONST_DECL = re.compile(
    r"\b(?:static\s+final|final\s+static)\s+(?:String|int|long|double|float|boolean|Integer|Long|Double)\s+(\w+)\s*=")
_NUM_LIT = re.compile(r"-?\d[\d_]*(?:\.\d+)?(?:[eE][+-]?\d+)?[LlDdFf]?")


def unescape_java(s: str) -> str:
    return s.replace('\\"', '"').replace("\\\\", "\\")


class JavaSource:
    def __init__(self, rel: str, text: str):
        self.rel = rel
        self.text = text
        self.code, self.masked = mask_java(text)
        self.nl = line_index(text)
        self.stem = Path(rel).stem
        self._raw_consts: dict[str, tuple[str, str]] | None = None

    def line(self, offset: int) -> int:
        return line_of(self.nl, offset)

    def raw_constants(self) -> dict[str, tuple[str, str]]:
        if self._raw_consts is None:
            consts: dict[str, tuple[str, str]] = {}
            for m in _CONST_DECL.finditer(self.masked):
                end = self.masked.find(";", m.end())
                if end == -1:
                    continue
                consts.setdefault(m.group(1), (self.code[m.end():end].strip(), self.masked[m.end():end].strip()))
            self._raw_consts = consts
        return self._raw_consts


class Repo:
    def __init__(self, root: Path):
        self.root = root
        self._sources: dict[str, JavaSource] = {}
        self._main_java: list[str] | None = None
        self._global_consts: dict[str, tuple[JavaSource, str]] | None = None

    def rel(self, p: Path) -> str:
        return p.relative_to(self.root).as_posix()

    def exists(self, rel: str) -> bool:
        return (self.root / rel).exists()

    def text(self, rel: str) -> str:
        return read_text(self.root / rel)

    def java(self, rel: str) -> JavaSource:
        src = self._sources.get(rel)
        if src is None:
            src = JavaSource(rel, self.text(rel))
            self._sources[rel] = src
        return src

    def main_java(self) -> list[str]:
        if self._main_java is None:
            files = []
            for top in ("kelta-worker", "kelta-ai", "kelta-auth", "kelta-mcp", "kelta-gateway",
                        "kelta-platform", "kelta-modules"):
                base = self.root / top
                if not base.exists():
                    continue
                for p in base.rglob("*.java"):
                    r = self.rel(p)
                    if "/src/main/java/" in r and "/node_modules/" not in r:
                        files.append(r)
            self._main_java = sorted(files)
        return self._main_java

    def global_constants(self) -> dict[str, tuple[JavaSource, str]]:
        """``ClassStem.NAME`` -> (source, NAME) over every main Java file."""
        if self._global_consts is None:
            g: dict[str, tuple[JavaSource, str]] = {}
            for rel in self.main_java():
                src = self.java(rel)
                for name in src.raw_constants():
                    g.setdefault(f"{src.stem}.{name}", (src, name))
            self._global_consts = g
        return self._global_consts

    # Constant resolution ---------------------------------------------------------------------

    def resolve_const(self, src: JavaSource, name: str, depth: int = 0) -> str | None:
        if depth > 8:
            return None
        if "." in name:
            entry = self.global_constants().get(".".join(name.split(".")[-2:]))
            if entry is not None:
                return self.resolve_const(entry[0], entry[1], depth + 1)
            name = name.split(".")[-1]
        raw = src.raw_constants().get(name)
        if raw is None:
            # Unqualified constant inherited/imported statically: try a unique global match.
            hits = [v for k, v in self.global_constants().items() if k.endswith("." + name)]
            if len(hits) == 1:
                return self.resolve_const(hits[0][0], hits[0][1], depth + 1)
            return None
        return self.resolve_expr(src, raw[0], raw[1], depth + 1)

    def resolve_expr(self, src: JavaSource, code_e: str, masked_e: str, depth: int = 0) -> str | None:
        pieces = split_top_level(code_e, masked_e, "+")
        if not pieces:
            return None
        out = []
        for c, _m in pieces:
            c = c.strip()
            while c.startswith("(") and c.endswith(")"):
                c = c[1:-1].strip()
            lit = _STRING_LIT.match(c)
            if lit:
                out.append(unescape_java(lit.group(1)))
                continue
            if _NUM_LIT.fullmatch(c):
                out.append(re.sub(r"[LlDdFf]$", "", c.replace("_", "")))
                continue
            if c in ("true", "false"):
                out.append(c)
                continue
            if re.fullmatch(r"[A-Za-z_][\w.]*", c):
                v = self.resolve_const(src, c, depth)
                if v is None:
                    return None
                out.append(v)
                continue
            return None
        return "".join(out)

    def resolve_strings(self, src: JavaSource, code_v: str, masked_v: str) -> list[str]:
        """An annotation value -> its strings: ``"a"``, ``{"a","b"}``, CONST, ``"a" + CONST``.
        Unresolvable elements come back as ``<unresolved:EXPR>``."""
        code_v = code_v.strip()
        masked_v = masked_v.strip()
        if masked_v.startswith("{"):
            close = match_bracket(masked_v, 0)
            code_v, masked_v = code_v[1:close], masked_v[1:close]
        out = []
        for c, m in split_top_level(code_v, masked_v, ","):
            v = self.resolve_expr(src, c, m)
            if v is None:
                warn(f"{src.rel}: unresolved annotation value {squash(c)!r}")
                v = f"<unresolved:{squash(c)}>"
            out.append(v)
        return out


def service_of(rel: str) -> str:
    parts = rel.split("/")
    top = parts[0]
    simple = {"kelta-worker": "worker", "kelta-ai": "ai", "kelta-auth": "auth", "kelta-mcp": "mcp",
              "kelta-gateway": "gateway"}
    if top in simple:
        return simple[top]
    if top == "kelta-platform" and len(parts) > 2 and parts[1] == "runtime":
        return f"runtime:{parts[2]}"
    if top == "kelta-modules" and len(parts) > 1:
        return f"module:{parts[1]}"
    return top


def annotation_args(src: JavaSource, name_end: int) -> tuple[str, str, int] | None:
    after = skip_space(src.masked, name_end)
    if after < len(src.masked) and src.masked[after] == "(":
        close = match_bracket(src.masked, after)
        return src.code[after + 1:close], src.masked[after + 1:close], close + 1
    return None


_ANNOT_NAME = re.compile(r"@[\w.]+")
_DECL_STOP = re.compile(r"[({;=]")


def declaration_after(src: JavaSource, frm: int) -> tuple[str, int]:
    """Declaration head following an annotation ending at ``frm`` (skipping further
    annotations), up to its first ``( { ;`` or ``=``."""
    masked = src.masked
    i = skip_space(masked, frm)
    while i < len(masked) and masked[i] == "@":
        m = _ANNOT_NAME.match(masked, i)
        if not m:
            break
        i = skip_space(masked, m.end())
        if i < len(masked) and masked[i] == "(":
            i = skip_space(masked, match_bracket(masked, i) + 1)
    m = _DECL_STOP.search(masked, i)
    stop = m.start() if m else len(masked)
    return masked[i:stop], stop


_TYPE_RE = re.compile(r"\b(class|interface|record|enum)\s+([A-Z]\w*)\b")


class TypeDecl:
    def __init__(self, kind: str, name: str, kw: int, open_: int, close: int, header: str):
        self.kind, self.name, self.kw, self.open, self.close, self.header = kind, name, kw, open_, close, header
        self.mapping: tuple[list[str], list[str]] | None = None


def type_decls(src: JavaSource) -> list[TypeDecl]:
    out = []
    for m in _TYPE_RE.finditer(src.masked):
        before = src.masked[:m.start()].rstrip()
        if before.endswith("."):
            continue
        open_ = src.masked.find("{", m.end())
        if open_ == -1:
            continue
        semi = src.masked.find(";", m.end())
        if semi != -1 and semi < open_ and m.group(1) != "record":
            continue
        out.append(TypeDecl(m.group(1), m.group(2), m.start(), open_, match_bracket(src.masked, open_),
                            src.masked[m.start():open_]))
    return out


def innermost_type(types: list[TypeDecl], offset: int) -> TypeDecl | None:
    best = None
    for t in types:
        if t.open < offset < t.close and (best is None or t.open > best.open):
            best = t
    return best


def method_body(src: JavaSource, name: str, start: int = 0, end: int | None = None) -> tuple[str, int] | None:
    """Code body (with braces) and offset of the first method ``name(...) {`` in range."""
    pat = re.compile(r"\b" + re.escape(name) + r"\s*\([^;{]*?\)\s*(?:throws\s+[\w.,\s]+)?\{")
    m = pat.search(src.masked, start, end if end is not None else len(src.masked))
    if not m:
        return None
    open_ = m.end() - 1
    close = match_bracket(src.masked, open_)
    return src.code[open_:close + 1], m.start()


_CALL_NAME = re.compile(r"\b([A-Za-z_]\w*)\s*\(")
_THROWS = re.compile(r"throws\s+[\w.,\s<>]+?(?=\{)")
_NOT_METHODS = {"if", "for", "while", "switch", "catch", "synchronized", "try", "return", "new", "super", "this"}


def enclosing_method_span(src: JavaSource, offset: int) -> tuple[str, int, int] | None:
    """(name, body ``{`` offset, body ``}`` offset) of the innermost method or constructor whose
    body contains ``offset``."""
    best = None
    masked = src.masked
    for m in _CALL_NAME.finditer(masked, 0, offset):
        name = m.group(1)
        if name in _NOT_METHODS or re.search(r"\bnew\s+$", masked[max(0, m.start() - 8):m.start()]):
            continue
        close_p = match_bracket(masked, m.end() - 1)
        j = skip_space(masked, close_p + 1)
        mt = _THROWS.match(masked, j)
        if mt:
            j = mt.end()
        if j < len(masked) and masked[j] == "{" and j < offset:
            close_b = match_bracket(masked, j)
            if offset < close_b:
                best = (name, j, close_b)
    return best


def enclosing_method(src: JavaSource, offset: int) -> str | None:
    """Name of the innermost method or constructor whose body contains ``offset``."""
    span = enclosing_method_span(src, offset)
    return span[0] if span else None


def returned_string(repo: Repo, src: JavaSource, body: str) -> tuple[str | None, str | None]:
    """First ``return <expr>;`` of a body -> (resolved string, raw expression)."""
    _code, masked = mask_java(body)
    m = re.search(r"\breturn\b", masked)
    if not m:
        return None, None
    end = masked.find(";", m.end())
    expr_c, expr_m = body[m.end():end].strip(), masked[m.end():end].strip()
    return repo.resolve_expr(src, expr_c, expr_m), squash(expr_c)


# ---------------------------------------------------------------------------------------------
# YAML / properties helpers
# ---------------------------------------------------------------------------------------------

def find_placeholder_end(s: str, start: int) -> int:
    """``s[start:start+2] == '${'`` -> index of its matching ``}``."""
    depth = 0
    i = start
    while i < len(s):
        if s.startswith("${", i) or s.startswith("#{", i):  # #{...} = SpEL inside a default
            depth += 1
            i += 2
            continue
        if s[i] == "}":
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return len(s)


_ENV_NAME = re.compile(r"[A-Z][A-Z0-9_]*")


def parse_placeholder_value(value) -> dict:
    """``${A:${B:x}}`` -> {envVars:[A,B], default:'x', propertyRefs:[]}. Non-string -> literal."""
    if not isinstance(value, str):
        return {"envVars": [], "propertyRefs": [], "default": value, "expression": None}
    if "${" not in value:
        return {"envVars": [], "propertyRefs": [], "default": value, "expression": None}
    envs: list[str] = []
    props: list[str] = []

    def walk(expr: str) -> str | None:
        """Parse one ``${name:default}``; returns the innermost literal default."""
        inner = expr[2:-1]
        depth = 0
        cut = None
        i = 0
        while i < len(inner):
            if inner.startswith("${", i) or inner.startswith("#{", i):
                depth += 1
                i += 2
                continue
            if inner[i] == "}":
                depth -= 1
            elif inner[i] == ":" and depth == 0:
                cut = i
                break
            i += 1
        name = inner if cut is None else inner[:cut]
        dflt = None if cut is None else inner[cut + 1:]
        (envs if _ENV_NAME.fullmatch(name) else props).append(name)
        if dflt is None:
            return None
        if dflt.startswith("${") and find_placeholder_end(dflt, 0) == len(dflt) - 1:
            return walk(dflt)
        collect(dflt)
        return dflt

    def collect(text: str) -> None:
        i = text.find("${")
        while i != -1:
            j = find_placeholder_end(text, i)
            walk(text[i:j + 1])
            i = text.find("${", j + 1)

    whole = value.startswith("${") and find_placeholder_end(value, 0) == len(value) - 1
    if whole:
        dflt = walk(value)
        return {"envVars": envs, "propertyRefs": props, "default": dflt, "expression": None}
    collect(value)
    return {"envVars": envs, "propertyRefs": props, "default": None, "expression": value}


def yaml_leaves(text: str) -> list[tuple[str, object, int]]:
    """Flatten a YAML document to (dotted key, value, line). Sequences of scalars stay as lists;
    sequences of mappings are expanded with ``[i]``."""
    out: list[tuple[str, object, int]] = []
    for doc in yaml.compose_all(text):
        if doc is None:
            continue
        stack = [(doc, "")]

        def walk(node, prefix):
            if isinstance(node, yaml.MappingNode):
                for k, v in node.value:
                    key = str(k.value)
                    walk(v, f"{prefix}.{key}" if prefix else key)
            elif isinstance(node, yaml.SequenceNode):
                if all(isinstance(x, yaml.ScalarNode) for x in node.value):
                    out.append((prefix, [x.value for x in node.value], node.start_mark.line + 1))
                else:
                    for i, x in enumerate(node.value):
                        walk(x, f"{prefix}[{i}]")
            elif isinstance(node, yaml.ScalarNode):
                val = node.value
                if node.tag.endswith(":null") or (node.style is None and val in ("", "~", "null")):
                    val = None if node.style is None and val in ("~", "null") else val
                out.append((prefix, val, node.start_mark.line + 1))

        for node, prefix in stack:
            walk(node, prefix)
    return out


def properties_leaves(text: str) -> list[tuple[str, str, int]]:
    out = []
    for i, line in enumerate(text.split("\n"), 1):
        s = line.strip()
        if not s or s.startswith("#") or s.startswith("!"):
            continue
        m = re.match(r"([^=:\s]+)\s*[=:]\s*(.*)$", s)
        if m:
            out.append((m.group(1), m.group(2), i))
    return out


def md_table_rows(text: str, start_heading: str | None = None, stop_at_heading: bool = True) -> list[tuple[list[str], int]]:
    lines = text.split("\n")
    in_section = start_heading is None
    rows = []
    for i, line in enumerate(lines, 1):
        if start_heading is not None and line.startswith("#"):
            if line.strip() == start_heading:
                in_section = True
                continue
            if in_section and stop_at_heading and line.startswith("## "):
                break
        if not in_section or not line.startswith("|"):
            continue
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if all(re.fullmatch(r":?-+:?", c) for c in cells if c):
            continue
        rows.append((cells, i))
    return rows


def backticked(cell: str) -> list[str]:
    return re.findall(r"`([^`]+)`", cell)


# ---------------------------------------------------------------------------------------------
# 1. endpoints (+ gateway routes)
# ---------------------------------------------------------------------------------------------

_MAPPING_RE = re.compile(r"@(Get|Post|Put|Patch|Delete|Request)Mapping\b")
_HTTP = ("GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS")


def parse_mapping_attrs(repo: Repo, src: JavaSource, verb: str, args_c: str, args_m: str) -> tuple[list[str], list[str]]:
    paths: list[str] = []
    methods: list[str] = [] if verb == "REQUEST" else [verb]
    for c, m in split_top_level(args_c, args_m, ","):
        named = re.match(r"^(\w+)\s*=\s*", m)
        key = named.group(1) if named else "value"
        vc = c[named.end():] if named else c
        vm = m[named.end():] if named else m
        if key in ("value", "path"):
            paths.extend(repo.resolve_strings(src, vc, vm))
        elif key == "method":
            methods.extend(re.findall(r"\b(GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS)\b", vc))
    if not paths:
        paths.append("")
    return paths, methods


def join_path(base: str, sub: str) -> str:
    def clean(p: str) -> str:
        p = re.sub(r"\$\{[^:}]+:([^}]*)\}", r"\1", p)
        # {name:regex} -> {name}; regexes can contain braces, so scan.
        out = []
        i = 0
        while i < len(p):
            if p[i] == "{":
                depth, j = 0, i
                while j < len(p):
                    if p[j] == "{":
                        depth += 1
                    elif p[j] == "}":
                        depth -= 1
                        if depth == 0:
                            break
                    j += 1
                inner = p[i + 1:j]
                name = inner.split(":", 1)[0]
                out.append("{" + name + "}")
                i = j + 1
                continue
            out.append(p[i])
            i += 1
        return "".join(out)

    parts = [clean(base), clean(sub)]
    parts = [p if p.startswith("/") else "/" + p for p in parts if p]
    path = re.sub(r"/+", "/", "".join(parts))
    if len(path) > 1:
        path = path.rstrip("/") or "/"
    return path or "/"


def collapse_catch_all(paths: list[str]) -> tuple[list[str], int]:
    bases = [p[:-3] for p in paths if p.endswith("/**")]
    kept = []
    dropped = 0
    for p in paths:
        if not p.endswith("/**") and any(
                p.startswith(b + "/") and re.fullmatch(r"(/\{\w+\})+", p[len(b):]) for b in bases):
            dropped += 1
            continue
        kept.append(p)
    return kept, dropped


def extract_java_mappings(repo: Repo, rel: str) -> list[dict]:
    src = repo.java(rel)
    if "Mapping" not in src.masked:
        return []
    types = type_decls(src)
    method_mappings = []
    for m in _MAPPING_RE.finditer(src.masked):
        verb = m.group(1).upper()
        ann = annotation_args(src, m.end())
        args_c, args_m, end = ann if ann else ("", "", m.end())
        head, at = declaration_after(src, end)
        if re.search(r"\b(class|interface|record|enum)\b", head):
            declared = sorted((t for t in types if t.kw >= end), key=lambda t: t.kw)
            if declared:
                declared[0].mapping = parse_mapping_attrs(repo, src, verb, args_c, args_m)
        else:
            method_mappings.append((m.start(), verb, args_c, args_m, head, at))
    out = []
    for start, verb, args_c, args_m, head, at in method_mappings:
        paths, methods = parse_mapping_attrs(repo, src, verb, args_c, args_m)
        t = innermost_type(types, start)
        handler = head.strip().split()[-1] if head.strip() else ""
        base_paths, base_methods = t.mapping if (t and t.mapping) else ([""], [])
        meths = methods or base_methods or ["ANY"]
        joined = [join_path(b, p) for b in base_paths for p in paths]
        joined = list(dict.fromkeys(joined))
        kept, dropped = collapse_catch_all(joined)
        for path in kept:
            for meth in dict.fromkeys(meths):
                out.append({
                    "method": meth,
                    "path": path,
                    "controller": t.name if t else "",
                    "javaMethod": handler,
                    "file": rel,
                    "line": src.line(start),
                    "collapsedDepthVariants": dropped if path.endswith("/**") else 0,
                })
    return out


def parse_endpoint_index(repo: Repo) -> dict[tuple[str, str, str], int]:
    rel = "docs/authoring/endpoints.md"
    if not repo.exists(rel):
        return {}
    out = {}
    for i, line in enumerate(repo.text(rel).split("\n"), 1):
        m = re.match(r"^\| (GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|ANY) \| `([^`]+)` \| (\w+) \|", line)
        if m:
            out[(m.group(3), m.group(1), norm_path(m.group(2)))] = i
    return out


def norm_path(p: str) -> str:
    return re.sub(r"\{[^}/]+\}", "{}", p)


AUTH_FRAMEWORK_ENDPOINTS = [
    # (marker regex in kelta-auth main code, method, path, note)
    (r"OAuth2AuthorizationServerConfigurer", "GET", "/oauth2/authorize", "Spring Authorization Server authorization endpoint"),
    (r"OAuth2AuthorizationServerConfigurer", "POST", "/oauth2/authorize", "Spring Authorization Server authorization endpoint (consent POST)"),
    (r"OAuth2AuthorizationServerConfigurer", "POST", "/oauth2/token", "Spring Authorization Server token endpoint"),
    (r"OAuth2AuthorizationServerConfigurer", "GET", "/oauth2/jwks", "Spring Authorization Server JWK set"),
    (r"OAuth2AuthorizationServerConfigurer", "POST", "/oauth2/revoke", "Spring Authorization Server token revocation"),
    (r"OAuth2AuthorizationServerConfigurer", "POST", "/oauth2/introspect", "Spring Authorization Server token introspection"),
    (r"OAuth2AuthorizationServerConfigurer", "GET", "/.well-known/oauth-authorization-server", "OAuth 2.0 authorization server metadata"),
    (r"\.oidc\(", "GET", "/.well-known/openid-configuration", "OIDC provider configuration"),
    (r"\.oidc\(", "GET", "/userinfo", "OIDC UserInfo endpoint (also POST)"),
    (r"\.oidc\(", "POST", "/userinfo", "OIDC UserInfo endpoint"),
    (r"logoutEndpoint\(", "GET", "/connect/logout", "OIDC RP-initiated logout (also POST)"),
    (r"logoutEndpoint\(", "POST", "/connect/logout", "OIDC RP-initiated logout"),
    (r'loginProcessingUrl\("/login"\)', "POST", "/login", "form login processing URL"),
    (r"\.oauth2Login\(", "GET", "/oauth2/authorization/{registrationId}", "OIDC federation: redirect to upstream IdP"),
    (r"\.oauth2Login\(", "GET", "/login/oauth2/code/{registrationId}", "OIDC federation: upstream IdP callback"),
    (r"\.saml2Login\(", "GET", "/saml2/authenticate/{registrationId}", "SAML federation: AuthnRequest initiation"),
    (r"\.saml2Login\(", "POST", "/login/saml2/sso/{registrationId}", "SAML federation: assertion consumer service"),
    (r"\.saml2Logout\(", "POST", "/logout/saml2/slo", "SAML single logout (also GET)"),
    (r"\.saml2Metadata\(", "GET", "/saml2/metadata/{registrationId}", "SAML SP metadata"),
]


def extract_endpoints(repo: Repo) -> tuple[list[dict], dict]:
    items: list[dict] = []
    roots = {
        "worker": ["kelta-worker/", "kelta-platform/runtime/runtime-core/"],
        "ai": ["kelta-ai/"],
        "auth": ["kelta-auth/"],
        "mcp": ["kelta-mcp/"],
        "gateway": ["kelta-gateway/"],
    }
    extra_roots = ["kelta-platform/runtime/", "kelta-modules/"]
    for rel in repo.main_java():
        svc = None
        for s, prefixes in roots.items():
            if any(rel.startswith(p) for p in prefixes):
                svc = s
                break
        if svc is None and any(rel.startswith(p) for p in extra_roots):
            svc = service_of(rel)
        if svc is None:
            continue
        for m in extract_java_mappings(repo, rel):
            module = service_of(rel)
            items.append({
                "type": "endpoint",
                "source": "spring-mapping",
                "service": svc,
                "module": module if module != svc else None,
                **m,
            })

    # Gateway WebSocket handler mappings.
    for rel in repo.main_java():
        if not rel.startswith("kelta-gateway/"):
            continue
        src = repo.java(rel)
        for m in re.finditer(r'SimpleUrlHandlerMapping\(\s*Map\.of\(\s*"([^"]+)"\s*,\s*(\w+)', src.code):
            items.append({"type": "endpoint", "source": "websocket-handler-mapping", "service": "gateway",
                          "module": None, "method": "GET", "path": m.group(1), "controller": src.stem,
                          "javaMethod": m.group(2), "file": rel, "line": src.line(m.start()),
                          "collapsedDepthVariants": 0})

    # kelta-auth framework endpoints (Spring Authorization Server / Security filters, no annotation).
    auth_files = [r for r in repo.main_java() if r.startswith("kelta-auth/")]
    for marker, meth, path, note in AUTH_FRAMEWORK_ENDPOINTS:
        hit = None
        for rel in auth_files:
            src = repo.java(rel)
            mm = re.search(marker, src.code)
            if mm:
                hit = (rel, src.line(mm.start()))
                break
        if hit:
            items.append({"type": "endpoint", "source": "framework-inferred", "inferred": True, "service": "auth",
                          "module": None, "method": meth, "path": path, "controller": None, "javaMethod": None,
                          "file": hit[0], "line": hit[1], "note": note, "collapsedDepthVariants": 0})

    # Gateway static routes.
    routes = extract_gateway_routes(repo)
    static_prefixes = [(r["routeId"], r["path"][:-3] if r["path"].endswith("/**") else r["path"])
                       for r in routes if r["path"]]

    index = parse_endpoint_index(repo)
    matched_index: set[tuple[str, str, str]] = set()
    for it in items:
        key = (it["service"], it["method"], norm_path(it["path"]))
        hit = key in index
        if not hit and it["method"] == "ANY":
            hit = (it["service"], "ANY", key[2]) in index
        it["publicIndex"] = hit
        if hit:
            matched_index.add(key)
        if it["service"] in ("worker", "ai"):
            route = None
            for rid, prefix in sorted(static_prefixes, key=lambda x: -len(x[1])):
                if it["path"] == prefix or it["path"].startswith(prefix + "/"):
                    route = rid
                    break
            it["staticRoute"] = route
        else:
            it["staticRoute"] = None

    # Assign ids; disambiguate collisions with controller.method.
    for it in items:
        it["id"] = f"endpoint:{it['service']}:{it['method']} {it['path']}"
    counts: dict[str, int] = {}
    for it in items:
        counts[it["id"]] = counts.get(it["id"], 0) + 1
    for it in items:
        if counts[it["id"]] > 1:
            it["id"] += f" ({it['controller']}.{it['javaMethod']})"
    seen: dict[str, int] = {}
    for it in sorted(items, key=lambda x: (x["id"], x["file"], x["line"] or 0)):
        n = seen.get(it["id"], 0)
        seen[it["id"]] = n + 1
        if n:
            it["id"] += f" #{n + 1}"

    items.extend(routes)
    unmatched_index = sorted(f"{k[1]} {k[2]} ({k[0]})" for k in index if k not in matched_index)
    meta = {
        "endpointIndexRows": len(index),
        "endpointIndexRowsMatched": len(index) - len(unmatched_index),
        "endpointIndexRowsUnmatched": unmatched_index,
    }
    return items, meta


def extract_gateway_routes(repo: Repo) -> list[dict]:
    out = []
    rc = "kelta-gateway/src/main/java/io/kelta/gateway/service/RouteConfigService.java"
    if repo.exists(rc):
        src = repo.java(rc)
        start = src.code.find("STATIC_ROUTES = {")
        end = src.code.find("};", start)
        checks = {}
        cstart = src.code.find("COLLECTION_CHECKED_STATIC_ROUTES = Map.ofEntries(")
        if cstart != -1:
            open_ = src.code.find("(", cstart)
            body = src.code[open_:match_bracket(src.masked, open_) + 1]
            for m in re.finditer(
                    r'Map\.entry\(\s*"([^"]+)",\s*new StaticCollectionCheck\(\s*(true|false),\s*(?:"(\w+)"|null)'
                    r'(?:,\s*Pattern\.compile\("((?:[^"\\]|\\.)*)"\))?\s*\)\)', body):
                checks[m.group(1)] = {"includeReads": m.group(2) == "true", "writePermission": m.group(3),
                                      "exemptPattern": m.group(4)}
        if start != -1:
            for m in re.finditer(r'\{\s*"([^"]+)",\s*"([^"]+)",\s*"([^"]*)"\s*\}', src.code[start:end]):
                out.append({"type": "route", "id": f"route:gateway:{m.group(1)}", "source": "STATIC_ROUTES",
                            "service": "gateway", "routeId": m.group(1), "path": m.group(2), "target": "worker",
                            "collectionName": m.group(3), "collectionCheck": checks.get(m.group(1)),
                            "file": rc, "line": src.line(start + m.start())})
    ri = "kelta-gateway/src/main/java/io/kelta/gateway/config/RouteInitializer.java"
    if repo.exists(ri):
        src = repo.java(ri)
        for m in re.finditer(r'new RouteDefinition\(\s*"([^"]+)",\s*"([^"]+)",\s*(\w+)', src.code):
            rid = m.group(1).removeprefix("static-")
            out.append({"type": "route", "id": f"route:gateway:{rid}", "source": "RouteInitializer",
                        "service": "gateway", "routeId": rid, "path": m.group(2),
                        "target": re.sub(r"(ServiceUrl|CollectorUrl|Url)$", "", m.group(3)),
                        "collectionName": None, "collectionCheck": None, "file": ri, "line": src.line(m.start())})
    gy = "kelta-gateway/src/main/resources/application.yml"
    if repo.exists(gy):
        lists = {}
        for key, val, line in yaml_leaves(repo.text(gy)):
            for name in ("unauthenticated-paths", "public-paths", "anonymous-only-public-paths"):
                if key == f"kelta.gateway.security.{name}" and isinstance(val, str):
                    lists[name] = ([p.strip() for p in val.split(",") if p.strip()], line)
        for r in out:
            prefix = r["path"][:-3] if r["path"].endswith("/**") else r["path"]
            r["unauthenticatedPrefixes"] = sorted(p for p in lists.get("unauthenticated-paths", ([], 0))[0]
                                                  if p == prefix or p.startswith(prefix + "/"))
            r["publicReadPrefixes"] = sorted(p for p in lists.get("public-paths", ([], 0))[0]
                                             if p == prefix or p.startswith(prefix + "/"))
        for name, (paths, line) in sorted(lists.items()):
            out.append({"type": "route", "id": f"route:gateway:path-list:{name}", "source": "application.yml",
                        "service": "gateway", "routeId": None, "path": None, "target": None,
                        "pathList": paths, "collectionName": None, "collectionCheck": None,
                        "file": gy, "line": line})
    return out


# ---------------------------------------------------------------------------------------------
# 2. system-collections
# ---------------------------------------------------------------------------------------------

SYS_DIR = "kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/model/system"


def extract_system_collections(repo: Repo) -> tuple[list[dict], dict]:
    base = repo.root / SYS_DIR
    if not base.exists():
        return [], {"note": "system collection directory not found"}
    order: dict[tuple[str, str], int] = {}
    defs = f"{SYS_DIR}/SystemCollectionDefinitions.java"
    if repo.exists(defs):
        src = repo.java(defs)
        body = method_body(src, "all")
        if body:
            for i, m in enumerate(re.finditer(r"definitions\.add\(\s*(\w+)\.(\w+)\(\)\s*\)", body[0])):
                order[(m.group(1), m.group(2))] = i
    items = []
    for p in sorted(base.glob("*SystemCollections.java")):
        rel = repo.rel(p)
        src = repo.java(rel)
        for m in re.finditer(r"public\s+static\s+CollectionDefinition\s+(\w+)\s*\(\s*\)\s*\{", src.masked):
            open_ = m.end() - 1
            close = match_bracket(src.masked, open_)
            body_c, body_m = src.code[open_:close + 1], src.masked[open_:close + 1]
            b = re.search(r'\b(readOnlySystemBuilder|systemBuilder)\(\s*"([^"]+)"\s*,\s*"([^"]*)"\s*,\s*"([^"]+)"\s*\)',
                          body_c)
            if not b:
                warn(f"{rel}: {m.group(1)}() has no recognisable system builder call")
                continue
            name = b.group(2)
            ro = b.group(1) == "readOnlySystemBuilder"
            if re.search(r"\.readOnly\(\s*true\s*\)", body_c):
                ro = True
            fields = []
            for fm in re.finditer(r"\.addField\(", body_m):
                seg = body_c[fm.end():fm.end() + 200]
                fn = re.match(r'\s*FieldDefinition\.\w+\(\s*"([^"]+)"', seg)
                fields.append(fn.group(1) if fn else None)
            disp = re.search(r'\.displayFieldName\(\s*"([^"]+)"', body_c)
            key = (p.stem, m.group(1))
            items.append({
                "id": f"system-collection:{name}",
                "name": name,
                "displayName": b.group(3),
                "tableName": b.group(4),
                "areaClass": p.stem,
                "factoryMethod": m.group(1),
                "readOnly": ro,
                "tenantScoped": not re.search(r"\.tenantScoped\(\s*false\s*\)", body_c),
                "displayField": disp.group(1) if disp else None,
                "explicitFieldCount": len(fields),
                "builderAuditFieldCount": 4,
                "fieldCount": len(fields) + 4,
                "explicitFields": [f for f in fields if f],
                "serverOnlyFieldCount": len(re.findall(r"\.withServerOnly\(\s*true", body_c)),
                "registeredInAll": key in order,
                "registrationOrder": order.get(key),
                "file": rel,
                "line": src.line(m.start()),
            })
    doc = "docs/authoring/system-collections.md"
    documented = set()
    if repo.exists(doc):
        for cells, _ln in md_table_rows(repo.text(doc), "## Collections"):
            names = backticked(cells[0])
            if names:
                documented.add(names[0])
    for it in items:
        it["inReferenceDoc"] = it["name"] in documented
    names = {it["name"] for it in items}
    meta = {
        "registeredInAll": len(order),
        "unregisteredFactories": sorted(it["id"] for it in items if not it["registeredInAll"]),
        "referenceDocRows": len(documented),
        "inDocNotInCode": sorted(documented - names),
    }
    return items, meta


# ---------------------------------------------------------------------------------------------
# 3. flow-handlers (+ state types, trigger types)
# ---------------------------------------------------------------------------------------------

def extract_flow_handlers(repo: Repo) -> tuple[list[dict], dict]:
    items = []
    construct_sites: dict[str, list[str]] = {}
    for rel in repo.main_java():
        src = repo.java(rel)
        for m in re.finditer(r"\bnew\s+([A-Z]\w*ActionHandler)\s*\(", src.code):
            construct_sites.setdefault(m.group(1), []).append(f"{rel}:{src.line(m.start())}")

    # Accepted resources documented in docs/authoring/flows.md.
    documented, retired = set(), set()
    doc = "docs/authoring/flows.md"
    if repo.exists(doc):
        text = repo.text(doc)
        sec = re.search(r"### All accepted resources([\s\S]*?)(?=\n## |\n### `)", text)
        if sec:
            documented = set(re.findall(r"^- `([A-Z_]+)`", sec.group(1), re.M))
            r = re.search(r"retired resources([\s\S]*?)(?:\n\n|$)", sec.group(1))
            if r:
                # Tokens in the "retired resources" sentence, minus the accepted ones it points to.
                retired = set(re.findall(r"`([A-Z_]+)`", r.group(1))) - documented

    for rel in repo.main_java():
        src = repo.java(rel)
        if "ActionHandler" not in src.masked:
            continue
        for t in type_decls(src):
            if t.kind != "class" or re.search(r"\babstract\b", src.masked[max(0, t.kw - 40):t.kw]):
                continue
            impl = re.search(r"\bimplements\b([^{]*)", t.header)
            if not impl or not re.search(r"\bActionHandler\b", impl.group(1)):
                continue
            body = method_body(src, "getActionTypeKey", t.open, t.close)
            key, raw = (None, None)
            if body:
                key, raw = returned_string(repo, src, body[0])
            module = service_of(rel)
            items.append({
                "id": f"flow-handler:{key or t.name}",
                "type": "action-handler",
                "actionKey": key,
                "actionKeyExpression": None if key else raw,
                "dynamicKey": key is None,
                "class": t.name,
                "module": module,
                "registeredBy": sorted({s.split(":")[0].rsplit("/", 1)[-1].removesuffix(".java")
                                        for s in construct_sites.get(t.name, [])}),
                "constructedAt": sorted(construct_sites.get(t.name, [])),
                "inFlowsDoc": bool(key and key in documented),
                "retiredPerFlowsDoc": bool(key and key in retired),
                "hasDescriptor": method_body(src, "getDescriptor", t.open, t.close) is not None,
                "file": rel,
                "line": src.line(t.kw),
            })
        # Anonymous implementations (`new ActionHandler() { ... }`).
        for ordinal, m in enumerate(re.finditer(r"\bnew\s+ActionHandler\s*\(\s*\)\s*\{", src.masked), 1):
            open_ = m.end() - 1
            close = match_bracket(src.masked, open_)
            body = method_body(src, "getActionTypeKey", open_, close)
            key, raw = returned_string(repo, src, body[0]) if body else (None, None)
            t = innermost_type(type_decls(src), m.start())
            encl = t.name if t else src.stem
            items.append({
                "id": f"flow-handler:anonymous:{encl}#{ordinal}",
                "type": "action-handler",
                "actionKey": key,
                "actionKeyExpression": None if key else raw,
                "dynamicKey": key is None,
                "class": f"{encl}$anonymous",
                "module": service_of(rel),
                "registeredBy": [encl],
                "constructedAt": [f"{rel}:{src.line(m.start())}"],
                "inFlowsDoc": bool(key and key in documented),
                "retiredPerFlowsDoc": bool(key and key in retired),
                "hasDescriptor": False,
                "file": rel,
                "line": src.line(m.start()),
            })

    # State types (FlowDefinitionParser switch) with their executor classes.
    parser = "kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/flow/FlowDefinitionParser.java"
    exec_dir = repo.root / "kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/flow/executor"
    executors = {p.stem: repo.rel(p) for p in exec_dir.glob("*StateExecutor.java")} if exec_dir.exists() else {}
    if repo.exists(parser):
        src = repo.java(parser)
        for m in re.finditer(r'case\s+"(\w+)"\s*->\s*(?:new\s+StateDefinition\.)?(\w+)', src.code):
            name = m.group(1)
            ex = executors.get(f"{name}StateExecutor")
            items.append({
                "id": f"flow-state:{name}",
                "type": "state-type",
                "stateType": name,
                "class": f"StateDefinition.{name}State",
                "executor": f"{name}StateExecutor" if ex else None,
                "executorFile": ex,
                "module": "runtime:runtime-core",
                "file": parser,
                "line": src.line(m.start()),
            })

    # Trigger types (flows.flowType enum in the system collection definition).
    auto = f"{SYS_DIR}/AutomationSystemCollections.java"
    if repo.exists(auto):
        src = repo.java(auto)
        m = re.search(r'requiredString\(\s*"flowType"[\s\S]*?withEnumValues\(\s*List\.of\(([^)]*)\)', src.code)
        if m:
            for v in re.finditer(r'"(\w+)"', m.group(1)):
                items.append({
                    "id": f"flow-trigger:{v.group(1)}",
                    "type": "trigger-type",
                    "triggerType": v.group(1),
                    "module": "runtime:runtime-core",
                    "file": auto,
                    "line": src.line(m.start(1) + v.start()),
                })
    keys = {it["actionKey"] for it in items if it["type"] == "action-handler" and it["actionKey"]}
    meta = {
        "flowsDocAcceptedResources": sorted(documented),
        "flowsDocRetired": sorted(retired),
        "inFlowsDocNotFoundInCode": sorted((documented | retired) - keys),
    }
    return items, meta


# ---------------------------------------------------------------------------------------------
# 4. scheduled-jobs
# ---------------------------------------------------------------------------------------------

def extract_scheduled_jobs(repo: Repo, prop_index: dict[tuple[str, str], str]) -> list[dict]:
    items = []
    ordinals: dict[str, int] = {}
    for rel in repo.main_java():
        src = repo.java(rel)
        svc = service_of(rel)
        types = None
        if "@Scheduled" in src.masked:
            types = type_decls(src)
            for m in re.finditer(r"@Scheduled\b", src.masked):
                ann = annotation_args(src, m.end())
                attrs: dict[str, str] = {}
                end = m.end()
                if ann:
                    args_c, args_m, end = ann
                    for c, mm in split_top_level(args_c, args_m, ","):
                        named = re.match(r"^(\w+)\s*=\s*", mm)
                        k = named.group(1) if named else "cron"
                        v = c[named.end():] if named else c
                        vm = mm[named.end():] if named else mm
                        res = repo.resolve_expr(src, v, vm)
                        attrs[k] = res if res is not None else squash(v)
                head, _at = declaration_after(src, end)
                method = head.strip().split()[-1] if head.strip() else None
                t = innermost_type(types, m.start())
                trig = next((k for k in ("cron", "fixedDelayString", "fixedDelay", "fixedRateString", "fixedRate")
                             if k in attrs), None)
                expr = attrs.get(trig) if trig else None
                ph = parse_placeholder_value(expr) if isinstance(expr, str) else None
                prop = ph["propertyRefs"][0] if ph and ph["propertyRefs"] else None
                items.append({
                    "id": f"scheduled-job:{svc}:{t.name if t else src.stem}.{method}",
                    "type": "spring-scheduled",
                    "service": svc,
                    "class": t.name if t else src.stem,
                    "method": method,
                    "trigger": {"cron": "cron", "fixedDelayString": "fixedDelay", "fixedDelay": "fixedDelay",
                                "fixedRateString": "fixedRate", "fixedRate": "fixedRate"}.get(trig),
                    "expression": expr,
                    "propertyKey": prop,
                    "defaultValue": ph["default"] if ph and prop else None,
                    "propertyId": prop_index.get((svc, prop)) if prop else None,
                    "attributes": dict(sorted(attrs.items())),
                    "file": rel,
                    "line": src.line(m.start()),
                })
        # Hand-rolled periodic loops / delayed tasks on executors.
        for m in re.finditer(r"\.\s*(scheduleAtFixedRate|scheduleWithFixedDelay|schedule)\s*\(", src.masked):
            call = m.group(1)
            if call == "schedule" and not re.search(r"ScheduledExecutorService|TaskScheduler", src.masked):
                continue
            open_ = src.masked.find("(", m.start())
            close = match_bracket(src.masked, open_)
            args = squash(src.code[open_ + 1:close])
            if len(args) > 160:
                args = args[:157] + "..."
            if types is None:
                types = type_decls(src)
            t = innermost_type(types, m.start())
            encl = enclosing_method(src, m.start())
            cls = t.name if t else src.stem
            base_id = f"scheduled-job:{svc}:{cls}.{encl}#{call}"
            ordinal = ordinals.get(base_id, 0) + 1
            ordinals[base_id] = ordinal
            items.append({
                "id": base_id if ordinal == 1 else f"{base_id}#{ordinal}",
                "type": "periodic-executor" if call != "schedule" else "delayed-task",
                "service": svc,
                "class": cls,
                "method": encl,
                "trigger": call,
                "expression": args,
                "propertyKey": None,
                "defaultValue": None,
                "propertyId": None,
                "attributes": {},
                "file": rel,
                "line": src.line(m.start()),
            })
    return items


# ---------------------------------------------------------------------------------------------
# 5. nats-subjects (+ JetStream streams)
# ---------------------------------------------------------------------------------------------

def nats_match(pattern: str, subject: str) -> bool:
    p = pattern.split(".")
    s = subject.split(".")
    for i, tok in enumerate(p):
        if tok == ">":
            return len(s) > i
        if i >= len(s):
            return False
        if tok != "*" and tok != s[i]:
            return False
    return len(p) == len(s)


def iso_duration(expr: str) -> str:
    m = re.fullmatch(r"Duration\.of(Days|Hours|Minutes|Seconds)\((\d+)\)", expr)
    if not m:
        return expr
    unit, n = m.group(1), m.group(2)
    return f"P{n}D" if unit == "Days" else f"PT{n}{unit[0]}"


def subject_family(s: str) -> str:
    s = re.sub(r"\.<.*$", "", s)
    s = re.sub(r"(\.[*>])+$", "", s)
    return s.rstrip(".")


_PUBLISH_CALL = re.compile(r"\bpublish\w*\s*\(")
_LOCAL_NAME = re.compile(r"[a-z]\w*")
_ASSIGNED_TO = re.compile(r"\b([a-z]\w*)\s*=\s*(?:[\w.]+\.)?$")


def subject_prefix(repo: Repo, src: JavaSource, code_e: str, masked_e: str, scope: tuple[int, int],
                   depth: int = 0) -> tuple[str, bool]:
    """Leading constant text of a subject expression and whether that is the whole subject:
    ``PREFIX + tenantId + "."`` -> (``kelta.x.``, False). A local variable in first position is
    followed to its last assignment inside ``scope`` (start, end offsets)."""
    out = ""
    for i, (c, m) in enumerate(split_top_level(code_e, masked_e, "+")):
        while c.startswith("(") and c.endswith(")"):
            c, m = c[1:-1].strip(), m[1:-1].strip()
        if _LOCAL_NAME.fullmatch(c):
            if i > 0 or depth > 2:
                return out, False
            last = None
            for a in re.finditer(r"\b" + re.escape(c) + r"\s*=(?!=)", src.masked[scope[0]:scope[1]]):
                last = a
            if last is None:
                return out, False
            start = scope[0] + last.end()
            end = src.masked.find(";", start)
            v, whole = subject_prefix(repo, src, src.code[start:end], src.masked[start:end],
                                      (scope[0], start), depth + 1)
            out += v
            if not whole:
                return out, False
            continue
        v = repo.resolve_expr(src, c, m)
        if v is None:
            return out, False
        out += v
    return out, True


def event_carriers(repo: Repo, src: JavaSource, create_at: int) -> list[str]:
    """Subject families an event built by the ``createEvent(`` call at ``create_at`` is published
    on: ``publish…(subject, createEvent(…))``, or ``var = createEvent(…)`` then
    ``publish…(subject, var)`` in the same method. Empty when no publish is found or the
    subject has no constant ``kelta.`` prefix."""
    span = enclosing_method_span(src, create_at)
    if span is None:
        return []
    _name, b0, b1 = span
    masked, code = src.masked, src.code
    create_open = masked.find("(", create_at)
    create_close = match_bracket(masked, create_open)
    subjects: list[tuple[str, str, int]] = []  # (code, masked, offset) of each subject argument
    enclosing = None
    for p in _PUBLISH_CALL.finditer(masked, b0, create_at):
        po = p.end() - 1
        if match_bracket(masked, po) > create_at:
            enclosing = (po, match_bracket(masked, po))
    if enclosing is not None:
        args = split_top_level(code[enclosing[0] + 1:enclosing[1]], masked[enclosing[0] + 1:enclosing[1]])
        if len(args) >= 2 and "createEvent" not in args[0][1]:
            subjects.append((args[0][0], args[0][1], enclosing[0]))
    else:
        var = _ASSIGNED_TO.search(masked, b0, create_at)
        if var is not None:
            for p in _PUBLISH_CALL.finditer(masked, create_close, b1):
                po = p.end() - 1
                pc = match_bracket(masked, po)
                args = split_top_level(code[po + 1:pc], masked[po + 1:pc])
                if len(args) >= 2 and any(a[0] == var.group(1) for a in args[1:]):
                    subjects.append((args[0][0], args[0][1], po))
    families = set()
    for code_e, masked_e, at in subjects:
        prefix, whole = subject_prefix(repo, src, code_e, masked_e, (b0, at))
        if not whole:
            prefix = prefix[:prefix.rfind(".") + 1]
        if prefix.startswith("kelta."):
            families.add(subject_family(prefix))
    return sorted(families)


def extract_nats(repo: Repo) -> tuple[list[dict], dict]:
    streams = []
    ji = "kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/JetStreamInitializer.java"
    if repo.exists(ji):
        src = repo.java(ji)
        for m in re.finditer(r'ensureStream\(\s*\w+\s*,\s*"(\w+)"\s*,\s*List\.of\(([^)]*)\)\s*,\s*([^;]*?)\)\s*;',
                             src.code):
            streams.append({
                "id": f"nats-stream:{m.group(1)}",
                "type": "jetstream-stream",
                "name": m.group(1),
                "subjects": re.findall(r'"([^"]+)"', m.group(2)),
                "maxAge": iso_duration(squash(m.group(3))),
                "file": ji,
                "line": src.line(m.start()),
            })
    namespaces = sorted({s.split(".")[1] for st in streams for s in st["subjects"] if s.count(".") >= 1})
    ns_re = re.compile(r'"(kelta\.(?:' + "|".join(map(re.escape, namespaces or ["record"])) + r')(?:\.[^"\s]*)?)"')

    fams: dict[str, dict] = {}

    def fam(name: str) -> dict:
        return fams.setdefault(name, {"patterns": set(), "roles": set(), "publishers": set(), "subscribers": [],
                                      "eventTypeSites": set(), "carriedOn": set(), "first": None})

    for rel in repo.main_java():
        if rel == ji:
            continue
        src = repo.java(rel)
        if "kelta." not in src.code:
            continue
        svc = service_of(rel)
        sub_spans = []
        for m in re.finditer(r'EventSubscription\.(\w+)\(\s*"([^"]+)"\s*,\s*"([^"]+)"(?:\s*,\s*"([^"]+)")?', src.code):
            sub_spans.append((m.start(), m.end()))
            f = fam(subject_family(m.group(3)))
            f["patterns"].add(m.group(3))
            f["roles"].add("subscribe")
            f["subscribers"].append({"service": svc, "consumer": m.group(2), "factory": m.group(1),
                                     "queueGroup": m.group(4), "pattern": m.group(3),
                                     "file": rel, "line": src.line(m.start())})
            f["first"] = f["first"] or (rel, src.line(m.start()))
        for m in ns_re.finditer(src.code):
            lit = m.group(1)
            if any(a <= m.start() < b for a, b in sub_spans):
                continue
            before = src.code[max(0, m.start() - 120):m.start()]
            const = re.search(r"String\s+(\w+)\s*=\s*$", before)
            is_event_type = re.search(r"createEvent\(\s*$", before) is not None
            is_publish = re.search(r"\bpublish\w*\(\s*$", before) is not None
            is_subject_const = bool(const and "SUBJECT" in const.group(1))
            wildcard_or_prefix = lit.endswith(".") or lit.endswith(".*") or lit.endswith(".>")
            if not (is_event_type or is_publish or is_subject_const or wildcard_or_prefix):
                continue
            f = fam(subject_family(lit))
            f["patterns"].add(lit)
            if is_event_type:
                f["roles"].add("event-type")
                f["eventTypeSites"].add(f"{rel}:{src.line(m.start())}")
                # An event type is not a subject: record the subjects the event is published on.
                carriers = event_carriers(repo, src, src.masked.rfind("createEvent", 0, m.start()))
                if not carriers:
                    warn(f"{rel}:{src.line(m.start())}: no publish subject found for event type {lit!r}")
                f["carriedOn"].update(carriers)
            elif lit.endswith(".*") or lit.endswith(".>"):
                f["roles"].add("subscribe-pattern")
                f["publishers"].add(f"{rel}:{src.line(m.start())}")
            else:
                f["roles"].add("publish")
                f["publishers"].add(f"{rel}:{src.line(m.start())}")
            f["first"] = f["first"] or (rel, src.line(m.start()))

    # CLAUDE.md Messaging table.
    table: dict[str, tuple[str, int]] = {}
    if repo.exists("CLAUDE.md"):
        for cells, ln in md_table_rows(repo.text("CLAUDE.md"), "## Messaging — NATS subjects"):
            subs = backticked(cells[0])
            if subs and subs[0].startswith("kelta."):
                table[subject_family(subs[0])] = (subs[0], ln)

    items = []
    for name, f in fams.items():
        roles = sorted(f["roles"])
        subject_evidence = roles != ["event-type"]
        # Streams come from subjects. A family known only as an event type takes the streams of
        # the subjects its events are published on (carriedOn), never a match of the type string.
        subjects = [name] if subject_evidence else sorted(f["carriedOn"])
        covering = sorted(st["name"] for st in streams
                          if any(nats_match(p, s + ".x") or nats_match(p, s) for p in st["subjects"] for s in subjects))
        items.append({
            "id": f"nats-subject:{name}",
            "type": "subject-family",
            "family": name,
            "patterns": sorted(f["patterns"]),
            "roles": roles,
            "subjectEvidence": subject_evidence,
            "publishSites": sorted(f["publishers"]),
            "subscribers": sorted(f["subscribers"], key=lambda s: (s["service"], s["consumer"], s["file"], s["line"])),
            "eventTypeSites": sorted(f["eventTypeSites"]),
            "carriedOn": sorted(f["carriedOn"]),
            "streams": covering,
            "noStream": not covering,
            "inClaudeMdTable": name in table,
            "claudeMdPattern": table.get(name, (None,))[0],
            "file": f["first"][0] if f["first"] else None,
            "line": f["first"][1] if f["first"] else None,
        })
    claude_streams = set()
    if repo.exists("CLAUDE.md"):
        claude_streams = set(re.findall(r"`(KELTA_[A-Z_]+)`", repo.text("CLAUDE.md")))
    for st in streams:
        st["inClaudeMd"] = st["name"] in claude_streams
    items.extend(streams)
    meta = {
        "claudeMdTableRows": len(table),
        "claudeMdOnly": sorted(v[0] for k, v in table.items() if k not in fams),
        "codeFamiliesNotInClaudeMd": sorted(k for k, f in fams.items()
                                            if k not in table and f["roles"] != {"event-type"}),
        "claudeMdStreamsNotInCode": sorted(claude_streams - {s["name"] for s in streams}),
    }
    return items, meta


# ---------------------------------------------------------------------------------------------
# 6. properties
# ---------------------------------------------------------------------------------------------

SPRING_STANDARD_ROOTS = {"server", "spring", "management", "logging", "info", "debug", "trace"}


def config_files(repo: Repo) -> list[str]:
    out = []
    for top in ("kelta-worker", "kelta-ai", "kelta-auth", "kelta-mcp", "kelta-gateway", "kelta-platform",
                "kelta-modules"):
        base = repo.root / top
        if not base.exists():
            continue
        for p in base.rglob("*"):
            r = repo.rel(p)
            if "/src/main/resources/" not in r or "/node_modules/" in r:
                continue
            if re.fullmatch(r"application(-[\w-]+)?\.(ya?ml|properties)", p.name):
                out.append(r)
    return sorted(out)


def getenv_reads(repo: Repo, src: JavaSource) -> list[tuple[str, str | None, int]]:
    """``System.getenv("X")``, ``System.getenv().get("X")`` and
    ``System.getenv().getOrDefault("X", d)`` -> (X, default, offset). A name that does not
    resolve to a constant, or a read of the whole environment, is a warning."""
    out = []
    masked, code = src.masked, src.code
    for m in re.finditer(r"\bSystem\.getenv\s*\(", masked):
        open_ = m.end() - 1
        close = match_bracket(masked, open_)
        args = split_top_level(code[open_ + 1:close], masked[open_ + 1:close])
        dflt = None
        if not args:
            g = re.match(r"\s*\.\s*(get|getOrDefault)\s*\(", masked[close + 1:])
            if not g:
                warn(f"{src.rel}:{src.line(m.start())}: System.getenv() read of the whole environment")
                continue
            o2 = close + 1 + g.end() - 1
            c2 = match_bracket(masked, o2)
            args = split_top_level(code[o2 + 1:c2], masked[o2 + 1:c2])
            if g.group(1) == "getOrDefault" and len(args) > 1:
                dflt = repo.resolve_expr(src, args[1][0], args[1][1])
        name = repo.resolve_expr(src, args[0][0], args[0][1]) if args else None
        if name is None or not _ENV_NAME.fullmatch(name):
            warn(f"{src.rel}:{src.line(m.start())}: unresolved System.getenv name")
            continue
        out.append((name, dflt, m.start()))
    return out


def extract_properties(repo: Repo) -> tuple[list[dict], dict]:
    items: dict[str, dict] = {}
    by_service_key: dict[tuple[str, str], list[str]] = {}
    for rel in config_files(repo):
        svc = service_of(rel)
        name = Path(rel).name
        pm = re.match(r"application-([\w-]+)\.", name)
        profile = pm.group(1) if pm else None
        text = repo.text(rel)
        leaves = properties_leaves(text) if name.endswith(".properties") else yaml_leaves(text)
        for key, val, line in leaves:
            root = key.split(".", 1)[0].split("[", 1)[0]
            ph = parse_placeholder_value(val if not isinstance(val, list) else ",".join(val))
            standard = root in SPRING_STANDARD_ROOTS
            pid = f"property:{svc}{'@' + profile if profile else ''}:{key}"
            items[pid] = {
                "id": pid,
                "service": svc,
                "profile": profile,
                "key": key,
                "namespace": "spring-standard" if standard else ("kelta" if root == "kelta" else "custom"),
                "rawValue": val,
                "default": ph["default"] if not isinstance(val, list) else val,
                "envVars": ph["envVars"],
                "propertyRefs": ph["propertyRefs"],
                "declaredIn": "config-file",
                "javaRefs": [],
                "file": rel,
                "line": line,
            }
            by_service_key.setdefault((svc, key), []).append(pid)

    # Java references to kelta.* keys: ${kelta...} placeholders, getProperty("kelta..."),
    # @ConditionalOnProperty and @ConfigurationProperties prefixes. Java reads of a bare
    # environment variable (@Value("${ENV:…}"), System.getenv) are collected as env_refs.
    refs: list[tuple[str, str, str | None, str, int, str]] = []  # (svc, key, default, rel, line, how)
    # (svc, ENV, envVars of the chain, default, rel, line, how)
    env_refs: list[tuple[str, str, list[str], str | None, str, int, str]] = []
    for rel in repo.main_java():
        src = repo.java(rel)
        svc = service_of(rel)
        env_refs.extend((svc, name, [name], dflt, rel, src.line(at), "System.getenv")
                        for name, dflt, at in getenv_reads(repo, src))
        if "kelta." not in src.code:
            continue
        code = src.code
        # @Value("...") resolved as a string expression first ("${k:" + DEFAULT + "}" is common).
        value_spans = []
        for m in re.finditer(r"@Value\b", src.masked):
            ann = annotation_args(src, m.end())
            if not ann:
                continue
            value_spans.append((m.start(), ann[2]))
            for v in repo.resolve_strings(src, ann[0], ann[1]):
                i = v.find("${")
                while i != -1:
                    j = find_placeholder_end(v, i)
                    ph = parse_placeholder_value(v[i:j + 1])
                    if ph["envVars"] and _ENV_NAME.fullmatch(v[i + 2:j].split(":", 1)[0]):
                        env_refs.append((svc, ph["envVars"][0], ph["envVars"], ph["default"], rel,
                                         src.line(m.start()), "@Value"))
                    i = v.find("${", j + 1)
                i = v.find("${kelta.")
                while i != -1:
                    j = find_placeholder_end(v, i)
                    ph = parse_placeholder_value(v[i:j + 1])
                    key = ph["propertyRefs"][0] if ph["propertyRefs"] else None
                    if key:
                        refs.append((svc, key, ph["default"], rel, src.line(m.start()), "@Value"))
                    i = v.find("${kelta.", j + 1)
        for m in re.finditer(r"\$\{(kelta\.[A-Za-z0-9_.\-\[\]]+)", code):
            if any(a <= m.start() < b for a, b in value_spans):
                continue
            end = find_placeholder_end(code, m.start())
            ph = parse_placeholder_value(code[m.start():end + 1])
            refs.append((svc, m.group(1), ph["default"], rel, src.line(m.start()), "placeholder"))
        for m in re.finditer(r'\bget(?:Required)?Property\(\s*"(kelta\.[^"]+)"(?:\s*,\s*[\w.]+\s*,\s*"([^"]*)")?', code):
            refs.append((svc, m.group(1), m.group(2), rel, src.line(m.start()), "Environment.getProperty"))
        for m in re.finditer(r"@ConditionalOnProperty\b", src.masked):
            ann = annotation_args(src, m.end())
            if not ann:
                continue
            args = ann[0]
            prefix = re.search(r'prefix\s*=\s*"([^"]+)"', args)
            names = re.search(r'(?:name|value)\s*=\s*(\{[^}]*\}|"[^"]*")', args) or re.match(r'\s*("[^"]*"|\{[^}]*\})', args)
            hv = re.search(r'havingValue\s*=\s*"([^"]*)"', args)
            if names:
                for n in re.findall(r'"([^"]+)"', names.group(1)):
                    key = f"{prefix.group(1)}.{n}" if prefix else n
                    if key.startswith("kelta."):
                        refs.append((svc, key, hv.group(1) if hv else None, rel, src.line(m.start()),
                                     "@ConditionalOnProperty"))
        for m in re.finditer(r'@ConfigurationProperties\(\s*(?:(?:prefix|value)\s*=\s*)?"(kelta\.[^"]+)"', code):
            refs.append((svc, m.group(1) + ".*", None, rel, src.line(m.start()), "@ConfigurationProperties"))

    services = sorted({s for s, _k in by_service_key})
    for svc, key, dflt, rel, line, how in refs:
        site = f"{rel}:{line}"
        targets = []
        if svc.startswith("runtime:") or svc.startswith("module:"):
            for s in services:
                targets.extend(by_service_key.get((s, key), []))
        else:
            targets = list(by_service_key.get((svc, key), []))
            # runtime-core's packaged application.properties applies to its consumers.
            targets.extend(by_service_key.get(("runtime:runtime-core", key), []))
        if targets:
            for pid in targets:
                items[pid]["javaRefs"].append(f"{site} ({how})")
            continue
        owner = svc
        pid = f"property:{owner}:{key}"
        it = items.get(pid)
        if it is None:
            it = items[pid] = {
                "id": pid, "service": owner, "profile": None, "key": key, "namespace": "kelta",
                "rawValue": None, "default": dflt, "envVars": [], "propertyRefs": [],
                "declaredIn": "configuration-properties-prefix" if key.endswith(".*") else "java-only",
                "javaRefs": [], "file": rel, "line": line,
            }
            by_service_key.setdefault((owner, key), []).append(pid)
        if it["default"] is None and dflt is not None:
            it["default"] = dflt
        it["javaRefs"].append(f"{site} ({how})")
    # A bare environment variable read in Java is its own item, keyed by the variable name.
    for svc, name, env_vars, dflt, rel, line, how in env_refs:
        pid = f"property:{svc}:{name}"
        it = items.get(pid)
        if it is None:
            it = items[pid] = {
                "id": pid, "service": svc, "profile": None, "key": name, "namespace": "env",
                "rawValue": None, "default": dflt, "envVars": [], "propertyRefs": [],
                "declaredIn": "java-only", "javaRefs": [], "file": rel, "line": line,
            }
        if it["default"] is None and dflt is not None:
            it["default"] = dflt
        it["envVars"] = sorted(set(it["envVars"]) | set(env_vars), key=lambda e: (e != name, e))
        it["javaRefs"].append(f"{rel}:{line} ({how})")
    for it in items.values():
        it["javaRefs"] = sorted(set(it["javaRefs"]))
    out = list(items.values())
    meta = {
        "configFiles": config_files(repo),
        "byDeclaredIn": count_by(out, "declaredIn"),
        "byNamespace": count_by(out, "namespace"),
    }
    return out, meta


def property_index(props: list[dict]) -> dict[tuple[str, str], str]:
    idx: dict[tuple[str, str], str] = {}
    for p in sorted(props, key=lambda x: (x["profile"] is not None, x["id"])):
        idx.setdefault((p["service"], p["key"]), p["id"])
    return idx


def count_by(items: list[dict], field: str) -> dict:
    out: dict[str, int] = {}
    for it in items:
        v = it.get(field)
        k = str(v) if not isinstance(v, str) else v
        out[k] = out.get(k, 0) + 1
    return dict(sorted(out.items()))


# ---------------------------------------------------------------------------------------------
# 7. tables
# ---------------------------------------------------------------------------------------------

MIGRATION_DIR = "kelta-worker/src/main/resources/db/migration"


def strip_sql_comments(sql: str) -> str:
    sql = re.sub(r"/\*[\s\S]*?\*/", lambda m: blank(m.group()), sql)
    return re.sub(r"--[^\n]*", lambda m: blank(m.group()), sql)


def sql_name(raw: str) -> str:
    n = raw.replace('"', "").lower()
    return n[len("public."):] if n.startswith("public.") else n


AI_MIGRATION_DIR = "kelta-ai/src/main/resources/db/migration"


def extract_tables(repo: Repo, syscols: list[dict]) -> tuple[list[dict], dict]:
    """Tables from the worker's Flyway set (ids ``table:<name>``) and kelta-ai's own Flyway set
    (ids ``table:ai:<name>``; kelta-ai migrates its tables itself)."""
    items, meta = _extract_tables_dir(repo, syscols, MIGRATION_DIR, "worker", "table:")
    ai_items, ai_meta = _extract_tables_dir(repo, [], AI_MIGRATION_DIR, "ai", "table:ai:")
    meta["ai"] = {k: v for k, v in ai_meta.items()
                  if k not in ("systemCollectionTablesNotCreatedByMigrations", "excluded")}
    return items + ai_items, meta


def _extract_tables_dir(repo: Repo, syscols: list[dict], rel_dir: str, service: str,
                        id_prefix: str) -> tuple[list[dict], dict]:
    base = repo.root / rel_dir
    if not base.exists():
        return [], {"note": f"migration directory {rel_dir} not found"}

    def version(p: Path) -> tuple:
        m = re.match(r"V(\d+(?:[._]\d+)*)__", p.name)
        return tuple(int(x) for x in re.split(r"[._]", m.group(1))) if m else (10 ** 9,)

    files = sorted((p for p in base.glob("*.sql")), key=lambda p: (version(p), p.name))
    events: dict[str, list[dict]] = {}
    ident = r'((?:"?\w+"?\.)?"?\w+"?)'
    for p in files:
        rel = repo.rel(p)
        sql = strip_sql_comments(repo.text(rel))
        nl = line_index(sql)
        for m in re.finditer(r"\bCREATE\s+(?:UNLOGGED\s+)?TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?" + ident, sql, re.I):
            events.setdefault(sql_name(m.group(1)), []).append(
                {"op": "create", "file": rel, "line": line_of(nl, m.start())})
        for m in re.finditer(r"\bDROP\s+TABLE\s+(?:IF\s+EXISTS\s+)?([\w\".,\s]+?)(?:\s+CASCADE|\s+RESTRICT)?\s*;", sql, re.I):
            for raw in m.group(1).split(","):
                if raw.strip():
                    events.setdefault(sql_name(raw.strip()), []).append(
                        {"op": "drop", "file": rel, "line": line_of(nl, m.start())})
        for m in re.finditer(r"\bALTER\s+TABLE\s+(?:IF\s+EXISTS\s+)?(?:ONLY\s+)?" + ident + r"\s+RENAME\s+TO\s+" + ident,
                             sql, re.I):
            old, new = sql_name(m.group(1)), sql_name(m.group(2))
            ln = line_of(nl, m.start())
            events.setdefault(old, []).append({"op": "rename-out", "to": new, "file": rel, "line": ln})
            events.setdefault(new, []).append({"op": "rename-in", "from": old, "file": rel, "line": ln})
    order = {repo.rel(p): i for i, p in enumerate(files)}
    by_table: dict[str, list[str]] = {}
    for sc in syscols:
        by_table.setdefault(sc["tableName"].lower(), []).append(sc["name"])
    items = []
    for name, evs in events.items():
        evs.sort(key=lambda e: (order.get(e["file"], 0), e["line"]))
        created = [e for e in evs if e["op"] in ("create", "rename-in")]
        if not created:
            continue  # dropped/renamed away but never created in the current migration set
        alive = True
        for e in evs:
            if e["op"] in ("create", "rename-in"):
                alive = True
            elif e["op"] in ("drop", "rename-out"):
                alive = False
        first = created[0]
        items.append({
            "id": f"{id_prefix}{name}",
            "name": name,
            "service": service,
            "createdIn": Path(first["file"]).name,
            "createdBy": first["op"],
            "dropped": not alive,
            "droppedIn": next((Path(e["file"]).name for e in reversed(evs) if e["op"] == "drop"), None) if not alive else None,
            "renamedTo": next((e["to"] for e in reversed(evs) if e["op"] == "rename-out"), None) if not alive else None,
            "history": [{k: (Path(v).name if k == "file" else v) for k, v in e.items()} for e in evs],
            "systemCollections": sorted(by_table.get(name, [])),
            "file": first["file"],
            "line": first["line"],
        })
    table_names = {i["name"] for i in items if not i["dropped"]}
    meta = {
        "migrationFiles": len(files),
        "migrationHead": files[-1].name if files else None,
        "systemCollectionTablesNotCreatedByMigrations": sorted(
            f"{sc['name']} -> {sc['tableName']}" for sc in syscols if sc["tableName"].lower() not in table_names),
        "excluded": "db/migration-archive (off the classpath, superseded by V1__baseline)",
    }
    return items, meta


# ---------------------------------------------------------------------------------------------
# 8. error-codes
# ---------------------------------------------------------------------------------------------

ERRORS_DOC = "kelta-marketing/src/content/docs/api/errors.md"
ERROR_SOURCE_ROOTS = (
    "kelta-gateway/", "kelta-worker/", "kelta-ai/", "kelta-auth/",
    "kelta-platform/runtime/runtime-core/", "kelta-platform/runtime/runtime-jsonapi/",
    "kelta-platform/runtime/runtime-module-schema/",
)
GENERIC_CODE_NAMES = {"nullable", "type", "pattern", "minValue", "maxValue", "minLength", "maxLength", "enum",
                      "picklist", "unique", "immutable", "systemMaintained", "reference"}


def extract_error_codes(repo: Repo) -> tuple[list[dict], dict]:
    if not repo.exists(ERRORS_DOC):
        return [], {"note": f"{ERRORS_DOC} not found"}
    rows = md_table_rows(repo.text(ERRORS_DOC), "## Codes")
    codes: list[tuple[str, str, str, int]] = []
    for cells, ln in rows:
        if len(cells) < 3 or cells[0] == "Code":
            continue
        for c in backticked(cells[0]):
            codes.append((c, cells[1], cells[2], ln))
    skipped: dict[str, str] = {}
    chk = "ci/doc-error-codes.ts"
    if repo.exists(chk):
        t = repo.text(chk)
        blk = re.search(r"export const SKIPPED[^{]*\{([\s\S]*?)\n\};", t)
        if blk:
            for m in re.finditer(r"^\s*(\w+):\s*\n?\s*(['\"])((?:\\.|(?!\2).)*)\2", blk.group(1), re.M | re.S):
                skipped[m.group(1)] = m.group(3)
    sources = [repo.java(r) for r in repo.main_java() if r.startswith(ERROR_SOURCE_ROOTS)]
    items = []
    all_codes = [(c, s, w, ln, True) for c, s, w, ln in codes] + \
                [(c, None, reason, None, False) for c, reason in skipped.items()]
    for code, status, when, ln, documented in all_codes:
        sites = []
        if code not in GENERIC_CODE_NAMES:
            # A Java string literal, or the code inside a hand-written JSON body (\"CODE\").
            for needle in (f'"{code}"', f'\\"{code}\\"'):
                for src in sources:
                    start = 0
                    while True:
                        i = src.code.find(needle, start)
                        if i == -1:
                            break
                        sites.append(f"{src.rel}:{src.line(i)}")
                        start = i + 1
            sites = sorted(set(sites))
        items.append({
            "id": f"error-code:{code}",
            "code": code,
            "httpStatus": status,
            "when": when if documented else None,
            "documented": documented,
            "skippedReason": None if documented else when,
            "throwSiteSearch": "skipped-generic-name" if code in GENERIC_CODE_NAMES else "string-literal",
            "throwSiteCount": None if code in GENERIC_CODE_NAMES else len(sites),
            "throwSites": None if code in GENERIC_CODE_NAMES else sorted(sites)[:25],
            "file": ERRORS_DOC if documented else chk,
            "line": ln,
        })
    meta = {"docRows": sum(1 for cells, _ in rows if cells and cells[0] != "Code" and backticked(cells[0])),
            "documentedCodes": len(codes), "skippedCodes": sorted(skipped),
            "documentedWithNoLiteralSite": sorted(i["code"] for i in items
                                                  if i["documented"] and i["throwSiteCount"] == 0)}
    return items, meta


# ---------------------------------------------------------------------------------------------
# 9. mcp-tools
# ---------------------------------------------------------------------------------------------

def extract_mcp_tools(repo: Repo) -> list[dict]:
    items = []
    markers = {"AdminTool": ("tool", "admin"), "UserTool": ("tool", "user"),
               "AdminResource": ("resource", "admin"), "UserResource": ("resource", "user"),
               "UserResourceTemplate": ("resource-template", "user")}
    for rel in repo.main_java():
        if not rel.startswith("kelta-mcp/"):
            continue
        src = repo.java(rel)
        for t in type_decls(src):
            impl = re.search(r"\bimplements\b([^{]*)", t.header)
            if not impl:
                continue
            ifaces = set(re.findall(r"\b(\w+)\b", impl.group(1)))
            for iface, (typ, toolset) in markers.items():
                if iface not in ifaces:
                    continue
                body_c = src.code[t.open:t.close]
                body_m = src.masked[t.open:t.close]
                name = None
                if typ == "tool":
                    b = re.search(r"Tool\.builder\(\)", body_m)
                    seg_start = b.start() if b else 0
                    nm = re.search(r"\.name\(\s*([^)]*?)\s*\)", body_c[seg_start:])
                    if nm:
                        expr = nm.group(1)
                        name = repo.resolve_expr(src, expr, mask_java(expr)[1])
                    title = re.search(r'\.title\(\s*"((?:[^"\\]|\\.)*)"\s*\)', body_c[seg_start:])
                    hints = re.search(r"ToolHints\.(\w+)\(([^)]*)\)", body_c)
                else:
                    nm = re.search(r"\.(uri|uriTemplate)\(\s*([^)]*?)\s*\)", body_c)
                    if nm:
                        expr = nm.group(2)
                        name = repo.resolve_expr(src, expr, mask_java(expr)[1])
                    title, hints = None, None
                    if name is None:
                        # Parameterised resource (`uri()` returns "prefix" + ctorArg): one item per
                        # `new Class("arg", ...)` bean construction in kelta-mcp.
                        ub = method_body(src, "uri", t.open, t.close)
                        prefix = re.search(r'return\s+"([^"]*)"\s*\+', ub[0]) if ub else None
                        if prefix:
                            for other in repo.main_java():
                                if not other.startswith("kelta-mcp/"):
                                    continue
                                o = repo.java(other)
                                for cm in re.finditer(r"\bnew\s+" + t.name + r'\(\s*"([^"]+)"', o.code):
                                    uri = prefix.group(1) + cm.group(1)
                                    items.append({
                                        "id": f"mcp-{typ}:{toolset}:{uri}", "type": typ, "toolset": toolset,
                                        "name": uri, "title": None, "hints": None, "class": t.name,
                                        "file": other, "line": o.line(cm.start()),
                                    })
                            continue
                items.append({
                    "id": f"mcp-{typ}:{toolset}:{name or t.name}",
                    "type": typ,
                    "toolset": toolset,
                    "name": name,
                    "title": unescape_java(title.group(1)) if title else None,
                    "hints": f"{hints.group(1)}({squash(hints.group(2))})" if hints else None,
                    "class": t.name,
                    "file": rel,
                    "line": src.line(t.kw),
                })
    cfg = "kelta-mcp/src/main/java/io/kelta/mcp/config/McpServerConfig.java"
    if repo.exists(cfg):
        src = repo.java(cfg)
        body = method_body(src, "pingTool")
        pname = None
        if body:
            nm = re.search(r'\.name\(\s*"([^"]+)"\s*\)', body[0])
            pname = nm.group(1) if nm else None
        for m in re.finditer(r'pingTool\(\s*"(\w+)"\s*\)', src.code):
            items.append({"id": f"mcp-tool:{m.group(1)}:{pname or 'ping'}", "type": "tool", "toolset": m.group(1),
                          "name": pname, "title": None, "hints": None, "class": "McpServerConfig#pingTool",
                          "file": cfg, "line": src.line(m.start())})
    return items


# ---------------------------------------------------------------------------------------------
# 10. field-types
# ---------------------------------------------------------------------------------------------

def enum_constants(src: JavaSource, enum_name: str) -> list[tuple[str, int, str | None]]:
    m = re.search(r"\benum\s+" + re.escape(enum_name) + r"\b[^{]*\{", src.masked)
    if not m:
        return []
    open_ = m.end() - 1
    close = match_bracket(src.masked, open_)
    body = src.masked[open_ + 1:close]
    # Constants end at the first top-level ';' (or the closing brace).
    depth = 0
    end = len(body)
    for i, c in enumerate(body):
        if c in "({[":
            depth += 1
        elif c in ")}]":
            depth -= 1
        elif c == ";" and depth == 0:
            end = i
            break
    out = []
    for c, _m in split_top_level(body[:end], body[:end], ","):
        nm = re.match(r"(?:@\w+(?:\([^)]*\))?\s*)*([A-Z][A-Z0-9_]*)\b", c)
        if not nm:
            continue
        off = open_ + 1 + body.find(c)
        # Javadoc immediately preceding (from the original text).
        before = src.text[:off].rstrip()
        doc = None
        if before.endswith("*/"):
            js = before.rfind("/**")
            if js != -1:
                doc = squash(re.sub(r"^\s*\*\s?", "", before[js + 3:-2], flags=re.M))
                doc = re.sub(r"\{@\w+\s+([^}]*)\}", r"\1", doc)
        out.append((nm.group(1), src.line(off), doc))
    return out


def extract_field_types(repo: Repo) -> list[dict]:
    rel = "kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/model/FieldType.java"
    if not repo.exists(rel):
        return []
    src = repo.java(rel)
    return [{"id": f"field-type:{n}", "name": n, "ordinal": i, "doc": d, "file": rel, "line": ln}
            for i, (n, ln, d) in enumerate(enum_constants(src, "FieldType"))]


# ---------------------------------------------------------------------------------------------
# 11. permissions (+ built-in profiles)
# ---------------------------------------------------------------------------------------------

def extract_permissions(repo: Repo) -> tuple[list[dict], dict]:
    rel = "kelta-worker/src/main/java/io/kelta/worker/listener/TenantProvisioningHook.java"
    if not repo.exists(rel):
        return [], {"note": "TenantProvisioningHook not found"}
    src = repo.java(rel)
    items = []
    m = re.search(r"ALL_PERMISSIONS\s*=\s*List\.of\(([^)]*)\)", src.code)
    perms = []
    if m:
        for p in re.finditer(r'"(\w+)"', m.group(1)):
            perms.append((p.group(1), src.line(m.start(1) + p.start())))
    profiles = []
    for pm in re.finditer(r'new\s+ProfileDef\(\s*"([^"]+)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*,\s*Set\.of\(([^)]*)\)\s*\)',
                          src.code):
        profiles.append((pm.group(1), unescape_java(pm.group(2)), re.findall(r'"(\w+)"', pm.group(3)),
                         src.line(pm.start())))
    granted: dict[str, list[str]] = {}
    for name, _d, ps, _l in profiles:
        for p in ps:
            granted.setdefault(p, []).append(name)
    # Where each permission is referenced in main code (string literal), excluding the seed list.
    ref_counts: dict[str, int] = {p: 0 for p, _ in perms}
    for r in repo.main_java():
        if r == rel:
            continue
        code = repo.java(r).code
        for p in ref_counts:
            ref_counts[p] += code.count(f'"{p}"')
    for p, ln in perms:
        items.append({"id": f"permission:{p}", "type": "system-permission", "name": p,
                      "grantedToProfiles": sorted(granted.get(p, [])),
                      "literalRefsElsewhere": ref_counts[p], "file": rel, "line": ln})
    for name, desc, ps, ln in profiles:
        items.append({"id": f"profile:{name}", "type": "built-in-profile", "name": name, "description": desc,
                      "permissions": sorted(ps), "file": rel, "line": ln})
    known = {p for p, _ in perms}
    unknown_refs: dict[str, str] = {}
    pat = re.compile(r'"((?:MANAGE|VIEW|MODIFY|CUSTOMIZE)_[A-Z_]+)"')
    for r in repo.main_java():
        src2 = repo.java(r)
        for mm in pat.finditer(src2.code):
            if mm.group(1) not in known:
                unknown_refs.setdefault(mm.group(1), f"{r}:{src2.line(mm.start())}")
    meta = {"permissionLikeLiteralsNotInAllPermissions": dict(sorted(unknown_refs.items())),
            "grantedButNotInAllPermissions": sorted(set(granted) - known)}
    return items, meta


# ---------------------------------------------------------------------------------------------
# 12. quotas
# ---------------------------------------------------------------------------------------------

def extract_quotas(repo: Repo) -> list[dict]:
    rel = "kelta-worker/src/main/java/io/kelta/worker/service/TenantTierQuotas.java"
    if not repo.exists(rel):
        return []
    src = repo.java(rel)
    keys = []
    for m in re.finditer(r'static\s+final\s+String\s+(KEY_\w+)\s*=\s*"([^"]+)"', src.code):
        keys.append((m.group(1), m.group(2), src.line(m.start())))
    defaults: dict[str, dict[str, str]] = {}
    for m in re.finditer(r"case\s+(\w+)\s*->\s*\{", src.masked):
        open_ = m.end() - 1
        body = src.code[open_:match_bracket(src.masked, open_)]
        for q in re.finditer(r"q\.put\(\s*(KEY_\w+)\s*,\s*([^;]+?)\)\s*;", body):
            v = squash(q.group(2))
            if _NUM_LIT.fullmatch(v):
                num = re.sub(r"[LlDdFf]$", "", v.replace("_", ""))
                val: object = float(num) if "." in num else int(num)
            elif v in ("true", "false"):
                val = v == "true"
            else:
                val = v  # e.g. Integer.MAX_VALUE
            defaults.setdefault(q.group(1), {})[m.group(1)] = val
    tiers = [t for t, _l, _d in enum_constants(src, "Tier")]
    usage: dict[str, list[str]] = {}
    for r in repo.main_java():
        if r == rel:
            continue
        code = repo.java(r).code
        for const, _k, _l in keys:
            if f"TenantTierQuotas.{const}" in code or re.search(r"\b" + const + r"\b", code):
                usage.setdefault(const, []).append(r)
    return [{"id": f"quota:{k}", "key": k, "constant": c, "tierDefaults": dict(sorted(defaults.get(c, {}).items())),
             "tiers": tiers, "referencedIn": sorted(usage.get(c, [])), "file": rel, "line": ln}
            for c, k, ln in keys]


# ---------------------------------------------------------------------------------------------
# 13. audit-events
# ---------------------------------------------------------------------------------------------

def extract_audit_events(repo: Repo) -> list[dict]:
    items = []
    sal = "kelta-worker/src/main/java/io/kelta/worker/service/SecurityAuditLogger.java"
    if repo.exists(sal):
        src = repo.java(sal)
        usage: dict[str, int] = {}
        for r in repo.main_java():
            code = repo.java(r).code
            for m in re.finditer(r"\bEventType\.([A-Z_]+)\b", code):
                usage[m.group(1)] = usage.get(m.group(1), 0) + 1
        for n, ln, _d in enum_constants(src, "EventType"):
            items.append({"id": f"audit-event:security-log:{n}", "type": "security-log-event", "name": n,
                          "source": "SecurityAuditLogger.EventType", "sink": "structured log (MDC security.event)",
                          "useSites": usage.get(n, 0), "file": sal, "line": ln})
    for rel in repo.main_java():
        src = repo.java(rel)
        for m in re.finditer(r'logSecurityEvent\(\s*"([A-Z_]+)"', src.code):
            items.append({"id": f"audit-event:{service_of(rel)}:{m.group(1)}", "type": "gateway-security-event",
                          "name": m.group(1), "source": f"{src.stem}.logSecurityEvent",
                          "sink": "structured log", "useSites": 1, "file": rel, "line": src.line(m.start())})
        for m in re.finditer(r'INSERT INTO security_audit_log', src.code):
            call_open = src.code.rfind("(", 0, m.start())
            close = match_bracket(src.masked, call_open) if call_open != -1 else m.end()
            seg = src.code[m.end():close]
            vals = re.findall(r'"([A-Z][A-Z_]{3,})"', seg)
            if vals:
                items.append({"id": f"audit-event:security-audit-log:{vals[0]}", "type": "security-audit-log-row",
                              "name": vals[0], "category": vals[1] if len(vals) > 1 else None,
                              "source": f"{src.stem} (INSERT INTO security_audit_log)", "sink": "security_audit_log table",
                              "useSites": 1, "file": rel, "line": src.line(m.start())})
    # Hand-written audit log lines: "security_event=NAME ..." literals (kelta-auth portal flows etc.).
    lines: dict[tuple[str, str], list[str]] = {}
    for rel in repo.main_java():
        src = repo.java(rel)
        if "security_event=" not in src.code:
            continue
        for m in re.finditer(r"security_event=([A-Z][A-Z0-9_]+)", src.code):
            lines.setdefault((service_of(rel), m.group(1)), []).append(f"{rel}:{src.line(m.start())}")
    for (svc, name), sites in lines.items():
        sites = sorted(sites)
        first_rel, first_line = sites[0].rsplit(":", 1)
        items.append({"id": f"audit-event:{svc}-log-line:{name}", "type": "security-log-line", "name": name,
                      "source": "security_event=<NAME> log literal", "sink": "structured log",
                      "useSites": len(sites), "sites": sites, "file": first_rel, "line": int(first_line)})
    # setup_audit_trail action vocabulary: the last migration that (re)defines chk_audit_action.
    base = repo.root / MIGRATION_DIR
    last = None
    if base.exists():
        def ver(p):
            mm = re.match(r"V(\d+)__", p.name)
            return int(mm.group(1)) if mm else 10 ** 9
        for p in sorted(base.glob("*.sql"), key=lambda p: (ver(p), p.name)):
            sql = strip_sql_comments(repo.text(repo.rel(p)))
            for m in re.finditer(r"chk_audit_action\s+CHECK\s*\(([\s\S]*?)\)\s*\)?\s*[;,\n]", sql):
                last = (repo.rel(p), sql, m)
    if last:
        rel, sql, m = last
        nl = line_index(sql)
        for v in sorted(set(re.findall(r"'([A-Z_]+)'", m.group(1)))):
            items.append({"id": f"audit-event:setup-audit:{v}", "type": "setup-audit-action", "name": v,
                          "source": "setup_audit_trail.chk_audit_action", "sink": "setup_audit_trail table",
                          "useSites": None, "file": rel, "line": line_of(nl, m.start())})
    return items


# ---------------------------------------------------------------------------------------------
# 14. credential-types
# ---------------------------------------------------------------------------------------------

def extract_credential_types(repo: Repo) -> list[dict]:
    items = []
    for rel in repo.main_java():
        src = repo.java(rel)
        if "CredentialType" not in src.masked:
            continue
        for t in type_decls(src):
            if t.kind != "class" or re.search(r"\babstract\b", src.masked[max(0, t.kw - 40):t.kw]):
                continue
            if not re.search(r"\b(?:implements|extends)\b[^{]*\b(?:CredentialType|AbstractCredentialType)\b", t.header):
                continue
            key = disp = None
            b = method_body(src, "getKey", t.open, t.close)
            if b:
                key, _raw = returned_string(repo, src, b[0])
            d = method_body(src, "getDisplayName", t.open, t.close)
            if d:
                disp, _raw = returned_string(repo, src, d[0])
            schema = None
            if key:
                for cand in repo.root.glob(f"kelta-platform/runtime/*/src/main/resources/credential-schemas/{key}.*"):
                    schema = repo.rel(cand)
            items.append({"id": f"credential-type:{key or t.name}", "key": key, "displayName": disp, "class": t.name,
                          "module": service_of(rel), "inputSchema": schema, "file": rel, "line": src.line(t.kw)})
    return items


# ---------------------------------------------------------------------------------------------
# 15. modules (kelta-modules/, compiled-in KeltaModules, module protocol)
# ---------------------------------------------------------------------------------------------

def extract_modules(repo: Repo) -> list[dict]:
    items = []
    base = repo.root / "kelta-modules"
    if base.exists():
        for manifest in sorted(base.glob("*/src/main/resources/kelta-module.json")):
            rel = repo.rel(manifest)
            data = json.loads(repo.text(rel))
            mod_dir = manifest.parents[3]
            hooks, services = [], []
            mc = data.get("moduleClass", "")
            cls_file = mod_dir / "src/main/java" / (mc.replace(".", "/") + ".java") if mc else None
            if cls_file and cls_file.exists():
                src = repo.java(repo.rel(cls_file))
                hooks = sorted(set(re.findall(r"\bnew\s+(\w+Hook)\s*\(", src.code)))
                services = sorted(set(re.findall(r"\b(\w+)\.class\b", src.code)))
            items.append({
                "id": f"module:{data.get('id')}",
                "type": "runtime-module",
                "moduleId": data.get("id"),
                "name": data.get("name"),
                "version": data.get("version"),
                "moduleClass": mc or None,
                "minPlatformVersion": data.get("minPlatformVersion"),
                "permissions": sorted(data.get("permissions", [])),
                "webhookHandlerKey": data.get("webhookHandlerKey"),
                "uiBundlePath": data.get("uiBundlePath"),
                "actionHandlers": sorted(a.get("key") for a in data.get("actionHandlers", [])),
                "collections": sorted(({"name": c.get("name"), "fieldCount": len(c.get("fields", []))}
                                       for c in data.get("collections", [])), key=lambda c: c["name"] or ""),
                "beforeSaveHooks": hooks,
                "services": services,
                "file": rel,
                "line": 1,
            })
        # External (out-of-process) modules built on the Rust module SDK: the manifest is code,
        # assembled with the `kelta_module::manifest` builder in `src/manifest.rs`.
        for manifest in sorted(base.glob("*/src/manifest.rs")):
            rel = repo.rel(manifest)
            code = repo.text(rel)
            mid = re.search(r'\bMODULE_ID\s*:\s*&str\s*=\s*"([^"]+)"', code)
            if not mid:
                continue  # the SDK's own builder (`sdk-rust`), not a module
            name = re.search(r'Manifest::new\(\s*\w+\s*,\s*"([^"]+)"', code)
            ui = re.search(r'\bUI_BUNDLE_PATH\s*:\s*&str\s*=\s*"([^"]+)"', code)
            hooks = re.findall(r'Hook::new\(\s*"([^"]+)"\s*,\s*\[([^\]]*)\]', code)
            items.append({
                "id": f"module:{mid.group(1)}",
                "type": "external-module",
                "moduleId": mid.group(1),
                "name": name.group(1) if name else None,
                "version": None,
                "moduleClass": None,
                "minPlatformVersion": None,
                "permissions": sorted(set(re.findall(r'\.(?:credential|system)\(\s*"([^"]+)"', code))),
                "webhookHandlerKey": "webhook" if re.search(r"\.webhook\(\)", code) else None,
                "uiBundlePath": ui.group(1) if ui else None,
                "actionHandlers": sorted(set(re.findall(r'Action::new\(\s*"([^"]+)"', code))),
                "collections": sorted(({"name": c, "fieldCount": None} for c in
                                       set(re.findall(r'CollectionSpec::new\(\s*(\w+)\s*,', code))),
                                      key=lambda c: c["name"]),
                "beforeSaveHooks": sorted(f"{target} {' '.join(e.strip().removeprefix('HookEvent::') for e in events.split(','))}"
                                          for target, events in hooks),
                "services": sorted(set(re.findall(r"\.(\w+)_service\(", code))),
                "routes": sorted(set(re.findall(r'Route::new\(\s*"([^"]+)"', code))),
                "schedules": sorted(set(re.findall(r'\.schedule\(\s*"([^"]+)"', code))),
                "file": rel,
                "line": 1,
            })
    # Compile-time KeltaModule implementations (platform modules and module classes).
    for rel in repo.main_java():
        src = repo.java(rel)
        if "KeltaModule" not in src.masked:
            continue
        for t in type_decls(src):
            if t.kind != "class" or not re.search(r"\bimplements\b[^{]*\bKeltaModule\b", t.header):
                continue
            if rel.startswith("kelta-modules/"):
                continue  # covered by its manifest above
            b = method_body(src, "getId", t.open, t.close)
            mid = returned_string(repo, src, b[0])[0] if b else None
            body = src.code[t.open:t.close]
            items.append({
                "id": f"module:compiled:{mid or t.name}",
                "type": "compiled-module",
                "moduleId": mid,
                "name": t.name,
                "version": None,
                "moduleClass": t.name,
                "minPlatformVersion": None,
                "permissions": [],
                "webhookHandlerKey": None,
                "uiBundlePath": None,
                "actionHandlers": sorted(set(re.findall(r"\bnew\s+(\w+ActionHandler)\s*\(", body))),
                "collections": [],
                "beforeSaveHooks": sorted(set(re.findall(r"\bnew\s+(\w+Hook)\s*\(", body))),
                "services": [],
                "file": rel,
                "line": src.line(t.kw),
            })
    oa = "docs/module-protocol/openapi.yaml"
    if repo.exists(oa):
        text = repo.text(oa)
        doc = yaml.safe_load(text)
        lines = text.split("\n")
        for path, ops in (doc.get("paths") or {}).items():
            path_line = next((i for i, l in enumerate(lines, 1) if l.rstrip() == f"  {path}:"
                              or l.rstrip() == f"  '{path}':" or l.rstrip() == f'  "{path}":'), None)
            for meth, op in ops.items():
                if meth.lower() not in ("get", "post", "put", "patch", "delete", "head", "options"):
                    continue
                opid = op.get("operationId")
                op_line = next((i for i, l in enumerate(lines, 1) if re.match(r"\s+operationId:\s*" + re.escape(opid or "") + r"\s*$", l)),
                               path_line) if opid else path_line
                items.append({
                    "id": f"module-protocol:{opid or meth.upper() + ' ' + path}",
                    "type": "protocol-operation",
                    "operationId": opid,
                    "method": meth.upper(),
                    "path": path,
                    "tags": sorted(op.get("tags", [])),
                    "summary": op.get("summary"),
                    "protocolVersion": (doc.get("info") or {}).get("version"),
                    "file": oa,
                    "line": op_line,
                })
    return items


# ---------------------------------------------------------------------------------------------
# Driver
# ---------------------------------------------------------------------------------------------

def git_head(root: Path) -> str | None:
    """HEAD of a git checkout or worktree (`.git` may be a file); None when `root` is not one."""
    try:
        out = subprocess.run(["git", "-C", str(root), "rev-parse", "HEAD"],
                             capture_output=True, text=True, check=True)
    except (OSError, subprocess.CalledProcessError):
        return None
    return out.stdout.strip() or None


def normalise(obj):
    if isinstance(obj, dict):
        return {k: normalise(v) for k, v in obj.items()}
    if isinstance(obj, list):
        return [normalise(v) for v in obj]
    if isinstance(obj, set):
        return sorted(normalise(v) for v in obj)
    return obj


def write_json(path: Path, data) -> None:
    path.write_text(json.dumps(normalise(data), indent=2, ensure_ascii=False, sort_keys=False) + "\n",
                    encoding="utf-8")


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--ref", required=True, help="Kelta checkout (read-only)")
    ap.add_argument("--out", required=True, help="output directory (sources/)")
    args = ap.parse_args(argv)
    root = Path(args.ref).resolve()
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    repo = Repo(root)

    results: dict[str, list[dict]] = {}
    checks: dict[str, dict] = {}

    props, checks["properties"] = extract_properties(repo)
    results["properties"] = props
    results["endpoints"], checks["endpoints"] = extract_endpoints(repo)
    results["system-collections"], checks["system-collections"] = extract_system_collections(repo)
    results["flow-handlers"], checks["flow-handlers"] = extract_flow_handlers(repo)
    results["scheduled-jobs"] = extract_scheduled_jobs(repo, property_index(props))
    results["nats-subjects"], checks["nats-subjects"] = extract_nats(repo)
    results["tables"], checks["tables"] = extract_tables(repo, results["system-collections"])
    results["error-codes"], checks["error-codes"] = extract_error_codes(repo)
    results["mcp-tools"] = extract_mcp_tools(repo)
    results["field-types"] = extract_field_types(repo)
    results["permissions"], checks["permissions"] = extract_permissions(repo)
    results["quotas"] = extract_quotas(repo)
    results["audit-events"] = extract_audit_events(repo)
    results["credential-types"] = extract_credential_types(repo)
    results["modules"] = extract_modules(repo)

    counts = {}
    counts_by_type = {}
    for kind, items in sorted(results.items()):
        ids = [i["id"] for i in items]
        dupes = sorted({x for x in ids if ids.count(x) > 1})
        if dupes:
            warn(f"{kind}: duplicate ids {dupes}")
        items = sorted(items, key=lambda i: i["id"])
        for it in items:
            it.setdefault("file", None)
            it.setdefault("line", None)
            # id, file, line first for readability.
            ordered = {"id": it["id"], "file": it["file"], "line": it["line"]}
            ordered.update({k: v for k, v in it.items() if k not in ordered})
            it.clear()
            it.update(ordered)
        write_json(out / f"{kind}.json", items)
        counts[kind] = len(items)
        if any("type" in i for i in items):
            counts_by_type[kind] = count_by(items, "type")

    sha_file = root / ".ref-sha"
    ref_sha = sha_file.read_text().strip() if sha_file.exists() else git_head(root)
    meta = {
        "refSha": ref_sha,
        "generator": "gen/extract_backend.py",
        "counts": counts,
        "countsByType": counts_by_type,
        "crossChecks": checks,
        "warnings": sorted(set(WARNINGS)),
    }
    write_json(out / "_meta_backend.json", meta)
    width = max(len(k) for k in counts)
    for k, v in counts.items():
        print(f"{k:<{width}}  {v}")
    if WARNINGS:
        print(f"{len(set(WARNINGS))} warning(s); see _meta_backend.json", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
