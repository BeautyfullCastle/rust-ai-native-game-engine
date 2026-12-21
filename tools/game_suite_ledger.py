#!/usr/bin/env python3
"""Append-only run ledger for the frozen design-v2 game suite, kept outside git.

The ledger records every planned run's execution history (start, abort,
resume, final outcome) and the design-v2 §3 failure class *separately* from
the execution state, so a run that aborted and later succeeded keeps its
history. Evidence files are copied in with their SHA-256. Each events file is
a hash chain, so edits or deletions are detected by `summary`/`verify`.

The ledger root must not be inside a git worktree (design-v2 §3: raw evidence
lives outside git and is linked to the exact source by commit and digest).

Usage:
  python3 tools/game_suite_ledger.py init    --root DIR [--suite PATH]
  python3 tools/game_suite_ledger.py event   --root DIR --run RUN_ID --state STATE
                                             [--cause CLASS] [--note TEXT] [--evidence FILE ...]
  python3 tools/game_suite_ledger.py summary --root DIR
  python3 tools/game_suite_ledger.py verify  --root DIR

RUN_ID is a `--plan` id such as game-suite-v1/delivery/s1101.
Exit codes: 0 ok, 1 rule violation (refused event, broken chain), 2 input error.
"""
from __future__ import annotations

import argparse
import datetime as _dt
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
from typing import Any

if __package__:
    from tools import game_suite_manifest as gsm
else:  # run as a script
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import game_suite_manifest as gsm  # type: ignore

LEDGER_FORMAT = "orr.game-suite-ledger/1"
EVENT_FORMAT = "orr.game-suite-event/1"
SUMMARY_FORMAT = "orr.game-suite-summary/1"
GENESIS = "0" * 64

# state -> states allowed before it (None = first event)
STATES = {
    "started": {None},
    "aborted": {"started", "resumed"},
    "resumed": {"aborted"},
    "succeeded": {"started", "resumed"},
    "failed": {None, "started", "resumed", "aborted"},
}
TERMINAL = {"succeeded", "failed"}
NEEDS_CAUSE = {"aborted", "failed"}


class LedgerError(ValueError):
    """A refused operation or a broken ledger (exit 1)."""


def _now() -> str:
    return _dt.datetime.now(_dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def _sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 16), b""):
            h.update(block)
    return h.hexdigest()


def git_worktree_of(path: Path) -> str | None:
    """Return the worktree top-level that contains `path` (or its nearest existing ancestor)."""
    probe = path.resolve()
    while not probe.exists():
        probe = probe.parent
    if probe.is_file():
        probe = probe.parent
    try:
        out = subprocess.run(["git", "-C", str(probe), "rev-parse", "--show-toplevel"],
                             capture_output=True, text=True, check=False)
    except FileNotFoundError:
        return None
    return (out.stdout.strip() or None) if out.returncode == 0 else None


def _source_commit() -> str | None:
    out = subprocess.run(["git", "-C", str(gsm.ROOT), "rev-parse", "HEAD"],
                         capture_output=True, text=True, check=False)
    return out.stdout.strip() if out.returncode == 0 else None


def _ledger_path(root: Path) -> Path:
    return root / "ledger.json"


def load_ledger(root: Path) -> dict[str, Any]:
    path = _ledger_path(root)
    if not path.is_file():
        raise LedgerError(f"{root} has no ledger.json; run init first")
    ledger = json.loads(path.read_text(encoding="utf-8"))
    if ledger.get("format") != LEDGER_FORMAT:
        raise LedgerError("unsupported ledger format")
    return ledger


def _run_dir(root: Path, run_id: str) -> Path:
    suite, task, seed = run_id.split("/")
    return root / "runs" / task / seed


