#!/usr/bin/env python3
"""Refuses factoryd code that takes the workspace while holding the database.

factoryd's two main locks are taken in one order: the workspace
(`Factory::lock`) first, then the database (`Store::db`). A thread that holds
the database and then waits for the workspace, while another holds the
workspace and waits for the database, stops Claktory for good. Debug builds
panic on the wrong order as it's taken (`crate::locking::order`), but only on
paths a test reaches; this looks at every path in the source.

For each database guard (`let db = ….db();`, held until `drop(db)` or its
block ends, and each `….db()` temporary, held to the end of its statement:
through a `match`'s arms and an `if let`'s first block) it reports what in its
scope takes the workspace: `factory.lock()`, `self.lock()` in `impl Factory`,
or a call that reaches one. Which functions reach one comes from the call
graph: calls whose receiver or arguments are the factory, resolved by name and
module. The same goes for the vault's lock (`vault.lock()`, `self.lock()` in
the vault's code).

    scripts/check-lock-order.py              crates/factoryd/src
    scripts/check-lock-order.py DIR          another tree's (an export of an
                                             older commit, say)

Exits 1 when it finds any, listing each: where the guard was taken, where the
workspace is, and through what.
"""

import os
import re
import sys

ROOT = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "factoryd", "src")
ROOT = os.path.normpath(ROOT)

# Names too common to resolve a call by (std, iterators, rusqlite).
GENERIC = set(
    """new get insert map clone lock from into ok unwrap iter push len is_some is_none some none expect err
and_then unwrap_or unwrap_or_default unwrap_or_else filter collect contains to_owned to_string as_str as_ref format
println eprintln write writeln vec matches assert assert_eq debug_assert send recv spawn await default join extend
remove retain find any all max min take skip first last sort sort_by dedup trim split parse execute query_row prepare
query_map with entry or_default or_insert get_mut iter_mut values keys drain chain zip enumerate rev count sum fold
flatten flat_map cloned copied position push_str starts_with ends_with replace lines chars bytes is_empty display
Ok Err Some None Box Arc Rc Mutex if while for match return read state view open""".split()
)
FACTORY = re.compile(r"\b(factory|factory_now|strong)\b")
TAKES = re.compile(r"\b(factory|factory_now|strong)\.lock\(\)|\bfactory\.inner\.lock\(\)")
CALL = re.compile(r"(?:(\b\w+)\s*\.\s*|((?:\w+::)+)|\b)(\w+)\s*(?:::<[^>]*>)?\(")
VAULT_FILES = os.sep + "vault" + os.sep


