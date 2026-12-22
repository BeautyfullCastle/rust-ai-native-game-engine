#!/usr/bin/env python3
"""Runner-owned execution of one frozen design-v2 game-suite run (rehearsal-capable).

The runner, not the authoring agent, owns every step that decides the outcome:

  prep  (before the clock, recorded separately, not an intervention)
        fresh bootstrap of a new user project in an empty directory outside git,
        a runner-held copy of its provenance.json (the in-project copy is editable)
  clock (one wall deadline = suite budget, including build and downtime)
        1. author   - the external authoring command (model adapter) in the project
        2. copy     - game_suite_copy_check against the runner's provenance copy
        3. build    - `cargo build --release` into a clean, runner-owned target dir
        4. player   - the final player command; must exit 0 inside the deadline

Every phase's exit code, wall time and log tail go into runner-report.json,
which is attached as ledger evidence. A phase failure ends the run as `failed`
with the design-v2 §3 class. When all runner phases pass, the behaviour oracle
(game_suite_oracle.py) judges the per-task acceptance after the clock stops, on
the built player `{target}/release/player --probe --seed N`: pass -> `succeeded`,
fail -> `failed` with its class, inconclusive -> `aborted` with
`not_started_or_unresolved`. Tasks without an oracle stay `aborted` with the note
`oracle_pending` — never `succeeded` (#620).

Usage:
  python3 tools/game_suite_runner.py --ledger DIR --run RUN_ID --work DIR \\
      --author CMD [--player CMD] [--engine PINNED_ENGINE] [--wall-seconds N]

CMD strings are split with shlex and may use {project}, {target}, {seed},
{task}, {prompt_file}, {contract_file} (observation contract; empty when the task
has no oracle). The author command also receives ORR_SUITE_* variables;
it may write the number of model requests it made to $ORR_SUITE_REQUESTS_FILE,
put evidence files in $ORR_SUITE_AUTHOR_DIR, and exit 75 when its own budget ran out.
Exit codes: 0 oracle passed or pending, 1 run failed, 2 refused/input error, 3 oracle inconclusive.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shlex
import shutil
import signal
import subprocess
import sys
import time
from typing import Any, Callable

if __package__:
    from tools import game_suite_copy_check as gcc
    from tools import game_suite_ledger as gl
    from tools import game_suite_manifest as gsm
    from tools import game_suite_oracle as gso
else:  # run as a script
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import game_suite_copy_check as gcc  # type: ignore
    import game_suite_ledger as gl  # type: ignore
    import game_suite_manifest as gsm  # type: ignore
    import game_suite_oracle as gso  # type: ignore

REPORT_FORMAT = "orr.game-suite-runner-report/1"
TAIL_BYTES = 4000
PLAYER_CAP_SECONDS = 300
ORACLE_CAP_SECONDS = 600
AUTHOR_BUDGET_EXIT = 75  # the author command stopped on its own request, token or cost budget
PINNED_ENGINE_COMMIT = "27e53b356b25aa505995f3e8b322093948ef9db0"  # bootstrap_user_game.PINNED_COMMIT


class RunnerError(ValueError):
    """Refused before the run started (exit 2)."""


def _tail(data: bytes) -> str:
    return data[-TAIL_BYTES:].decode("utf-8", "replace")


def run_phase(argv: list[str], *, cwd: Path, env: dict[str, str], deadline: float,
              cap: float | None = None) -> dict[str, Any]:
    """Run one command in its own process group; kill the whole group at the deadline."""
    budget = deadline - time.monotonic()
    if cap is not None:
        budget = min(budget, cap)
    record: dict[str, Any] = {"argv": argv, "timed_out": False, "exit": None}
    if budget <= 0:
        record.update(timed_out=True, seconds=0.0, log_tail="")
        return record
    start = time.monotonic()
    try:
        proc = subprocess.Popen(argv, cwd=cwd, env=env, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, start_new_session=True)
    except OSError as error:
        record.update(seconds=0.0, log_tail=f"spawn failed: {error}", exit=127)
        return record
    try:
        out, _ = proc.communicate(timeout=budget)
        record["exit"] = proc.returncode
    except subprocess.TimeoutExpired:
        os.killpg(proc.pid, signal.SIGKILL)
        out, _ = proc.communicate()
        record["timed_out"] = True
    record["seconds"] = round(time.monotonic() - start, 3)
    record["log_tail"] = _tail(out or b"")
    return record


def pinned_engine(work: Path) -> Path:
    """Export the pinned bootstrap engine tree with `git archive` (prep, not on the clock)."""
    dest = work / "engine"
    if dest.exists():
        return dest
    dest.mkdir(parents=True)
    archive = subprocess.run(["git", "-C", str(gsm.ROOT), "archive", PINNED_ENGINE_COMMIT],
                             capture_output=True, check=False)
    if archive.returncode != 0:
        shutil.rmtree(dest)
        raise RunnerError(f"cannot export pinned engine {PINNED_ENGINE_COMMIT[:7]} "
                          f"(git fetch origin {PINNED_ENGINE_COMMIT} first): {_tail(archive.stderr)}")
    subprocess.run(["tar", "-x", "-C", str(dest)], input=archive.stdout, check=True)
    return dest


def default_bootstrap(engine: Path, project: Path, name: str) -> None:
    script = gsm.ROOT / "tools" / "bootstrap_user_game.py"
    done = subprocess.run([sys.executable, "-B", str(script), "--engine", str(engine),
                           "--destination", str(project), "--name", name, "--profile", "legacy"],
                          capture_output=True, check=False)
    if done.returncode != 0:
        raise RunnerError(f"bootstrap refused: {_tail(done.stderr)}")


def _fmt(template: str, values: dict[str, str]) -> list[str]:
    return [part.format(**values) for part in shlex.split(template)]


def execute(ledger: Path, run_id: str, work: Path, *, author: str, player: str | None,
            engine: Path | None = None, wall_seconds: int | None = None, cargo: str = "cargo",
            bootstrap: Callable[[Path, Path, str], None] | None = None, probe: str | None = None) -> dict[str, Any]:
    meta = gl.load_ledger(ledger)
    if run_id not in meta["runs"]:
        raise RunnerError(f"{run_id} is not a planned run of {meta['suite_id']}")
    if gl.read_events(ledger, run_id):
        raise RunnerError(f"{run_id} already has ledger events; a run is executed once")
    suite_path = gsm.ROOT / "tools" / "game_suite" / (meta["suite_id"].replace("game-suite-", "suite-") + ".json")
    suite = gsm.validate(gsm.load(suite_path))
    if gsm.digest(suite) != meta["suite_digest"]:
        raise RunnerError("suite manifest digest differs from the ledger's")
    budget = suite["budget"]
    wall = budget["wall_seconds_per_run"] if wall_seconds is None else wall_seconds
    if not 0 < wall <= budget["wall_seconds_per_run"]:
        raise RunnerError(f"--wall-seconds must be in 1..{budget['wall_seconds_per_run']} (never extended)")
    if gl.git_worktree_of(work) is not None:
        raise RunnerError(f"work directory {work} is inside a git worktree; keep runs outside git")
    _, task_id, seed_tag = run_id.split("/")
    task = next(t for t in suite["tasks"] if t["id"] == task_id)
    seed = seed_tag[1:]
    run_dir = work / task_id / seed_tag
    if run_dir.exists():
        raise RunnerError(f"{run_dir} already exists; every run starts from an empty directory")
    run_dir.mkdir(parents=True)
    project, target, runner = run_dir / "project", run_dir / "target", run_dir / "runner"
    runner.mkdir()

    # --- prep: not on the clock -------------------------------------------------
    prep_start = time.monotonic()
    engine = engine or pinned_engine(work)
    (bootstrap or default_bootstrap)(engine, project, "suite-" + task_id.replace("_", "-"))
    provenance = runner / "provenance.json"
    shutil.copyfile(project / "provenance.json", provenance)
    # Without a lock, Cargo resolves today's newest crates; newer h3/h3-webtransport
    # no longer compile the pinned engine's orr_net (2026-12-21 rehearsal). Seed the
    # pinned engine's own lock so an untouched bootstrap builds; Cargo prunes/extends it.
    seeded_lock = (engine / "Cargo.lock").is_file() and not (project / "Cargo.lock").exists()
    if seeded_lock:
        shutil.copyfile(engine / "Cargo.lock", project / "Cargo.lock")
        receipt = json.loads(provenance.read_text(encoding="utf-8"))
        receipt["files_sha256"]["Cargo.lock"] = gl._sha256_file(project / "Cargo.lock")
        receipt["runner_seeded"] = ["Cargo.lock"]
        provenance.write_text(json.dumps(receipt, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    prompt_file = runner / "prompt.txt"
    prompt_file.write_text(task["prompt"] + "\n", encoding="utf-8")
    # The frozen prompt stays byte-identical; the observation contract is a second file.
    has_oracle = task_id in gso.CONTRACTS
    contract_file = runner / "probe-contract.txt"
    contract_file.write_text(gso.load_contract(task_id) if has_oracle else "", encoding="utf-8")
    requests_file = runner / "requests.json"
    prep_seconds = round(time.monotonic() - prep_start, 3)

    values = {"project": str(project), "target": str(target), "seed": seed, "task": task_id,
              "prompt_file": str(prompt_file), "contract_file": str(contract_file)}
    author_dir = runner / "author"
    author_dir.mkdir()
    env = dict(os.environ, ORR_SUITE_PROJECT=str(project), ORR_SUITE_SEED=seed, ORR_SUITE_TASK=task_id,
               ORR_SUITE_PROMPT_FILE=str(prompt_file), ORR_SUITE_REQUESTS_FILE=str(requests_file),
               ORR_SUITE_CONTRACT_FILE=str(contract_file), ORR_SUITE_AUTHOR_DIR=str(author_dir),
               ORR_SUITE_WALL_SECONDS=str(wall),
               CARGO_TARGET_DIR=str(target))
    report: dict[str, Any] = {
        "format": REPORT_FORMAT, "run": run_id, "suite_digest": meta["suite_digest"],
        "counts_toward_success_rate": meta["counts_toward_success_rate"],
        "wall_seconds": wall, "prep_seconds": prep_seconds, "seeded_lock": seeded_lock, "phases": {},
        "max_requests": budget["max_requests_per_run"],
    }
    gl.append_event(ledger, run_id, "started", note=f"runner clock {wall}s", evidence=[provenance, prompt_file, contract_file])
    clock = time.monotonic()
    deadline = clock + wall
    cause: str | None = None

    # 1. author
    rec = run_phase(_fmt(author, values), cwd=project, env=env, deadline=deadline)
    report["phases"]["author"] = rec
    requests = None
    if requests_file.exists():
        try:
            requests = int(json.loads(requests_file.read_text(encoding="utf-8")))
        except (ValueError, TypeError):
            requests = "unreadable"
    report["requests"] = requests
    if rec["timed_out"] or rec["exit"] == AUTHOR_BUDGET_EXIT:
        cause = "budget_exceeded"
    elif rec["exit"] != 0:
        cause = "infrastructure_abort"
    elif requests == "unreadable":
        cause = "infrastructure_abort"
    elif isinstance(requests, int) and requests > budget["max_requests_per_run"]:
        cause = "budget_exceeded"

    # 2. copy ban (runner-held provenance, never the editable in-project one)
    if cause is None:
        started = time.monotonic()
        copy = gcc.check(project, provenance, suite)
        report["phases"]["copy"] = {"verdict": copy["verdict"], "findings": copy["findings"],
                                    "authored_files": copy["authored_files"],
                                    "seconds": round(time.monotonic() - started, 3)}
        if copy["verdict"] != "pass":
            cause = "requirement_or_game_logic"

    # 3. build into a clean runner-owned target directory
    if cause is None:
        if target.exists():
            shutil.rmtree(target)
        rec = run_phase([cargo, "build", "--release"], cwd=project, env=env, deadline=deadline)
        report["phases"]["build"] = rec
        if rec["timed_out"]:
            cause = "budget_exceeded"
        elif rec["exit"] != 0:
            cause = "authoring_or_compile"

    # 4. final player
    if cause is None:
        if player is None:
            report["phases"]["player"] = {"skipped": "no --player command"}
            cause = "input_view_or_delivery"
        else:
            rec = run_phase(_fmt(player, values), cwd=project, env=env, deadline=deadline, cap=PLAYER_CAP_SECONDS)
            report["phases"]["player"] = rec
            if rec["timed_out"] and time.monotonic() >= deadline:
                cause = "budget_exceeded"
            elif rec["timed_out"] or rec["exit"] != 0:
                cause = "input_view_or_delivery"

    report["clock_seconds"] = round(time.monotonic() - clock, 3)
    report["runner_phases"] = "pass" if cause is None else "fail"

    # Behaviour oracle: runner work, so it is off the authoring clock with its own cap.
    if cause is not None:
        state, note = "failed", f"runner phase {list(report['phases'])[-1]} failed"
        report["oracle"] = "not run"
    elif not has_oracle:
        state, cause = "aborted", "not_started_or_unresolved"
        note = "oracle_pending: runner phases passed"
        report["oracle"] = f"pending (#620: no behaviour oracle for {task_id})"
    else:
        verdict = gso.run(task_id, _fmt(probe or "{target}/release/player", values), int(seed), suite=suite,
                          seconds=ORACLE_CAP_SECONDS, scratch=runner, env=env)
        report["oracle"] = verdict
        if verdict["verdict"] == "pass":
            state, note = "succeeded", "oracle passed every acceptance id"
        elif verdict["verdict"] == "fail":
            state, cause = "failed", verdict["failure_class"]
            note = "oracle failed " + ",".join(i for i, c in verdict["checks"].items() if c["result"] == "fail")
        else:
            state, cause, note = "aborted", "not_started_or_unresolved", "oracle_inconclusive"
    report["failure_class"] = cause
    report["result"] = state
    report_path = runner / "runner-report.json"
    report_path.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    gl.append_event(ledger, run_id, state, cause=cause, note=note, evidence=[report_path, *sorted(p for p in author_dir.iterdir() if p.is_file())])
    report["report_path"] = str(report_path)
    return report


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--ledger", type=Path, required=True)
    parser.add_argument("--run", required=True)
    parser.add_argument("--work", type=Path, required=True)
    parser.add_argument("--author", required=True)
    parser.add_argument("--player")
    parser.add_argument("--probe", help="player command the oracle drives (default: {target}/release/player)")
    parser.add_argument("--engine", type=Path, help="pinned engine tree (default: git archive of the pin into WORK/engine)")
    parser.add_argument("--wall-seconds", type=int, help="lower the clock for rehearsals; never above the suite budget")
    parser.add_argument("--cargo", default="cargo")
    args = parser.parse_args(argv)
    try:
        report = execute(args.ledger.resolve(), args.run, args.work.resolve(), author=args.author,
                         player=args.player, engine=args.engine, wall_seconds=args.wall_seconds, cargo=args.cargo,
                         probe=args.probe)
    except (RunnerError, gl.LedgerError, gsm.SuiteError, OSError, KeyError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    print(json.dumps({k: report[k] for k in ("run", "result", "runner_phases", "failure_class", "clock_seconds",
                                             "prep_seconds", "report_path")}, ensure_ascii=False))
    if report["result"] == "failed":
        return 1
    return 3 if isinstance(report["oracle"], dict) and report["result"] == "aborted" else 0


if __name__ == "__main__":
    sys.exit(main())
