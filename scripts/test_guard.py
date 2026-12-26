"""Compares every test before and after a change, and says which were weakened,
changed or taken away.

    python -I scripts/test_guard.py --base <commit> --head <commit>
        [--body <file with the pull request's text>] [--out report.md] [--json out.json]

Why it exists (Ches, 2026-12-26): the app is written almost entirely by agents,
and an agent whose change breaks a test can make it pass by editing the test.
New tests are free; Ches wants to see, with a reason, any test that is changed
or removed, and to be the one who says yes.

So this script judges by the code alone. Nothing in the report comes from
whoever made the change, except the reason, which is quoted and marked as
theirs. It only reads: it never runs or imports anything from the change
(`.github/workflows/test-guard.yml` runs main's copy of it, not the change's).

Why not a list of paths: about half of the tests sit inside the source files
(`#[cfg(test)]`), where a path rule sees every ordinary change or none. So the
Rust is read as tokens and followed from each crate's root through its `mod`
lines, as the compiler does. That also catches a test file that is still there
but no longer part of the build.

What it looks at:
- every Rust test, by module and name: its body, `#[ignore]`, `#[should_panic]`
  and every `#[cfg]` above it, up to the crate's root;
- what only tests use (helpers, constants, test-only modules);
- the harness scripts, step by step; the relay's JavaScript tests;
- snapshots (the recorded right answers) and fixtures;
- what runs the tests: the workflows, the harness, the stand-in sites, Cargo's
  test settings, and this script;
- the app itself asking whether it is being tested (`cfg!(test)`).

Three levels:
  STOP  Ches should see it: a test, or something it leans on, no longer says
        what it said.
  TELL  the edit can't have weakened the test, or not without another line
        that stops: moved, renamed, given the argument its function now
        demands, only added to. Counted in one line, never a stop.
  (nothing) comments, formatting, new tests.
TELL is what keeps honest work from burying Ches in questions, so each of its
rules has to be provable from the code. When in doubt, it is a STOP.

What it can't see: a change to the app that makes a test pass for the wrong
reason, or a new test that checks nothing. It guards the old promises only.
"""
import argparse
import difflib
import hashlib
import json
import os
import re
import subprocess
import sys
from collections import Counter, defaultdict
from functools import lru_cache
from pathlib import PurePosixPath

STOP, TELL = "stop", "tell"

# --- Reading the repository -------------------------------------------------


def git(*args: str) -> bytes:
    return subprocess.run(["git", *args], check=True, capture_output=True).stdout


_reader = None