def blank(src):
    """The source with comments, strings and char literals blanked, offsets kept."""
    out = list(src)
    i, n = 0, len(src)

    def clear(a, b):
        for k in range(a, min(b, n)):
            if out[k] != "\n":
                out[k] = " "

    while i < n:
        c = src[i]
        if src.startswith("//", i):
            j = src.find("\n", i)
            j = n if j < 0 else j
            clear(i, j)
            i = j
        elif src.startswith("/*", i):
            j = src.find("*/", i + 2)
            j = n if j < 0 else j + 2
            clear(i, j)
            i = j
        elif c == "r" and re.match(r'r#*"', src[i : i + 10]) and (i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_")):
            m = re.match(r'r(#*)"', src[i:])
            end = '"' + m.group(1)
            j = src.find(end, i + len(m.group(0)))
            j = n if j < 0 else j + len(end)
            clear(i, j)
            i = j
        elif c == '"':
            j = i + 1
            while j < n and src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            clear(i, j + 1)
            i = j + 1
        elif c == "'":
            m = re.match(r"'(\\.|[^\\'])'", src[i : i + 6]) or re.match(r"'\\u\{[0-9a-fA-F]+\}'", src[i : i + 12])
            if m:
                clear(i, i + len(m.group(0)))
                i += len(m.group(0))
            else:
                i += 1
        else:
            i += 1
    return "".join(out)


def closing(s, i):
    depth = 0
    for j in range(i, len(s)):
        if s[j] == "{":
            depth += 1
        elif s[j] == "}":
            depth -= 1
            if depth == 0:
                return j
    return len(s) - 1


def arguments(text, i):
    depth, j = 0, i
    while j < len(text):
        if text[j] in "([{":
            depth += 1
        elif text[j] in ")]}":
            depth -= 1
            if depth == 0:
                return text[i + 1 : j]
        j += 1
    return text[i + 1 :]


class Fn:
    def __init__(self, name, path, start, end, in_factory, has_factory):
        self.name, self.path, self.start, self.end = name, path, start, end
        self.in_factory, self.has_factory = in_factory, has_factory


sources = {}
for root, _, names in os.walk(ROOT):
    for name in names:
        if name.endswith(".rs"):
            path = os.path.join(root, name)
            with open(path) as file:
                src = file.read()
            sources[path] = (src, blank(src))

fns = []
for path, (_, s) in sources.items():
    impls = []
    for m in re.finditer(r"\bimpl\b[^{;]*?\bFactory\b\s*\{", s):
        brace = s.index("{", m.start())
        impls.append((brace, closing(s, brace)))
    for m in re.finditer(r"\bfn\s+(\w+)\b", s):
        semi, brace = s.find(";", m.end()), s.find("{", m.end())
        if brace < 0 or 0 <= semi < brace:
            continue
        in_factory = any(a <= m.start() <= b for a, b in impls)
        signature = s[m.end() : brace]
        has_factory = bool(re.search(r"\bFactory\b", signature)) or (in_factory and bool(re.search(r"\bself\b", signature)))
        fns.append(Fn(m.group(1), path, brace, closing(s, brace), in_factory, has_factory))
by_name = {}
for fn in fns:
    by_name.setdefault(fn.name, []).append(fn)


def body(fn):
    return sources[fn.path][1][fn.start : fn.end + 1]


def module(path):
    parts = os.path.relpath(path, ROOT)[:-3].split(os.sep)
    return parts[:-1] if parts[-1] in ("mod", "lib") else parts


def factory_calls(text, in_factory):
    """Calls that hand the factory on: as their receiver or among their arguments."""
    for m in CALL.finditer(text):
        receiver, qualifier, name = m.group(1), m.group(2), m.group(3)
        if name in GENERIC:
            continue
        args = arguments(text, m.end() - 1)
        if (
            (receiver and (FACTORY.fullmatch(receiver) or (in_factory and receiver == "self")))
            or FACTORY.search(args)
            or (in_factory and re.search(r"\bself\b", args))
        ):
            yield m.start(), name, qualifier or ""


def callees(name, qualifier, caller):
    """The functions a call may be: those taking the factory, matched by module."""
    taking = [fn for fn in by_name.get(name, []) if fn.has_factory]
    segments = [part for part in qualifier.split("::") if part and part not in ("crate", "super", "self")]
    if segments:
        last = segments[-1]
        if last[0].isupper():
            return taking
        return [fn for fn in taking if module(fn.path) and module(fn.path)[-1] == last]
    if any(fn.path == caller for fn in by_name.get(name, [])):
        return [fn for fn in taking if fn.path == caller]
    return taking


reaches = {id(fn) for fn in fns if TAKES.search(body(fn)) or (fn.in_factory and re.search(r"\bself\.lock\(\)", body(fn)))}
calls = {id(fn): list(factory_calls(body(fn), fn.in_factory)) for fn in fns}
grew = True
while grew:
    grew = False
    for fn in fns:
        if id(fn) in reaches:
            continue
        if any(id(callee) in reaches for _, name, qualifier in calls[id(fn)] for callee in callees(name, qualifier, fn.path)):
            reaches.add(id(fn))
            grew = True


def line(path, offset):
    return sources[path][0].count("\n", 0, offset) + 1


def statement_end(seg, i):
    """Where a temporary made at `i` is dropped: its statement's end."""
    depth, j = 0, i
    while j < len(seg):
        ch = seg[j]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            if depth == 0:
                break
            depth -= 1
            if ch == "}" and depth == 0 and not seg[j + 1 : j + 40].lstrip().startswith("."):
                return j + 1
        elif ch == ";" and depth == 0:
            break
        j += 1
    return j


def block_end(s, start, end, var):
    depth = 0
    for j in range(start, end + 1):
        if s[j] == "{":
            depth += 1
        elif s[j] == "}":
            if depth == 0:
                return j
            depth -= 1
        if s.startswith("drop(%s)" % var, j):
            return j
    return end


def workspace_in(fn, region, offset):
    s_path = fn.path
    for m in re.finditer(r"\.lock\(\)", region):
        before = region[max(0, m.start() - 14) : m.end()]
        if TAKES.search(before) or (fn.in_factory and "self.lock()" in before):
            yield offset + m.start(), "factory.lock()"
    for at, name, qualifier in factory_calls(region, fn.in_factory):
        if any(id(callee) in reaches for callee in callees(name, qualifier, s_path)):
            yield offset + at, qualifier + name


GUARDS = (
    ("the database", re.compile(r"let\s+(?:mut\s+)?(\w+)\s*(?::[^=]*)?=\s*[^;]*?\.db\(\)\s*(?:\?\s*)?;"), r"\.db\(\)", lambda fn: True),
    (
        "the vault",
        re.compile(r"let\s+(?:mut\s+)?(\w+)\s*(?::[^=]*)?=\s*[^;]*?\bvault\.lock\(\)\s*;|let\s+(?:mut\s+)?(\w+)\s*=\s*self\.lock\(\)\s*;"),
        r"\bvault\.lock\(\)",
        lambda fn: VAULT_FILES in fn.path or "vault." in body(fn),
    ),
)

findings = set()
for what, named, temporary, applies in GUARDS:
    for fn in fns:
        if not applies(fn):
            continue
        s = sources[fn.path][1]
        seg = s[fn.start : fn.end + 1]
        for m in named.finditer(seg):
            groups = m.groups()
            if len(groups) > 1 and groups[1] and VAULT_FILES not in fn.path:
                continue
            var = groups[0] or groups[1]
            start = fn.start + m.end()
            end = block_end(s, start, fn.end, var)
            for at, through in workspace_in(fn, s[start:end], start):
                findings.add((fn.path, line(fn.path, fn.start + m.start()), line(fn.path, at), fn.name, what, through))
        for m in re.finditer(temporary, seg):
            if re.search(r"let\s+(?:mut\s+)?\w+\s*(?::[^=]*)?=\s*[^;{}]*$", seg[max(0, m.start() - 80) : m.start()]):
                continue
            end = statement_end(seg, m.end())
            for at, through in workspace_in(fn, seg[m.end() : end], fn.start + m.end()):
                findings.add((fn.path, line(fn.path, fn.start + m.start()), line(fn.path, at), fn.name, what, through))

for path, held, taken, name, what, through in sorted(findings):
    rel = os.path.relpath(path)
    print(f"{rel}:{held}: {name} holds {what}, and at line {taken} takes the workspace ({through})")
if findings:
    print(
        f"\n{len(findings)} place(s) take the workspace while holding the database or the vault. Take the workspace first, or let the other go before.",
        file=sys.stderr,
    )
    sys.exit(1)
