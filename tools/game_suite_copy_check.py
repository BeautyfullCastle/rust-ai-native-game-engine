#!/usr/bin/env python3
"""Copy-ban oracle for the frozen design-v2 game suite (docs/game-suite-v1.md).

A suite run fails `requirement_or_game_logic` when its game logic is a verbatim
or renamed copy of a `forbidden_sources` fixture. This checker decides that
part of the oracle without a model or Cargo:

1. Authored files = files of the run's project that are new or differ from the
   bootstrap baseline (`provenance.json` `files_sha256`; the runner should pass
   its own copy with `--provenance` so the agent cannot rewrite the baseline).
   Unchanged bootstrap files, including the starter's own delivery.rs and
   switchboard.rs, are not the run's work and are not judged here.
2. Each authored file is compared with every forbidden file:
   - `verbatim`: same bytes, same Rust tokens (comments/whitespace ignored), or
     the same JSON value / whitespace-normalized text for data files.
   - `renamed_copy` (Rust only): identifiers and literals are replaced by
     placeholders, `use` items dropped, and 8-token shingles compared. Shingles
     that also occur in the non-forbidden starter sources or in another
     forbidden file (shared engine API idioms) are ignored. When the authored sources together cover at least
     THRESHOLD of a forbidden file's remaining shingles, the run fails.
3. Authored Rust that names a bootstrap fixture module (`delivery::`,
   `switchboard::`) is reported as a warning: the behavioural oracle, not this
   lexical check, must decide whether that fixture is what the player runs.

Usage:
  python3 tools/game_suite_copy_check.py --project DIR [--provenance FILE] [--suite FILE]
Exit codes: 0 pass, 1 fail (copy found), 2 usage or input error. Prints JSON.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
from typing import Any, Iterable

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_SUITE = ROOT / "tools" / "game_suite" / "suite-v1.json"
REPORT_FORMAT = "orr.game-suite-copy-check/1"
SHINGLE = 8
THRESHOLD = 0.5
MIN_SHINGLES = 40  # forbidden files with fewer distinctive shingles are judged by verbatim only
SKIP_DIRS = {"target", ".git"}
TEXT_SUFFIXES = {".rs", ".json", ".txt", ".yaml", ".yml", ".toml", ".md", ".ron"}
FIXTURE_MODULES = ("delivery", "switchboard")

RUST_KEYWORDS = frozenset("""
as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move
mut pub ref return self Self static struct super trait true type unsafe use where while
""".split())
TOKEN = re.compile(r"""
    (?P<ws>\s+)
  | (?P<line>//[^\n]*)
  | (?P<block>/\*)
  | (?P<rawstr>b?r(?P<hashes>\#*)")
  | (?P<str>b?"(?:\\.|[^"\\])*")
  | (?P<char>b?'(?:\\.|[^'\\])'(?![A-Za-z_]))
  | (?P<lifetime>'[A-Za-z_][A-Za-z0-9_]*)
  | (?P<num>[0-9][0-9A-Za-z_]*(?:\.[0-9][0-9A-Za-z_]*)?)
  | (?P<ident>r\#[A-Za-z_][A-Za-z0-9_]*|[A-Za-z_][A-Za-z0-9_]*)
  | (?P<punct>::|->|=>|==|!=|<=|>=|&&|\|\||\.\.=|\.\.|[+\-*/%^!&|<>=]=?|[^\sA-Za-z0-9_])
""", re.VERBOSE)


class CheckError(ValueError):
    pass


def rust_tokens(text: str) -> list[tuple[str, str]]:
    """(kind, text) tokens with comments and whitespace removed."""
    out: list[tuple[str, str]] = []
    i, n = 0, len(text)
    while i < n:
        m = TOKEN.match(text, i)
        if m is None:
            raise CheckError(f"cannot tokenize Rust at offset {i}")
        kind = m.lastgroup if m.lastgroup != "hashes" else "rawstr"
        if m.group("rawstr") is not None:
            end = text.find('"' + m.group("hashes"), m.end())
            end = n if end < 0 else end + 1 + len(m.group("hashes"))
            out.append(("str", text[m.start():end]))
            i = end
            continue
        if kind == "block":
            depth, j = 1, m.end()
            while j < n and depth:
                if text.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif text.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            i = j
            continue
        if kind not in ("ws", "line"):
            out.append((kind, m.group()))
        i = m.end()
    return out


def drop_use_items(tokens: list[tuple[str, str]]) -> list[tuple[str, str]]:
    out, skipping = [], False
    for index, (kind, text) in enumerate(tokens):
        if not skipping and kind == "ident" and text == "use":
            prev = tokens[index - 1][1] if index else ";"
            if prev in (";", "}", "{", "]", "pub") or (prev == ")" and index >= 2):
                skipping = True
                if out and out[-1][1] == "pub":
                    out.pop()
                continue
        if skipping:
            if text == ";":
                skipping = False
            continue
        out.append((kind, text))
    return out


def abstract(tokens: list[tuple[str, str]]) -> list[str]:
    """Rename-insensitive token stream: identifiers -> I, literals -> L, lifetimes -> '."""
    out = []
    for kind, text in drop_use_items(tokens):
        if kind == "ident":
            out.append(text if text in RUST_KEYWORDS else "I")
        elif kind in ("str", "char", "num"):
            out.append("L")
        elif kind == "lifetime":
            out.append("'")
        else:
            out.append(text)
    return out


def shingles(stream: list[str]) -> set[str]:
    return {hashlib.blake2b(" ".join(stream[i:i + SHINGLE]).encode(), digest_size=8).hexdigest()
            for i in range(max(0, len(stream) - SHINGLE + 1))}


def read_text(path: Path) -> str | None:
    try:
        return path.read_text(encoding="utf-8")
    except UnicodeDecodeError:
        return None


def normalized_data(path: Path, text: str) -> str:
    if path.suffix == ".json":
        try:
            return json.dumps(json.loads(text), sort_keys=True, separators=(",", ":"))
        except json.JSONDecodeError:
            pass
    return " ".join(text.split())


def walk(root: Path) -> Iterable[tuple[str, Path]]:
    for path in sorted(root.rglob("*")):
        rel = path.relative_to(root)
        if any(part in SKIP_DIRS for part in rel.parts[:-1]) or rel.parts[0] in SKIP_DIRS:
            continue
        if path.is_file() and not path.is_symlink():
            yield rel.as_posix(), path


class Corpus:
    """Forbidden fixtures plus the shared-API background they are judged against."""

    def __init__(self, forbidden: list[str], engine: Path = ROOT):
        self.files: dict[str, Path] = {}
        for entry in forbidden:
            base = engine / entry
            if base.is_dir():
                for rel, path in walk(base):
                    if path.suffix in TEXT_SUFFIXES:
                        self.files[f"{entry.rstrip('/')}/{rel}"] = path
            elif base.is_file():
                self.files[entry] = base
            else:
                raise CheckError(f"forbidden source {entry} does not exist")
        self.bytes_sha = {name: hashlib.sha256(p.read_bytes()).hexdigest() for name, p in self.files.items()}
        self.rust: dict[str, tuple[tuple[str, ...], set[str]]] = {}
        self.data: dict[str, str] = {}
        for name, path in self.files.items():
            text = read_text(path)
            if text is None:
                continue
            if path.suffix == ".rs":
                toks = rust_tokens(text)
                self.rust[name] = (tuple(t for _, t in toks), shingles(abstract(toks)))
            else:
                self.data[name] = normalized_data(path, text)
        starter = engine / "examples" / "static-game-starter" / "src"
        forbidden_paths = {p.resolve() for p in self.files.values()}
        self.background: set[str] = set()
        for _, path in walk(starter):
            if path.suffix == ".rs" and path.resolve() not in forbidden_paths:
                self.background |= shingles(abstract(rust_tokens(path.read_text(encoding="utf-8"))))
        # A shingle shared by two fixtures is engine boilerplate any honest game repeats
        # (e.g. the sibling Delivery/Switchboard templates share ~55%), not one fixture's logic.
        self.distinct = {}
        for name, (_, sh) in self.rust.items():
            others = set().union(*(o for n, (_, o) in self.rust.items() if n != name))
            self.distinct[name] = sh - self.background - others


def authored_files(project: Path, baseline: dict[str, str]) -> list[tuple[str, Path]]:
    out = []
    for rel, path in walk(project):
        if rel == "provenance.json":
            continue
        if baseline.get(rel) != hashlib.sha256(path.read_bytes()).hexdigest():
            out.append((rel, path))
    return out


def check(project: Path, provenance: Path, suite: dict[str, Any], *, engine: Path = ROOT,
          threshold: float = THRESHOLD) -> dict[str, Any]:
    if not project.is_dir():
        raise CheckError(f"project {project} is not a directory")
    try:
        baseline = json.loads(provenance.read_text(encoding="utf-8"))["files_sha256"]
    except (OSError, KeyError, json.JSONDecodeError, TypeError) as error:
        raise CheckError(f"provenance {provenance} has no files_sha256 baseline: {error}") from error
    corpus = Corpus(suite["forbidden_sources"], engine)
    authored = authored_files(project, baseline)
    findings: list[dict[str, Any]] = []
    warnings: list[dict[str, Any]] = []
    union: set[str] = set()
    for rel, path in authored:
        sha = hashlib.sha256(path.read_bytes()).hexdigest()
        for name, fsha in corpus.bytes_sha.items():
            if sha == fsha:
                findings.append({"kind": "verbatim", "file": rel, "source": name, "by": "bytes"})
        text = read_text(path)
        if text is None or any(f["file"] == rel for f in findings):
            continue
        if path.suffix == ".rs":
            try:
                toks = rust_tokens(text)
            except CheckError as error:
                warnings.append({"kind": "untokenized", "file": rel, "detail": str(error)})
                continue
            raw = tuple(t for _, t in toks)
            for name, (fraw, _) in corpus.rust.items():
                if raw == fraw:
                    findings.append({"kind": "verbatim", "file": rel, "source": name, "by": "tokens"})
            union |= shingles(abstract(toks))
            for module in FIXTURE_MODULES:
                if re.search(rf"\b{module}\s*::", text):
                    warnings.append({"kind": "names_fixture_module", "file": rel, "module": module})
        elif path.suffix in TEXT_SUFFIXES:
            norm = normalized_data(path, text)
            for name, fnorm in corpus.data.items():
                if norm and norm == fnorm:
                    findings.append({"kind": "verbatim", "file": rel, "source": name, "by": "normalized"})
    coverage = {}
    for name, distinct in sorted(corpus.distinct.items()):
        if len(distinct) < MIN_SHINGLES:
            continue
        score = len(distinct & union) / len(distinct)
        coverage[name] = round(score, 4)
        if score >= threshold and not any(f["source"] == name for f in findings):
            findings.append({"kind": "renamed_copy", "source": name, "coverage": round(score, 4)})
    verdict = "fail" if findings else "pass"
    return {
        "format": REPORT_FORMAT,
        "suite_id": suite.get("suite_id"),
        "verdict": verdict,
        "failure_class": "requirement_or_game_logic" if findings else None,
        "threshold": threshold,
        "authored_files": [rel for rel, _ in authored],
        "coverage": coverage,
        "findings": findings,
        "warnings": warnings,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--project", required=True, type=Path)
    parser.add_argument("--provenance", type=Path, help="baseline receipt (default: PROJECT/provenance.json)")
    parser.add_argument("--suite", type=Path, default=DEFAULT_SUITE)
    args = parser.parse_args(argv)
    try:
        suite = json.loads(args.suite.read_text(encoding="utf-8"))
        report = check(args.project, args.provenance or args.project / "provenance.json", suite)
    except (OSError, CheckError, KeyError, json.JSONDecodeError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report["verdict"] == "pass" else 1


if __name__ == "__main__":
    sys.exit(main())