def init(root: Path, suite_path: Path = gsm.DEFAULT) -> dict[str, Any]:
    tree = git_worktree_of(root)
    if tree is not None:
        raise LedgerError(f"ledger root {root} is inside the git worktree {tree}; keep raw evidence outside git")
    suite = gsm.validate(gsm.load(suite_path))
    if _ledger_path(root).exists():
        raise LedgerError(f"{root} already holds a ledger; use a new root per suite execution")
    root.mkdir(parents=True, exist_ok=True)
    runs = gsm.plan(suite)
    ledger = {
        "format": LEDGER_FORMAT,
        "suite_id": suite["suite_id"],
        "suite_digest": gsm.digest(suite),
        "suite_status": suite["status"],
        # Only an approved (non-mock) suite produces north-star numbers; anything else is a rehearsal.
        "counts_toward_success_rate": suite["status"] == "approved",
        "model": suite["model"],
        "source_commit": _source_commit(),
        "created_utc": _now(),
        "failure_classes": list(suite["failure_classes"]),
        "max_interventions": suite["budget"]["max_interventions"],
        "runs": runs,
    }
    _ledger_path(root).write_text(json.dumps(ledger, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    for run_id in runs:
        _run_dir(root, run_id).mkdir(parents=True, exist_ok=True)
    return ledger


def _event_hash(event: dict[str, Any]) -> str:
    body = {k: v for k, v in event.items() if k != "hash"}
    return hashlib.sha256(gsm.canonical(body)).hexdigest()


def read_events(root: Path, run_id: str) -> list[dict[str, Any]]:
    """Read a run's events and verify the hash chain and state machine."""
    path = _run_dir(root, run_id) / "events.jsonl"
    if not path.exists():
        return []
    events, prev, state = [], GENESIS, None
    for n, line in enumerate(path.read_text(encoding="utf-8").splitlines()):
        event = json.loads(line)
        if event.get("format") != EVENT_FORMAT or event.get("seq") != n or event.get("run") != run_id:
            raise LedgerError(f"{run_id}: event {n} has a bad format, seq or run id")
        if event.get("prev") != prev or event.get("hash") != _event_hash(event):
            raise LedgerError(f"{run_id}: hash chain broken at event {n}")
        if state in TERMINAL or state not in STATES.get(event.get("state"), set()):
            raise LedgerError(f"{run_id}: event {n} {event.get('state')!r} cannot follow {state!r}")
        for item in event.get("evidence", []):
            copy = root / item["path"]
            if not copy.is_file() or _sha256_file(copy) != item["sha256"]:
                raise LedgerError(f"{run_id}: evidence {item['path']} is missing or changed")
        prev, state = event["hash"], event["state"]
        events.append(event)
    return events


def append_event(root: Path, run_id: str, state: str, *, cause: str | None = None,
                 note: str | None = None, evidence: list[Path] | None = None) -> dict[str, Any]:
    ledger = load_ledger(root)
    if run_id not in ledger["runs"]:
        raise LedgerError(f"{run_id} is not a planned run of {ledger['suite_id']}")
    if state not in STATES:
        raise LedgerError(f"unknown state {state!r}; use one of {sorted(STATES)}")
    if state in NEEDS_CAUSE and cause is None:
        raise LedgerError(f"state {state} needs --cause (one of the suite failure classes)")
    if state not in NEEDS_CAUSE and cause is not None:
        raise LedgerError(f"state {state} does not take a cause")
    if cause is not None and cause not in ledger["failure_classes"]:
        raise LedgerError(f"unknown failure class {cause!r}")
    events = read_events(root, run_id)
    last = events[-1]["state"] if events else None
    if last in TERMINAL or last not in STATES[state]:
        raise LedgerError(f"{run_id}: {state} cannot follow {last!r} (history is append-only)")

    seq = len(events)
    run_dir = _run_dir(root, run_id)
    copied = []
    for i, src in enumerate(evidence or []):
        if not src.is_file():
            raise LedgerError(f"evidence {src} is not a file")
        dest = run_dir / "evidence" / f"{seq:03d}-{i:02d}-{src.name}"
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src, dest)
        copied.append({"path": dest.relative_to(root).as_posix(), "source_name": src.name,
                       "sha256": _sha256_file(dest)})
    event = {
        "format": EVENT_FORMAT, "run": run_id, "seq": seq, "utc": _now(), "state": state,
        "cause": cause, "note": note, "evidence": copied,
        "prev": events[-1]["hash"] if events else GENESIS,
    }
    event["hash"] = _event_hash(event)
    with (run_dir / "events.jsonl").open("a", encoding="utf-8") as f:
        f.write(json.dumps(event, ensure_ascii=False, sort_keys=True) + "\n")
    return event


def outcome(events: list[dict[str, Any]], max_interventions: int = 0) -> dict[str, Any]:
    """Final verdict of one run. Unfinished runs count as not_started_or_unresolved."""
    causes = [e["cause"] for e in events if e["cause"]]
    interventions = causes.count("human_intervention")
    last = events[-1]["state"] if events else None
    if last == "succeeded" and interventions <= max_interventions:
        result, cls = "success", None
    elif last == "succeeded":
        result, cls = "failure", "human_intervention"
    elif last == "failed":
        result, cls = "failure", events[-1]["cause"]
    else:
        result, cls = "failure", "not_started_or_unresolved"
    return {
        "result": result, "class": cls, "last_state": last,
        "segments": sum(e["state"] in ("started", "resumed") for e in events),
        "aborts": [e["cause"] for e in events if e["state"] == "aborted"],
        "interventions": interventions, "events": len(events),
    }


def summary(root: Path) -> dict[str, Any]:
    ledger = load_ledger(root)
    runs = {r: outcome(read_events(root, r), ledger["max_interventions"]) for r in ledger["runs"]}
    succeeded = sum(o["result"] == "success" for o in runs.values())
    by_class = {c: 0 for c in ledger["failure_classes"]}
    for o in runs.values():
        if o["class"]:
            by_class[o["class"]] += 1
    return {
        "format": SUMMARY_FORMAT,
        "suite_id": ledger["suite_id"], "suite_digest": ledger["suite_digest"],
        "source_commit": ledger["source_commit"],
        "counts_toward_success_rate": ledger["counts_toward_success_rate"],
        "denominator": len(runs), "succeeded": succeeded,
        "success_rate": f"{succeeded}/{len(runs)}",
        "by_class": by_class, "runs": runs,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("init"); p.add_argument("--root", type=Path, required=True)
    p.add_argument("--suite", type=Path, default=gsm.DEFAULT)
    p = sub.add_parser("event"); p.add_argument("--root", type=Path, required=True)
    p.add_argument("--run", required=True); p.add_argument("--state", required=True)
    p.add_argument("--cause"); p.add_argument("--note")
    p.add_argument("--evidence", type=Path, nargs="*", default=[])
    for name in ("summary", "verify"):
        p = sub.add_parser(name); p.add_argument("--root", type=Path, required=True)
    args = parser.parse_args(argv)
    try:
        if args.cmd == "init":
            ledger = init(args.root, args.suite)
            print(f"ok {ledger['suite_id']} runs={len(ledger['runs'])} "
                  f"counts_toward_success_rate={str(ledger['counts_toward_success_rate']).lower()}")
        elif args.cmd == "event":
            event = append_event(args.root, args.run, args.state, cause=args.cause,
                                 note=args.note, evidence=args.evidence)
            print(f"ok {event['run']} #{event['seq']} {event['state']}")
        elif args.cmd == "summary":
            print(json.dumps(summary(args.root), ensure_ascii=False, indent=2))
        else:
            summary(args.root)
            print("ok")
    except gsm.SuiteError as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    except LedgerError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
