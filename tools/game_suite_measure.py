#!/usr/bin/env python3
"""Run every not-yet-started run of an approved suite with the Claude author.

  python3 tools/game_suite_measure.py --root DIR [--jobs 2] [--suite suite-v2.json]

DIR (outside git) receives ledger/, engine/ and one work folder per run. A run is
started once; restarting this command never repeats it. Launching stops after an
infrastructure abort, so an outage or usage limit does not burn the other runs.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import shlex
import shutil
import sys
import threading

sys.path.insert(0, str(Path(__file__).resolve().parent))
import game_suite_ledger as gl  # noqa: E402
import game_suite_manifest as gsm  # noqa: E402
import game_suite_runner as gr  # noqa: E402

# Starts the final player through the observation contract and closes it; must exit 0.
PLAYER = """sh -c 'printf "%s\\n" "{{\\"op\\":\\"quit\\"}}" | "$0" --probe --seed {seed}' {target}/release/player"""


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--suite", type=Path, default=gsm.ROOT / "tools/game_suite/suite-v2.json")
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--deny", action="append", default=[], help="extra path hidden from the author")
    args = parser.parse_args()
    root = args.root.resolve()
    ledger = root / "ledger"
    if not (ledger / "ledger.json").exists():
        gl.init(ledger, args.suite)
    engine = gr.pinned_engine(root)
    plan = gl.load_ledger(ledger)["runs"]
    order = sorted(plan, key=lambda run: run.split("/")[2])  # every task once before a second seed
    work = {run: root / "work" / "-".join(run.split("/")[1:]) for run in plan}
    for path in work.values():
        path.mkdir(parents=True, exist_ok=True)
    stop = threading.Event()

    def one(run: str) -> None:
        if stop.is_set() or gl.read_events(ledger, run):
            return
        # Only this session's own state: hide the repository, the ledger and every other run.
        home = Path.home()
        deny = [gsm.ROOT, ledger, home / ".claude", home / ".ssh", *args.deny, *(p for r, p in work.items() if r != run)]
        author = shlex.join([sys.executable, "-B", str(gsm.ROOT / "tools/game_suite_claude_author.py"),
                             "--suite", str(args.suite.resolve()), "--engine", str(engine),
                             *(part for p in deny for part in ("--deny", str(p)))])
        report = gr.execute(ledger, run, work[run], author=author, player=PLAYER, engine=engine)
        if report["failure_class"] == "infrastructure_abort":
            stop.set()
        shutil.rmtree(work[run] / Path(*run.split("/")[1:]) / "target", ignore_errors=True)
        print(json.dumps({k: report.get(k) for k in ("run", "result", "failure_class", "requests", "clock_seconds")}), flush=True)

    with ThreadPoolExecutor(args.jobs) as pool:
        list(pool.map(one, order))
    print(json.dumps(gl.summary(ledger), ensure_ascii=False, indent=2))
    return 3 if stop.is_set() else 0


if __name__ == "__main__":
    sys.exit(main())
