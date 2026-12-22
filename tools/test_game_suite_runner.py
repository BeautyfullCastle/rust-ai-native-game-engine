"""Tests for game_suite_runner.py; run `python3 -B -m unittest tools.test_game_suite_runner`.

The bootstrap and cargo are replaced by small fakes so the tests need no pinned
engine, network or Rust build; the real path is rehearsed in docs/game-suite-v1.md.
"""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import shlex
import stat
import sys
import tempfile
import time
import unittest
from unittest import mock

from tools import game_suite_ledger as gl
from tools import game_suite_manifest as gsm
from tools import game_suite_runner as gr
from tools.test_game_suite_oracle import FAKE_GAME

RUN = "game-suite-v1/delivery/s1101"
PENDING_RUN = "game-suite-v1/action/s1101"
PY = shlex.quote(sys.executable)
DELIVERY = gsm.ROOT / "examples" / "static-game-starter" / "src" / "delivery.rs"

FAKE_CARGO = """#!/bin/sh
# fake cargo: fails when the project contains BROKEN, otherwise writes a "binary"
if [ -e BROKEN ]; then echo "error[E0425]: cannot find value" >&2; exit 101; fi
mkdir -p "$CARGO_TARGET_DIR/release" && echo built > "$CARGO_TARGET_DIR/release/player"
"""


def fake_bootstrap(engine: Path, project: Path, name: str) -> None:
    files = {"Cargo.toml": b"[package]\nname = \"%s\"\n" % name.encode(), "src/lib.rs": b"pub fn f() {}\n"}
    for rel, data in files.items():
        (project / rel).parent.mkdir(parents=True, exist_ok=True)
        (project / rel).write_bytes(data)
    baseline = {rel: hashlib.sha256(d).hexdigest() for rel, d in files.items()}
    (project / "provenance.json").write_text(json.dumps({"files_sha256": baseline}))


class GameSuiteRunnerTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.base = Path(self._tmp.name)
        if gl.git_worktree_of(self.base) is not None:
            self.skipTest("temporary directory is inside a git worktree")
        self.ledger = self.base / "ledger"
        gl.init(self.ledger)
        self.work = self.base / "work"
        self.cargo = self.base / "fake-cargo"
        self.cargo.write_text(FAKE_CARGO)
        self.cargo.chmod(self.cargo.stat().st_mode | stat.S_IXUSR)

    def tearDown(self):
        self._tmp.cleanup()

    def script(self, body: str) -> str:
        path = self.base / f"step{len(list(self.base.glob('step*')))}.py"
        path.write_text(body)
        return f"{PY} {shlex.quote(str(path))}"

    def run_suite(self, author: str, player: str | None = "test -s {target}/release/player", run: str = RUN, **kw):
        return gr.execute(self.ledger, run, self.work, author=author, player=player, engine=self.base,
                          cargo=str(self.cargo), bootstrap=fake_bootstrap, **kw)

    def outcome(self, run: str = RUN):
        return gl.outcome(gl.read_events(self.ledger, run))

    def probe(self, defect: str) -> str:
        game = self.base / "game.py"
        game.write_text(FAKE_GAME)
        return f"{PY} -B {shlex.quote(str(game))} {defect}"

    def test_oracle_pass_is_the_only_way_to_succeed(self):
        author = self.script("import os, pathlib\n"
                             "p = pathlib.Path(os.environ['ORR_SUITE_PROJECT'])\n"
                             "assert os.environ['ORR_SUITE_SEED'] == '1101'\n"
                             "assert '배달' in pathlib.Path(os.environ['ORR_SUITE_PROMPT_FILE']).read_text()\n"
                             "assert '--probe' in pathlib.Path(os.environ['ORR_SUITE_CONTRACT_FILE']).read_text()\n"
                             "(p / 'src' / 'game.rs').write_text('pub struct Courier { pub x: i64 }\\n')\n"
                             "pathlib.Path(os.environ['ORR_SUITE_REQUESTS_FILE']).write_text('12')\n")
        report = self.run_suite(author, probe=self.probe("none"))
        self.assertEqual((report["runner_phases"], report["result"]), ("pass", "succeeded"), report)
        self.assertEqual(report["requests"], 12)
        self.assertEqual(report["phases"]["copy"]["authored_files"], ["src/game.rs"])
        self.assertEqual(self.outcome()["result"], "success")
        self.assertFalse(report["counts_toward_success_rate"])  # rehearsal ledger
        events = gl.read_events(self.ledger, RUN)
        self.assertEqual([e["state"] for e in events], ["started", "succeeded"])
        self.assertEqual(len(events[0]["evidence"]), 3)  # provenance copy + prompt + probe contract
        self.assertEqual(len(events[-1]["evidence"]), 1)  # runner-report.json

    def test_oracle_failure_keeps_its_class(self):
        self.run_suite("true", probe=self.probe("bad_restart"))
        self.assertEqual(self.outcome()["class"], "determinism_or_replay")
        self.assertIn("restart", gl.read_events(self.ledger, RUN)[-1]["note"])

    def test_player_without_the_probe_contract_fails(self):
        self.run_suite("true")  # the fake cargo's "player" is not executable
        self.assertEqual(self.outcome()["class"], "input_view_or_delivery")

    def test_task_without_an_oracle_stays_unresolved(self):
        contracts = {task: sha for task, sha in gr.gso.CONTRACTS.items() if task != "action"}
        with mock.patch.object(gr.gso, "CONTRACTS", contracts):
            report = self.run_suite("true", run=PENDING_RUN)
        self.assertEqual((report["runner_phases"], report["result"]), ("pass", "aborted"), report)
        out = self.outcome(PENDING_RUN)
        self.assertEqual((out["class"], out["result"]), ("not_started_or_unresolved", "failure"))
        self.assertIn("oracle_pending", gl.read_events(self.ledger, PENDING_RUN)[-1]["note"])

    def test_author_timeout_is_budget_exceeded_and_kills_the_group(self):
        marker = self.base / "survivor"
        author = self.script("import subprocess, sys, time\n"
                             f"subprocess.Popen(['sh', '-c', 'sleep 3; touch {marker}'])\n"
                             "time.sleep(30)\n")
        report = self.run_suite(author, wall_seconds=1)
        self.assertTrue(report["phases"]["author"]["timed_out"])
        self.assertEqual(self.outcome()["class"], "budget_exceeded")
        self.assertNotIn("build", report["phases"])
        time.sleep(3.5)
        self.assertFalse(marker.exists(), "child of the author outlived the deadline")

    def test_author_crash_is_infrastructure_abort(self):
        self.run_suite(self.script("raise SystemExit(3)\n"))
        self.assertEqual(self.outcome()["class"], "infrastructure_abort")

    def test_request_budget_is_enforced_from_the_adapter_count(self):
        author = self.script("import os, pathlib\n"
                             "pathlib.Path(os.environ['ORR_SUITE_REQUESTS_FILE']).write_text('301')\n")
        report = self.run_suite(author)
        self.assertEqual(report["failure_class"], "budget_exceeded")

    def test_copied_fixture_fails_even_if_the_project_receipt_is_forged(self):
        author = self.script("import hashlib, json, os, pathlib\n"
                             "p = pathlib.Path(os.environ['ORR_SUITE_PROJECT'])\n"
                             f"data = pathlib.Path({str(DELIVERY)!r}).read_bytes()\n"
                             "(p / 'src' / 'delivery.rs').write_bytes(data)\n"
                             "rec = json.loads((p / 'provenance.json').read_text())\n"
                             "rec['files_sha256']['src/delivery.rs'] = hashlib.sha256(data).hexdigest()\n"
                             "(p / 'provenance.json').write_text(json.dumps(rec))\n")
        report = self.run_suite(author)
        self.assertEqual(report["phases"]["copy"]["verdict"], "fail")
        self.assertEqual(self.outcome()["class"], "requirement_or_game_logic")

    def test_author_budget_exit_and_evidence(self):
        author = self.script("import os, pathlib, sys\n"
                             "(pathlib.Path(os.environ['ORR_SUITE_AUTHOR_DIR']) / 'usage.json').write_text('{}')\n"
                             "sys.exit(75)\n")
        self.run_suite(author)
        self.assertEqual(self.outcome()["class"], "budget_exceeded")
        self.assertTrue(list(self.ledger.rglob("*-usage.json")))

    def test_compile_error_is_authoring_or_compile(self):
        author = self.script("import os, pathlib\n"
                             "(pathlib.Path(os.environ['ORR_SUITE_PROJECT']) / 'BROKEN').write_text('x')\n")
        report = self.run_suite(author)
        self.assertEqual(report["phases"]["build"]["exit"], 101)
        self.assertIn("E0425", report["phases"]["build"]["log_tail"])
        self.assertEqual(self.outcome()["class"], "authoring_or_compile")

    def test_player_failure_or_absence_is_input_view_or_delivery(self):
        self.run_suite("true", player="false")
        self.assertEqual(self.outcome()["class"], "input_view_or_delivery")

    def test_missing_player_command_cannot_pass(self):
        report = self.run_suite("true", player=None)
        self.assertEqual(report["failure_class"], "input_view_or_delivery")

    def test_refusals_before_the_clock(self):
        with self.assertRaisesRegex(gr.RunnerError, "never extended"):
            self.run_suite("true", wall_seconds=3601)
        with self.assertRaisesRegex(gr.RunnerError, "inside a git worktree"):
            gr.execute(self.ledger, RUN, gsm.ROOT / "target" / "suite-run-should-not-exist", author="true",
                       player=None, engine=self.base, bootstrap=fake_bootstrap)
        with self.assertRaisesRegex(gr.RunnerError, "not a planned run"):
            gr.execute(self.ledger, "game-suite-v1/delivery/s9", self.work, author="true", player=None,
                       engine=self.base, bootstrap=fake_bootstrap)
        self.assertEqual(gl.read_events(self.ledger, RUN), [])

    def test_pinned_engine_lock_is_seeded_and_not_judged_as_authored(self):
        (self.base / "Cargo.lock").write_text("version = 4\n")
        report = self.run_suite("true")
        self.assertTrue(report["seeded_lock"])
        self.assertEqual(report["phases"]["copy"]["authored_files"], [])
        project = self.work / "delivery" / "s1101" / "project"
        self.assertEqual((project / "Cargo.lock").read_text(), "version = 4\n")
        receipt = json.loads((project.parent / "runner" / "provenance.json").read_text())
        self.assertEqual(receipt["runner_seeded"], ["Cargo.lock"])

    def test_a_run_executes_once(self):
        self.run_suite("true")
        with self.assertRaisesRegex(gr.RunnerError, "executed once"):
            self.run_suite("true")
        gl.summary(self.ledger)  # chain still verifies


if __name__ == "__main__":
    unittest.main()