@lru_cache(maxsize=4000)
def blob(sha: str) -> str:
    """A file's text by its hash. Kept, as most files are the same on both
    sides, and read through one running git: a process for each of the
    thousand files took longer than all the comparing."""
    global _reader
    if _reader is None:
        _reader = subprocess.Popen(["git", "cat-file", "--batch"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    _reader.stdin.write(sha.encode() + b"\n")
    _reader.stdin.flush()
    size = int(_reader.stdout.readline().split()[2])
    data = _reader.stdout.read(size + 1)[:-1]
    return data.decode("utf-8", errors="replace").replace("\r\n", "\n")


class Tree:
    """The files of one commit: path -> blob hash. Read from git, never from
    the disk, so nothing of the change has to be checked out."""

    def __init__(self, commit: str):
        self.files = {}
        for line in git("ls-tree", "-r", "-z", commit).split(b"\0"):
            if line:
                head, _, path = line.partition(b"\t")
                mode, kind, sha = head.split()
                if kind == b"blob":
                    self.files[path.decode("utf-8", errors="replace")] = sha.decode()

    def text(self, path: str) -> str:
        return blob(self.files[path])


# --- Rust, as tokens --------------------------------------------------------

TOKEN = re.compile(
    r"""(?P<space>\s+)
      | (?P<doc>//[/!][^\n]*)
      | (?P<line>//[^\n]*)
      | (?P<block>/\*)
      | (?P<raw>(?:b|c)?r(?P<hash>\#*)")
      | (?P<str>(?:b|c)?"(?:[^"\\]|\\.)*")
      | (?P<char>b?'(?:[^'\\\n]|\\(?:x[0-9a-fA-F]{2}|u\{[^}]*\}|.))')
      | (?P<life>'[A-Za-z_]\w*)
      | (?P<ident>(?:r\#)?[A-Za-z_]\w*)
      | (?P<num>\d(?:[\w]|\.(?=\d)|(?<=[eE])[+-])*)
      | (?P<punct>::|->|=>|==|!=|<=|>=|&&|\|\||\.\.=|\.\.|[^\s\w])
    """,
    re.X | re.S,
)


class Tok:
    __slots__ = ("kind", "text", "at", "end")

    def __init__(self, kind, text, at, end):
        self.kind, self.text, self.at, self.end = kind, text, at, end


@lru_cache(maxsize=1000)
def tokens(sha: str) -> tuple:
    """A Rust file's tokens, without spaces and comments (doc comments are
    dropped too: they say what a test is for, they check nothing)."""
    return lex(blob(sha))


def lex(src: str) -> tuple:
    out, i, n = [], 0, len(src)
    while i < n:
        m = TOKEN.match(src, i)
        if m is None:  # a stray character: keep it, so that nothing is hidden
            out.append(Tok("punct", src[i], i, i + 1))
            i += 1
            continue
        kind, end = m.lastgroup, m.end()
        if m.group("raw") is not None:
            kind = "str"
            close = src.find('"' + m.group("hash"), end)
            end = n if close < 0 else close + 1 + len(m.group("hash"))
        elif kind == "block":  # block comments nest in Rust
            depth = 1
            while depth and end < n:
                o, c = src.find("/*", end), src.find("*/", end)
                if c < 0:
                    end = n
                    break
                if 0 <= o < c:
                    depth, end = depth + 1, o + 2
                else:
                    depth, end = depth - 1, c + 2
        if kind not in ("space", "doc", "line", "block"):
            out.append(Tok(kind, src[i:end], i, end))
        i = end
    return tuple(out)


OPEN = {"(": ")", "[": "]", "{": "}"}
CLOSE = set(OPEN.values())


def closing(toks, i: int, end: int) -> int:
    """Where the bracket opened at `i` closes (or `end`, in broken code)."""
    depth = 0
    while i < end:
        t = toks[i]
        if t.kind == "punct":
            if t.text in OPEN:
                depth += 1
            elif t.text in CLOSE:
                depth -= 1
                if depth == 0:
                    return i
        i += 1
    return end - 1


class Item:
    """One item of a module: its attributes, kind (`fn`, `mod`, `const`...),
    name, and where its tokens are."""

    def __init__(self, attrs, kind, name, start, body, end):
        self.attrs, self.kind, self.name = attrs, kind, name
        self.start, self.body, self.end = start, body, end


KINDS = {"fn", "mod", "struct", "enum", "union", "trait", "impl", "const", "static", "type",
         "use", "extern", "macro_rules"}


def items(toks, i: int, end: int):
    """The items between two places of a file, one after another."""
    while i < end:
        attrs = []
        while i < end and toks[i].text == "#":
            j = i + 1
            inner = j < end and toks[j].text == "!"
            j += inner
            if j >= end or toks[j].text != "[":
                break
            close = closing(toks, j, end)
            text = words(toks[j + 1:close])
            # `#![cfg(...)]` is about the whole module; it is handed out as an
            # item of its own, for `walk` to add to the module's conditions.
            if inner:
                yield Item([text], "inner", "", i, None, close + 1)
            else:
                attrs.append(text)
            i = close + 1
        if i >= end:
            return
        start, kind, name, body = i, "", "", None
        while i < end:
            t = toks[i]
            if t.kind == "ident" and not name:
                if t.text in KINDS and not (kind and t.text != "fn"):
                    kind = t.text
                    if kind == "macro_rules":
                        i += 1  # past the `!`
                    if kind == "impl":
                        j = i
                        while j < end and toks[j].text != "{":
                            j += 1
                        name = words(toks[i + 1:j])
                elif kind and kind not in ("impl", "extern"):
                    name = t.text
                elif i + 1 < end and toks[i + 1].text == "!":  # some_macro! { ... }
                    kind, name = "macro", t.text
            if t.text == ";":
                i += 1
                break
            if t.text in OPEN:
                close = closing(toks, i, end)
                if t.text == "{" and kind not in ("const", "static", "use", "type"):
                    body = i
                    i = close + 1
                    break
                i = close
            i += 1
        i = max(i, start + 1)
        yield Item(attrs, kind, name, start, body, i)


def words(toks) -> str:
    """Tokens as one line of text, the same however the code was laid out.
    A comma before a closing bracket is formatting (rustfmt adds and drops
    it), so it doesn't count."""
    out = []
    for i, t in enumerate(toks):
        if t.text == "," and i + 1 < len(toks) and toks[i + 1].text in CLOSE:
            continue
        out.append(t.text)
    return " ".join(out)


def bare(toks) -> list:
    """Tokens without what says nothing of a test: commas that are only
    formatting, `pub(...)`, and `use` lines (unless one gives a new name, which
    could put one function in another's place)."""
    out, i = [], 0
    while i < len(toks):
        t = toks[i]
        if t.text == "," and i + 1 < len(toks) and toks[i + 1].text in CLOSE:
            pass
        elif t.text == "pub" and t.kind == "ident":
            if i + 1 < len(toks) and toks[i + 1].text == "(":
                i = closing(toks, i + 1, len(toks))
        elif t.text == "use" and t.kind == "ident":
            end = next((j for j in range(i, len(toks)) if toks[j].text == ";"), i)
            if any(x.text == "as" for x in toks[i:end]):
                out += toks[i:end + 1]
            i = end
        else:
            out.append(t)
        i += 1
    return out


class Test:
    """One test, or one piece of code only tests use."""

    def __init__(self, path, where, name, attrs, conds, toks, src, support=False):
        self.path, self.where, self.name = path, where, name
        self.support = support
        self.toks = bare(toks)
        self.code = tuple(t.text for t in self.toks)
        self.ignored = [a for a in attrs if a.startswith("ignore")]
        # `#[test]`, `#[tokio::test(...)]`, `#[should_panic]`... and every
        # condition the test is built under, its modules' included.
        self.attrs = sorted(a for a in attrs if not a.startswith(("ignore", "cfg", "doc", "allow", "expect")))
        self.conds = sorted({c for c in conds + [a for a in attrs if a.startswith("cfg (")]
                             if c != "cfg ( test )"})
        self.src = src

    @property
    def key(self):
        return (self.where, self.name)


def is_test(attrs) -> bool:
    return any(re.match(r"(\w+ :: )*test\b", a) or a.startswith("test_case") for a in attrs)


class Rust:
    """Every test and test-only item of a commit, and what the ordinary code
    says of its functions and structs (to know when a call had to change)."""

    def __init__(self, tree: Tree):
        self.tree = tree
        self.tests, self.support = {}, {}
        self.fns = defaultdict(set)      # name -> how many parameters
        self.fields = defaultdict(set)   # struct or variant -> its fields
        self.renames = set()             # helpers renamed since the other commit
        self.idents = Counter()          # every name in the code
        self.asks_test = Counter()       # path -> cfg!(test) and the like in the app
        self.own_checks = Counter()      # `macro_rules! assert_eq` and the like
        self.seen = set()
        for path in sorted(tree.files):
            p = PurePosixPath(path)
            if p.name != "Cargo.toml" or p.parent == PurePosixPath("."):
                continue
            base = p.parent
            for root in ("src/lib.rs", "src/main.rs", "build.rs"):
                self.root(base / root, False)
            for f in sorted(tree.files):
                q = PurePosixPath(f)
                if q.suffix != ".rs":
                    continue
                if q.parent == base / "src" / "bin":
                    self.root(q, False)
                if q.parent == base / "tests" or (q.name == "main.rs" and q.parent.parent == base / "tests"):
                    self.root(q, True)

    def root(self, path, test: bool):
        path = str(path)
        if path in self.tree.files:
            # A file under `tests/` is a crate of its own; its name is part of
            # each test's address, as `cargo test --test <name>` has it.
            crate = PurePosixPath(path)
            top = str(crate.parent.parent if crate.parent.name in ("src", "tests") else crate.parent)
            where = f"{top}::{crate.stem}" if test else top
            self.file(path, where, test, [], root=True)

    def file(self, path, where, test, conds, root=False):
        if (path, where) in self.seen:
            return
        self.seen.add((path, where))
        toks = tokens(self.tree.files[path])
        for t in toks:
            if t.kind == "ident":
                self.idents[t.text] += 1
        for i, t in enumerate(toks[2:], 2):
            if CHECK.match(t.text) and (toks[i - 2].text == "macro_rules" or toks[i - 1].text == "as"):
                self.own_checks[f"{t.text} in {path}"] += 1
        p = PurePosixPath(path)
        folder = p.parent if root or p.stem == "mod" else p.parent / p.stem
        self.walk(path, toks, 0, len(toks), where, test, conds, folder)

    def add(self, table, thing):
        key = thing.key
        n = 2
        while key in table:  # the same name again, under another cfg
            key = (thing.where, f"{thing.name} #{n}")
            n += 1
        table[key] = thing

    def walk(self, path, toks, i, end, where, test, conds, folder):
        src = self.tree.text(path)
        conds = list(conds)
        for it in items(toks, i, end):
            if it.kind == "inner":
                conds += [a for a in it.attrs if a.startswith("cfg (")]
                continue
            here = conds + [a for a in it.attrs if a.startswith("cfg (")]
            only = test or any(re.match(r"cfg \( (all \( )?test\b", a) for a in it.attrs)
            span = src[toks[it.start].at:toks[it.end - 1].end]
            body = toks[it.start:it.end]
            if it.kind == "mod":
                sub = f"{where}::{it.name}"
                if it.body is not None:
                    self.walk(path, toks, it.body + 1, it.end - 1, sub, only, here, folder / it.name)
                else:
                    self.mod_file(path, it, folder, sub, only, here)
            elif it.kind == "macro" and it.name == "proptest" and it.body is not None:
                self.walk(path, toks, it.body + 1, it.end - 1, where, only, here, folder)
            elif it.kind == "fn" and is_test(it.attrs):
                self.add(self.tests, Test(path, where, it.name, it.attrs, here, body, span))
            elif only:
                # `use` lines are left out: they change with every move, and
                # what they bring in is compared by itself.
                if it.kind != "use":
                    self.add(self.support, Test(path, where, f"{it.kind} {it.name}".strip(),
                                                it.attrs, here, body, span, support=True))
                self.learn(it, toks)
            else:
                self.learn(it, toks)
                if it.kind in ("impl", "trait") and it.body is not None:
                    self.walk(path, toks, it.body + 1, it.end - 1, f"{where}::{it.name}", False, here, folder)
                    continue
                text = words(body)
                asks = len(re.findall(r"cfg ! \( [^)]*\btest\b|cfg \( not \( test\b", text))
                asks += sum("not ( test" in a for a in it.attrs)
                if asks:
                    self.asks_test[path] += asks

    def mod_file(self, path, it, folder, sub, only, here):
        named = next((a for a in it.attrs if a.startswith("path =")), None)
        if named:
            tries = [PurePosixPath(path).parent / named.split('"')[1]]
        else:
            tries = [folder / f"{it.name}.rs", folder / it.name / "mod.rs"]
        for f in tries:
            f = str(f)
            while "/../" in f:
                f = re.sub(r"[^/]+/\.\./", "", f, count=1)
            if f in self.tree.files:
                self.file(f, sub, only, here)
                return

    def learn(self, it, toks):
        """A function's number of parameters, a struct's fields."""
        if it.kind == "fn":
            i = it.start
            while i < it.end and toks[i].text != it.name:
                i += 1
            while i < it.end and toks[i].text != "(":
                i += 1
            if i < it.end:
                close = closing(toks, i, it.end)
                inside = toks[i + 1:close]
                # `self` isn't an argument where a method is called.
                parts = [p for p in split(inside) if not re.match(r"(& )?('\w+ )?(mut )?self\b", words(p))]
                self.fns[it.name].add(len(parts))
        elif it.kind == "struct" and it.body is not None:
            self.learn_fields(it.name, toks[it.body + 1:it.end - 1])
        elif it.kind == "enum" and it.body is not None:
            for p in split(toks[it.body + 1:it.end - 1]):
                at = next((i for i, t in enumerate(p) if t.text == "{"), None)
                if at:
                    self.learn_fields(p[at - 1].text, p[at + 1:-1])

    def learn_fields(self, name, toks):
        for p in split(toks):
            m = re.search(r"(\w+) :(?!:)", words(p))
            if m:
                self.fields[name].add(m.group(1))


def split(toks) -> list:
    """The parts between commas that aren't inside brackets of their own.
    Angle brackets count too: `Map<K, V>` is one parameter's type."""
    out, cur, depth = [], [], 0
    for t in toks:
        if t.kind == "punct":
            if t.text in OPEN or t.text == "<":
                depth += 1
            elif t.text in CLOSE or (t.text == ">" and depth):
                depth -= 1
        if t.text == "," and depth == 0:
            out.append(cur)
            cur = []
        else:
            cur.append(t)
    if cur:
        out.append(cur)
    return out


# --- What changed in one test -----------------------------------------------

CHECK = re.compile(r"^(prop_|debug_)?assert\w*$|^panic$|^unreachable$")


def checks(toks) -> list:
    """The test's checks (`assert!`, `assert_eq!`, snapshots...), each as text."""
    out = []
    for i, t in enumerate(toks[:-2]):
        if t.kind == "ident" and CHECK.match(t.text) and toks[i + 1].text == "!":
            out.append(words(toks[i:closing(toks, i + 2, len(toks)) + 1]))
    return out


def enclosing(toks, i: int):
    """The bracket the place `i` is directly inside of, or None."""
    depth = 0
    for j in range(i - 1, -1, -1):
        t = toks[j].text
        if toks[j].kind != "punct":
            continue
        if t in CLOSE:
            depth += 1
        elif t in OPEN:
            if depth == 0:
                return j
            depth -= 1
    return None


def is_rename(a: str, b: str, old: Test, new: Test, was: Rust, now: Rust) -> bool:
    """Whether `a` became `b` by a true rename: the test's own name, a variable
    of its own, a helper renamed with its code as it was, or a name that is
    gone from all the code for one that wasn't there. (`strict_match` swapped
    for a `loose_match` that already existed isn't one.)"""
    if (a, b) in now.renames or (a, b) == (old.name.split(" ")[-1], new.name.split(" ")[-1]):
        return True
    own = all(re.search(rf"\blet (mut )?{re.escape(n)}\b", words(t.toks)) for n, t in ((a, old), (b, new)))
    return own and b not in old.code and a not in new.code or not now.idents[a] and not was.idents[b]


def explained(old: Test, new: Test, was: Rust, now: Rust) -> str | None:
    """Why the edit can't have weakened the test, if every piece of it is one
    of these; None if any piece isn't:
    - a true rename (above);
    - an argument put in or taken out of a call of the same function. Rust has
      no optional arguments, so the function itself must have changed;
    - a field the struct didn't have before, or has no longer;
    - a module's name put in front of, or taken from, the same name;
    - one more case in the list a `for` goes through."""
    why = set()
    for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, old.code, new.code, autojunk=False).get_opcodes():
        if op == "equal":
            continue
        out, into = old.toks[i1:i2], new.toks[j1:j2]
        if op == "replace":
            if len(out) != len(into) or not all(
                    x.text == y.text or x.kind == y.kind == "ident"
                    and is_rename(x.text, y.text, old, new, was, now) for x, y in zip(out, into)):
                return None
            why.add("renamed")
            continue
        piece = into or out
        text = words(piece)
        if re.fullmatch(r"([a-z_]\w* :: ?)+", text + " ") or re.fullmatch(r"(:: [a-z_]\w* ?)+", text):
            why.add("names only")
            continue
        at, end = enclosing(new.toks, j1), None
        if at is None or enclosing(new.toks, j2) != at:
            return None
        bracket, name = new.toks[at].text, new.toks[at - 1].text if at else ""
        end = closing(new.toks, at, len(new.toks))
        if bracket == "(" and re.search(r"\bfn$", words(new.toks[max(0, at - 2):at - 1])):
            return None  # the test's own signature
        if bracket == "(":
            if len(split(new.toks[at + 1:end])) not in now.fns[name] or not was.fns[name]:
                return None
        elif bracket == "{":
            if text.strip(" ,").startswith(".. ") and into:
                # `..Default::default()`: only when the struct has grown.
                if not now.fields[name] - was.fields[name] or "default ( )" not in text:
                    return None
            else:
                fields = [words(p).split(" ")[0] for p in split(piece) if p]
                there, here = (was, now) if into else (now, was)
                if not fields or any(f not in here.fields[name] or f in there.fields[name] for f in fields):
                    return None
        elif bracket == "[" and name == "in" and into:
            why.add("only added to")
            continue
        else:
            return None
        why.add("given what a function or struct now asks for")
    return ", ".join(sorted(why)) or "names only"


ENDS = re.compile(r"\b(return|exit|abort|break|continue)\b|\?")


def only_checks(s, used: set) -> bool:
    """Whether a new statement can only make the test stricter: a whole
    `assert...!(...)`, a `let` of a name not used before, a `use`, or a `for`
    over such; with nothing in it that could end the test early."""
    text = words(s)
    if ENDS.search(re.sub(r'"[^"]*"', "", text)):
        return False
    first = s[0].text
    if first.startswith(("assert", "prop_assert")):
        return True
    if first in ("let", "use"):
        return not (set(re.findall(r"\w+", text.split("=")[0])) - {"let", "mut", "_", "Some", "Ok"}) & used
    if first == "for":
        inside = statements(s)
        return inside is not None and all(only_checks(x, used) for x in inside[1:])
    return False


def added_to(old: Test, new: Test) -> bool:
    """Whether the test only gained lines: each old statement is still there,
    in order, and what's new comes after the last of them (where it can't
    change what they saw) or can only make the test stricter."""
    a, b = statements(old.toks), statements(new.toks)
    if a is None or b is None:
        return False
    used, i = set(old.code), 0
    for s in b:
        if i < len(a) and words(a[i]) == words(s):
            i += 1
        elif i < len(a) and not only_checks(s, used):
            return False
    return i == len(a)


def statements(toks):
    """The statements of a function's body, or None if it has no body."""
    start = next((i for i, t in enumerate(toks) if t.text == "{"), None)
    if start is None:
        return None
    # The signature is the first "statement", so a change to it shows.
    out, cur, i, end = [toks[:start]], [], start + 1, len(toks) - 1
    while i < end:
        t = toks[i]
        if t.text in OPEN:
            close = closing(toks, i, end)
            cur += toks[i:close + 1]
            i = close + 1
            # A block ends a statement of its own (`for`, `if`), unless it is
            # part of a longer expression.
            if t.text == "{" and cur[0].text in ("for", "if", "while", "loop", "match", "unsafe", "{") \
                    and not (i < end and toks[i].text in ("else", ".", "?", ";")):
                out.append(cur)
                cur = []
            continue
        cur.append(t)
        i += 1
        if t.text == ";":
            out.append(cur)
            cur = []
    if cur:
        out.append(cur)
    return out


def swaps(a: list, b: list) -> tuple:
    """The pieces that differ, old and new, without their places: two tests
    given the same edit give the same answer, so they are told as one."""
    out = []
    for op, i1, i2, j1, j2 in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
        if op != "equal":
            out.append((" ".join(a[i1:i2]), " ".join(b[j1:j2])))
    return tuple(sorted(set(out)))


class Finding:
    def __init__(self, level, rank, what, name, path, says, old="", new="", same=None):
        self.level, self.rank, self.what = level, rank, what
        self.name, self.path, self.says = name, path, says
        self.old, self.new = old, new
        # Findings with the same edit are shown once, with a count.
        self.same = same


def plain(name: str) -> str:
    """A test's name as words: this project names its tests as sentences."""
    return name.replace("_", " ")


def short(text: str, most: int = 160) -> str:
    text = re.sub(r" ?(::|\.|\(|\)|\[|\]|!|\?) ?", r"\1", " ".join(text.split()))
    text = re.sub(r" ([,;:])", r"\1", text).replace("& ", "&")
    return text if len(text) <= most else text[:most - 1] + "…"


def compare(old: Test, new: Test, was: Rust, now: Rust, moved: str) -> Finding | None:
    what = "helper" if old.support else "test"
    says, rank = [], 9
    if new.ignored and not old.ignored:
        says.append("no longer runs by itself: it is now `#[" + short(new.ignored[0]) + "]`")
        rank = 1
    if old.conds != new.conds:
        more = [c for c in new.conds if c not in old.conds]
        if more:
            says.append("is now built only under " + ", ".join(f"`{short(c)}`" for c in more))
            rank = min(rank, 1)
        else:
            says.append("is built in more cases than before")
    # A test that must panic, a clock that stands still: each changes what
    # passing means.
    if old.attrs != new.attrs:
        gone = [a for a in old.attrs if a not in new.attrs]
        more = [a for a in new.attrs if a not in old.attrs]
        says.append("is marked differently: " + ", ".join(f"`{short(a)}`" for a in gone or ["nothing"])
                    + " became " + ", ".join(f"`{short(a)}`" for a in more or ["nothing"]))
        rank = min(rank, 2)
    harmless = old.conds and not new.conds and len(says) == 1
    if old.code != new.code:
        if not says or harmless:
            if why := explained(old, new, was, now):
                return Finding(TELL, 9, what, old.name, new.path, why)
            if not old.support and added_to(old, new):
                return Finding(TELL, 9, what, old.name, new.path, "only added to")
        a, b = checks(old.toks), checks(new.toks)
        gone, more = list((Counter(a) - Counter(b)).elements()), list((Counter(b) - Counter(a)).elements())
        # Pair each check that went with the new one most like it.
        pairs = []
        for g in list(gone):
            best = max(more, key=lambda m: difflib.SequenceMatcher(None, g.split(), m.split(), autojunk=False).ratio(),
                       default=None)
            if best and difflib.SequenceMatcher(None, g.split(), best.split(), autojunk=False).ratio() > 0.5:
                pairs.append((g, best))
                gone.remove(g)
                more.remove(best)
        if gone:
            says.append(f"{len(gone)} check{'s' * (len(gone) > 1)} removed: "
                        + "; ".join(f"`{short(g)}`" for g in gone[:3]) + (" …" if len(gone) > 3 else ""))
            rank = min(rank, 3)
        if pairs:
            says.append(f"{len(pairs)} check{'s' * (len(pairs) > 1)} changed")
            rank = min(rank, 4)
        if not gone and not pairs:
            says.append("its checks are the same, what it sets up is different" if a else "its code is different")
            rank = min(rank, 5 if not old.support else 6)
        if more:
            says.append(f"{len(more)} new check{'s' * (len(more) > 1)}")
    if not says:
        return Finding(TELL, 9, what, old.name, new.path, "moved") if moved else None
    if harmless and old.code == new.code:
        return Finding(TELL, 9, what, old.name, new.path, "built in more cases")
    return Finding(STOP, rank, what, old.name, new.path, "; ".join(says), old.src, new.src,
                   swaps(list(old.code), list(new.code)) if old.code != new.code and rank > 2 else None)


def pair_up(old: dict, new: dict):
    """Which old test is which new one: by module and name; then the same code
    elsewhere (moved or renamed); then the same name elsewhere; then what is
    left that is very much alike in the same file."""
    pairs = [(old[k], new[k], False) for k in old if k in new]
    a = [old[k] for k in old if k not in new]
    b = [new[k] for k in new if k not in old]

    def take(match):
        for x in list(a):
            # Never a guess between several: the first left over is good
            # enough for identical ones, and names are checked by `match`.
            y = match(x)
            if y is not None:
                pairs.append((x, y, True))
                a.remove(x)
                b.remove(y)

    def same_code(x):
        body = lambda t: tuple(w for w in t.code if w != t.name.split(" ")[-1])
        return next((y for y in b if body(x) == body(y)), None)

    def same_name(x):
        found = [y for y in b if y.name == x.name]
        return found[0] if len(found) == 1 else None

    def alike(x):
        best, score = None, 0.7
        for y in b:
            if y.path != x.path or y.name.split(" ")[0] != x.name.split(" ")[0] and x.support:
                continue
            m = difflib.SequenceMatcher(None, x.code, y.code, autojunk=False)
            if m.real_quick_ratio() > score and m.quick_ratio() > score and m.ratio() > score:
                best, score = y, m.ratio()
        return best

    for match in (same_code, same_name, alike):
        take(match)
    return pairs, a, b


def leans_on(test: Test, name: str) -> bool:
    """Whether a test uses an outside thing by this bare name: not a method or
    field (`.name`), not a path (`other::name`), not a variable of its own."""
    code = test.code
    if any(a in ("let", "mut", "fn", "|", "in", "for") and b == name for a, b in zip(code, code[1:])):
        return False
    return any(w == name and code[i - 1] not in (".", "::", "'")
               and (name.isupper() or i + 1 < len(code) and code[i + 1] in ("(", "{", "!", "::"))
               for i, w in enumerate(code) if i)


def rust(was: Rust, now: Rust) -> list:
    out = []
    helpers = pair_up(was.support, now.support)
    for x, y, _ in helpers[0]:
        a, b = x.name.split(" ")[-1], y.name.split(" ")[-1]
        if a != b and [t if t != a else b for t in x.code] == list(y.code):
            now.renames.add((a, b))
    for (pairs, gone, _), what in ((pair_up(was.tests, now.tests), "test"), (helpers, "helper")):
        for x, y, moved in pairs:
            f = compare(x, y, was, now, moved)
            if f:
                if moved and f.level == STOP and x.name != y.name:
                    f.says = f"is now called \"{plain(y.name)}\"; " + f.says
                out.append(f)
        for x in gone:
            left = now.idents[x.name.split(" ")[-1]] if x.support else 0
            if x.support and not left:
                # Nothing uses it any more. Each test that did is told by itself.
                out.append(Finding(TELL, 9, what, x.name, x.path, "no longer used"))
                continue
            there = x.path in now.tree.files and re.search(rf"\bfn {re.escape(x.name)}\b", now.tree.text(x.path))
            out.append(Finding(STOP, 0, what, x.name, x.path,
                               "still written down, but no longer part of the build" if there else "removed", x.src, ""))
    # A new helper is free, unless it takes a name the old tests already used:
    # `use super::*` gives way to anything the test module defines itself, so
    # every old test would then check the newcomer and not the app.
    for y in helpers[2]:
        name = y.name.split(" ")[-1]
        fooled = [t for t in was.tests.values() if t.where == y.where and leans_on(t, name)]
        if fooled and y.name.split(" ")[0] in ("fn", "const", "static", "struct", "enum", "macro_rules", "mod"):
            out.append(Finding(STOP, 2, "helper", y.name, y.path,
                               f"new, and takes the place of something of the same name in {len(fooled)} "
                               f"existing test{'s' * (len(fooled) > 1)}", "", y.src))
    # The same trick on the checks themselves: an `assert_eq!` of one's own.
    for name, n in now.own_checks.items():
        if n > was.own_checks[name]:
            out.append(Finding(STOP, 2, "app", name, name.split(" ")[-1],
                               "a check of the language itself now has a stand-in, which may check nothing"))
    # Counted over the whole app, so that a file split in two isn't news.
    more = sum(now.asks_test.values()) > sum(was.asks_test.values())
    for path, n in now.asks_test.items():
        if more and n > was.asks_test[path]:
            out.append(Finding(STOP, 2, "app", path, path,
                               "the app itself now asks whether it is being tested, so tests may not see what players get"))
    return out


# --- The other kinds of test ------------------------------------------------

# What the harness steps that only look are called; the rest act.
LOOKS = ("expect", "shot", "tree", "state", "wait", "about")


def harness(name: str, old: str, new: str) -> Finding | None:
    path = f"scripts/harness/{name}.json"
    try:
        a, b = json.loads(old), json.loads(new)
    except ValueError:
        return Finding(STOP, 4, "harness script", name, path, "can't be read as JSON", old, new)
    if isinstance(a, list):
        a = {"steps": a}
    if isinstance(b, list):
        b = {"steps": b}
    says, rank = [], 9
    for k in sorted((set(a) | set(b)) - {"steps", "about"}):
        if a.get(k) != b.get(k):
            if k == "needs" and "game" in b.get(k, []) and "game" not in a.get(k, []):
                says.append("no longer runs on GitHub: it now says it needs the game")
                rank = 1
            else:
                says.append(f"its \"{k}\" was {json.dumps(a.get(k))}, now {json.dumps(b.get(k))}"[:300])
                rank = min(rank, 4)
    dump = lambda steps: [json.dumps(s, sort_keys=True, ensure_ascii=False) for s in steps]
    x, y = dump(a.get("steps", [])), dump(b.get("steps", []))
    ops = difflib.SequenceMatcher(None, x, y, autojunk=False).get_opcodes()
    gone = [s for op, i1, i2, _, _ in ops if op in ("delete", "replace") for s in x[i1:i2]]
    more = [s for op, _, _, j1, j2 in ops if op in ("insert", "replace") for s in y[j1:j2]]
    # A step whose words moved elsewhere in the script isn't gone.
    moved = Counter(gone) & Counter(more)
    gone, more = list((Counter(gone) - moved).elements()), list((Counter(more) - moved).elements())
    looks = lambda s: s.startswith(tuple('{"' + w for w in LOOKS))
    checks_gone = [s for s in gone if s.startswith('{"expect')]
    if checks_gone:
        n = sum(s.startswith('{"expect') for s in more)
        says.append(f"{len(checks_gone)} check{'s' * (len(checks_gone) > 1)} removed or changed, {n} new")
        rank = min(rank, 3 if n < len(checks_gone) else 4)
    elif gone or moved:
        says.append("its checks are the same, the steps to get there are different")
        rank = min(rank, 7)
    elif any(not looks(s) for s in more):
        # Every old step is still there, in order: each check still has to
        # hold, after more was done.
        if any(s.startswith(('{"mock', '{"config')) for s in more):
            says.append("its set-up is different")
            rank = min(rank, 6)
        elif not says:
            return Finding(TELL, 9, "harness script", name, path, "only added to")
    elif more and not says:
        return Finding(TELL, 9, "harness script", name, path, "only added to")
    if not says:
        return None
    return Finding(STOP, rank, "harness script", name, path, "; ".join(says),
                   "\n".join(x), "\n".join(y), swaps(x, y) if rank > 2 else None)


def js_tests(text: str) -> dict:
    """The relay's tests: `test("name", ...)`, each up to its closing bracket."""
    out = {}
    for m in re.finditer(r"^(?:test|it)(\.\w+)?\(\s*([\"'`])(.*?)\2", text, re.M):
        end = text.find("\n});", m.start())
        out[m.group(3)] = text[m.start():end + 4 if end > 0 else len(text)]
    return out


def uncommented(path: str, text: str) -> list:
    """A file's lines without comments, Python's docstrings and blank ones."""
    # Not in what runs the tests: a regex can be led to take code for a
    # docstring, and there a stop too many is better than one too few.
    if path.endswith(".py") and not RULES.search(path):
        text = re.sub(r'^\s*"""(?!.*""" *[,)]).*?"""', "", text, flags=re.M | re.S)
    mark = "//" if path.endswith((".rs", ".js")) else "--" if path.endswith(".lua") else "#"
    return [s for s in (line.rstrip() for line in text.splitlines()) if s and not s.lstrip().startswith(mark)]


# What runs the tests. A change in one of these can switch tests off without
# touching any.
RULES = re.compile(r"^\.github/workflows/|^scripts/(test_guard|test_guard_tests|test_review|tested_key)\.py$|"
                   r"^\.config/nextest|^\.github/CODEOWNERS$")
# These grow with the app (a new stand-in page, a new harness step), and one in
# six pull requests edits them. So an edit stops only where it touches a line
# that decides whether a script passes (`JUDGES`); the rest is told. The
# `fails_*.json` scripts, which must fail, are there to catch a driver that
# stopped catching.
STANDINS = re.compile(r"^scripts/(harness_\w+|mock_\w+)\.py$|^crates/pricer-app/src/gui/harness\.rs$|"
                      r"^relay/package\.json$|^\.cargo/config\.toml$")
JUDGES = re.compile(r"expect|\bfail|judge|refuse|skip|exit|raise|assert|\bneeds|returncode|\bok\b", re.I)
CARGO = re.compile(r"^\s*(test|harness|autotests|doctest|required-features|debug-assertions|overflow-checks)\s*=|^\[(profile\.test|\[test)", re.M)


def lines_changed(path, what, old, new, rank, additions) -> Finding | None:
    a, b = uncommented(path, old), uncommented(path, new)
    if a == b:
        return None
    ops = difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes()
    gone = sum(i2 - i1 for op, i1, i2, _, _ in ops if op != "equal")
    more = sum(j2 - j1 for op, _, _, j1, j2 in ops if op != "equal")
    if not additions:
        if not gone:
            return Finding(TELL, 9, what, path, path, "only added to")
        if not any(JUDGES.search(s) for op, i1, i2, _, _ in ops if op != "equal" for s in a[i1:i2]):
            return Finding(TELL, 9, what, path, path, "the driver edited where it judges nothing")
    return Finding(STOP, rank, what, path, path, f"{gone} line{'s' * (gone != 1)} gone, {more} new",
                   "\n".join(a), "\n".join(b), swaps(a, b))


def others(was: Tree, now: Tree) -> list:
    out = []
    changed = {p for p in was.files if was.files[p] != now.files.get(p)}
    fresh = [p for p in now.files if p not in was.files]
    left = Counter(now.files[p] for p in fresh)
    for path in sorted(changed | {p for p in fresh if RULES.search(p)}):
        gone = path not in now.files
        old = was.text(path) if path in was.files else ""
        new = "" if gone else now.text(path)
        name = PurePosixPath(path).name
        if path.startswith("scripts/harness/") and path.endswith(".json"):
            stem = PurePosixPath(path).stem
            if gone:
                if left[was.files[path]]:
                    out.append(Finding(TELL, 9, "harness script", stem, path, "renamed"))
                else:
                    out.append(Finding(STOP, 0, "harness script", stem, path, "removed", old, ""))
            elif f := harness(stem, old, new):
                out.append(f)
        elif path.endswith(".snap"):
            # The head of a snapshot says where it was taken; only what's under
            # the second `---` is the answer.
            a, b = (t.split("\n---\n", 1)[-1] for t in (old, new))
            if gone and not any(p.endswith(".snap") and now.text(p).split("\n---\n", 1)[-1] == a for p in fresh):
                out.append(Finding(STOP, 1, "recorded answer", name, path, "removed", a, ""))
            elif not gone and a != b:
                x, y = a.splitlines(), b.splitlines()
                out.append(Finding(STOP, 4, "recorded answer", name, path, "the right answer it holds is different",
                                   a, b, swaps(x, y)))
        elif path.startswith("fixtures/") and not path.endswith((".md", "/.gitkeep")):
            if gone and not left[was.files[path]]:
                out.append(Finding(STOP, 3, "test data", name, path, "removed", old, ""))
            elif not gone and old != new:
                out.append(Finding(STOP, 5, "test data", name, path, "different", old, new,
                                   swaps(old.splitlines(), new.splitlines())))
        elif path.endswith(".test.js"):
            a, b = js_tests(old), js_tests(new)
            for t in a:
                if t not in b:
                    out.append(Finding(STOP, 0, "relay test", t, path, "removed", a[t], ""))
                elif uncommented(path, a[t]) != uncommented(path, b[t]):
                    out.append(Finding(STOP, 4, "relay test", t, path, "different", a[t], b[t]))
        elif RULES.search(path):
            f = lines_changed(path, "what runs the tests", old, new, 2, additions=True)
            if f:
                f.says = "removed" if gone else "new" if path in fresh else f.says
                out.append(f)
        elif STANDINS.search(path):
            f = lines_changed(path, "the tests' stand-ins and driver", old, new, 6, additions=False)
            if f:
                out.append(f)
        elif name == "Cargo.toml":
            pick = lambda t: "\n".join(s for s in uncommented(path, t) if CARGO.search(s))
            if pick(old) != pick(new):
                out.append(Finding(STOP, 2, "what runs the tests", path, path, "Cargo's test settings are different",
                                   pick(old), pick(new)))
    return out


# --- The report -------------------------------------------------------------


def look(base: str, head: str):
    """All findings between two commits, and how many tests each has."""
    a, b = Tree(base), Tree(head)
    was, now = Rust(a), Rust(b)
    found = rust(was, now) + others(a, b)
    found.sort(key=lambda f: (f.level != STOP, f.rank, f.what, f.path, f.name))

    def count(tree, code):
        by_itself = sum(not t.ignored for t in code.tests.values())
        scripts = sum(p.startswith("scripts/harness/") and p.endswith(".json") for p in tree.files)
        return {"tests": len(code.tests), "by_itself": by_itself, "scripts": scripts}

    return found, count(a, was), count(b, now)


def grouped(found: list) -> list:
    """The stops, with those given the same edit put together."""
    out, seen = [], {}
    for f in found:
        if f.level != STOP:
            continue
        if f.same and (f.what, f.same) in seen:
            seen[(f.what, f.same)].append(f)
        else:
            out.append([f])
            if f.same:
                seen[(f.what, f.same)] = out[-1]
    return out


def fence(text: str) -> str:
    """A code block nothing inside can end early: what's shown comes from the
    change, which could otherwise write its own words into the report."""
    ticks = "`" * max(3, 1 + max((len(m) for m in re.findall(r"`+", text)), default=0))
    return f"{ticks}diff\n{text}\n{ticks}"


def without_comments(path: str, text: str) -> str:
    """The text with its comments blanked out, for the reviewer: a comment
    added by the change is its author talking, not code."""
    if path.endswith(".rs"):
        out, at = [], 0
        for t in lex(text):
            gap = text[at:t.at]
            # Between tokens there is only space and comments: keep the lines.
            out += [gap if not gap.strip() else "\n" + gap.rsplit("\n", 1)[-1] if "\n" in gap else " ", t.text]
            at = t.end
        return "".join(out)
    if path.endswith((".py", ".js", ".yml", ".toml", ".lua", ".ps1")):
        return "\n".join(uncommented(path, text))
    return text


CODE = (".rs", ".lua", ".py", ".js", ".json", ".yml", ".toml", ".ps1", ".snap")


def whole_change(was: Tree, now: Tree, most: int = 240_000) -> str:
    """The change's code without its comments, for the auditor: about 80,000
    tokens of it at most. The shortest files first, as one long one shouldn't
    push out all the rest; what is left out is named."""
    parts, left = [], []
    for path in sorted(set(was.files) | set(now.files)):
        if was.files.get(path) == now.files.get(path) or not path.endswith(CODE) \
                or path.startswith(("data/", "fixtures/")):
            continue
        a, b = (without_comments(path, t.text(path)).splitlines() if path in t.files else [] for t in (was, now))
        lines = list(difflib.unified_diff(a, b, "before/" + path, "after/" + path, lineterm="", n=2))
        if lines:
            parts.append((path, "\n".join(lines)))
    parts.sort(key=lambda p: len(p[1]))
    out, size = [], 0
    for path, text in parts:
        size += len(text)
        (out if size <= most else left).append(text if size <= most else path)
    if left:
        out.append("Left out, as the change is too long: " + ", ".join(left))
    return "\n".join(out)


def code(text: str) -> str:
    """A name from the change, safe in a line of the report."""
    return re.sub(r"[`<>\[\]\n|@]", "", text)


def difference(f: Finding, most: int = 30) -> str:
    lines = [s for s in difflib.unified_diff(f.old.splitlines(), f.new.splitlines(), lineterm="", n=1)
             if not s.startswith(("---", "+++"))]
    lines = [s if len(s) <= 220 else s[:219] + "…" for s in lines]
    cut = len(lines) - most
    # Said, not hidden: a long edit is where something could be tucked away.
    return "\n".join(lines[:most] + ([f"… and {cut} more lines: read the whole change"] if cut > 0 else []))


def reason(body: str) -> str:
    m = re.search(r"^#+ *Tests changed *$(.*?)(?=^#+ |\Z)", body or "", re.M | re.S | re.I)
    text = re.sub(r"<!--.*?-->", "", m.group(1), flags=re.S).strip() if m else ""
    # The section is usually the last, with the agent's signature under it.
    text = re.split(r"^🤖", text, maxsplit=1, flags=re.M)[0].strip()
    return re.sub(r"[<>@]", "", text)[:1500]


VERDICTS = {"approve": "Approved", "reject": "Sent back: put this test right",
            "ask": "For Ches to decide"}


def report(found, before, after, body="", notes=None, most=25) -> str:
    """The report in Markdown. `notes` is the auditor's word on each
    group (`test_review.py`), in the same order."""
    groups = grouped(found)
    told = Counter(f.says for f in found if f.level == TELL)
    out = []
    if groups:
        n = len(groups)
        out.append(f"### {n} change{'s' * (n > 1)} to existing tests to look at")
    else:
        out.append("### No existing test was weakened or removed")
    # The number that must not fall, by the same count on both sides.
    counts = [("tests", "tests"), ("by_itself", "that run by themselves"), ("scripts", "harness scripts")]
    out.append(" · ".join(f"{label}: {before[k]} → {after[k]}" + (" **(fewer)**" if after[k] < before[k] else "")
                          for k, label in counts))
    if groups and notes:
        n = Counter(note["verdict"] for note in notes)
        out.append("**The independent auditor:** " + ", ".join(
            f"{n[v]} {label}" for v, label in (("approve", "approved"), ("reject", "sent back to the author"),
                                               ("ask", "for Ches to decide")) if n[v]) + ".")
        # What needs someone comes first.
        order = sorted(range(len(groups)), key=lambda i: ("ask", "reject", "approve").index(notes[i]["verdict"]))
        groups, notes = [groups[i] for i in order], [notes[i] for i in order]
    if groups:
        said = reason(body)
        out.append("**The reason given** (written by whoever made the change, not checked):\n\n"
                   + ("\n".join("> " + s for s in said.splitlines()) if said
                      else "> None. The pull request has no \"Tests changed\" section."))
        out.append("**What the check found by itself:**")
    for i, g in enumerate(groups[:most]):
        f = g[0]
        note = notes[i] if notes and i < len(notes) else None
        title = plain(f.name) if f.what in ("test", "helper") else f.name
        line = f"**{code(title)}** ({f.what}): {f.says}"
        if len(g) > 1:
            line += f". The same edit in {len(g) - 1} more: " + ", ".join(code(plain(x.name)) for x in g[1:6]) \
                    + (" …" if len(g) > 6 else "")
        if note:
            # Words a model wrote after reading the change: names only, no
            # links or pings of its own.
            line += f"\n\n  **{VERDICTS[note['verdict']]}.**" + "".join(
                f"\n  - *{label}:* {code(note[k])}" for k, label in
                (("protects", "What it protects"), ("gives_up", "What is given up"), ("why", "Why")))
        out.append(f"- {line}\n\n  <details><summary>Show the difference</summary>\n\n  `{code(f.path)}`\n\n"
                   + fence(difference(f)) + "\n\n  </details>")
    if len(groups) > most:
        out.append(f"… and {len(groups) - most} more: " + ", ".join(code(g[0].name) for g in groups[most:]))
    if told:
        out.append("Not counted above, as these can't have weakened a test: "
                   + ", ".join(f"{n} {why}" for why, n in told.most_common()) + ".")
    return "\n\n".join(out) + "\n"


def fingerprint(found) -> str:
    """The same for the same stops, whatever else changes: a yes to these
    needn't be asked for again after an unrelated push."""
    digest = hashlib.sha256()
    for f in sorted((f for f in found if f.level == STOP), key=lambda f: (f.path, f.name, f.says)):
        digest.update("\0".join((f.path, f.name, f.says, f.old, f.new)).encode() + b"\1")
    return digest.hexdigest()[:16]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--base", required=True)
    ap.add_argument("--head", required=True)
    ap.add_argument("--body", help="a file with the pull request's text, for its \"Tests changed\" section")
    ap.add_argument("--out", help="where the report goes (default: printed)")
    ap.add_argument("--review", action="store_true",
                    help="have the independent auditor judge each change (needs ANTHROPIC_API_KEY and the anthropic package)")
    ap.add_argument("--answers", help="a folder where the auditor's answers are kept between runs")
    ap.add_argument("--json", help="where to put the findings as JSON")
    a = ap.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")
    found, before, after = look(a.base, a.head)
    body = open(a.body, encoding="utf-8").read() if a.body else ""
    notes = None
    if a.review and grouped(found):
        # `python -I` leaves this script's own folder off the path.
        sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
        import test_review
        notes = test_review.review(grouped(found), whole_change(Tree(a.base), Tree(a.head)), folder=a.answers)
    text = report(found, before, after, body, notes)
    if a.out:
        with open(a.out, "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
    else:
        print(text)
    if a.json:
        with open(a.json, "w", encoding="utf-8") as f:
            groups = grouped(found)
            json.dump({"stops": len(groups),
                       # Worth a message by itself: what the auditor didn't
                       # approve. Without it: a test gone or switched off,
                       # checks lost, the runner edited.
                       "serious": sum(n["verdict"] != "approve" for n in notes) if notes
                       else sum(g[0].rank <= 3 for g in groups),
                       "for_ches": sum(n["verdict"] == "ask" for n in notes) if notes else None,
                       "notes": notes, "fingerprint": fingerprint(found), "before": before,
                       "after": after, "findings": [{k: v for k, v in vars(x).items() if k != "same"}
                                                    for x in found]}, f, indent=1)


if __name__ == "__main__":
    main()
