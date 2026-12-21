"""Tests for game_suite_ledger.py; run `python3 -B -m unittest tools.test_game_suite_ledger`."""
from __future__ import annotations

import json
from pathlib import Path
import tempfile
import unittest

from tools import game_suite_ledger as gl
from tools import game_suite_manifest as gsm

D1 = "game-suite-v1/delivery/s1101"
D2 = "game-suite-v1/delivery/s2202"
A3 = "game-suite-v1/action/s3303"


class GameSuiteLedgerTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.base = Path(self._tmp.name)
        if gl.git_worktree_of(self.base) is not None:
            self.skipTest("temporary directory is inside a git worktree")
        self.root = self.base / "ledger"
        gl.init(self.root)

    def tearDown(self):
        self._tmp.cleanup()

    def test_init_plans_nine_runs_and_is_a_rehearsal_until_approved(self):
        ledger = gl.load_ledger(self.root)
        self.assertEqual(ledger["runs"], gsm.plan(gsm.load(gsm.DEFAULT)))
        self.assertEqual(ledger["suite_digest"], gsm.FROZEN["game-suite-v1"])
        self.assertFalse(ledger["counts_toward_success_rate"])

    def test_init_refuses_a_root_inside_git(self):
        with self.assertRaisesRegex(gl.LedgerError, "inside the git worktree"):
            gl.init(gsm.ROOT / "target" / "suite-ledger-should-not-exist")
        self.assertFalse((gsm.ROOT / "target" / "suite-ledger-should-not-exist").exists())

    def test_init_refuses_to_reuse_a_root(self):
        with self.assertRaisesRegex(gl.LedgerError, "already holds"):
            gl.init(self.root)

    def test_empty_ledger_counts_every_run_as_unresolved(self):
        s = gl.summary(self.root)
        self.assertEqual((s["denominator"], s["succeeded"], s["success_rate"]), (9, 0, "0/9"))
        self.assertEqual(s["by_class"]["not_started_or_unresolved"], 9)

    def test_abort_then_success_keeps_history(self):
        gl.append_event(self.root, D1, "started")
        gl.append_event(self.root, D1, "aborted", cause="infrastructure_abort", note="runner host rebooted")
        gl.append_event(self.root, D1, "resumed")
        gl.append_event(self.root, D1, "succeeded")
        o = gl.summary(self.root)["runs"][D1]
        self.assertEqual((o["result"], o["class"], o["segments"]), ("success", None, 2))
        self.assertEqual(o["aborts"], ["infrastructure_abort"])

    def test_failure_class_is_the_final_cause(self):
        gl.append_event(self.root, D2, "started")
        gl.append_event(self.root, D2, "failed", cause="authoring_or_compile")
        s = gl.summary(self.root)
        self.assertEqual(s["runs"][D2]["class"], "authoring_or_compile")
        self.assertEqual(s["by_class"]["authoring_or_compile"], 1)
        self.assertEqual(s["by_class"]["not_started_or_unresolved"], 8)

    def test_an_intervention_turns_a_later_success_into_a_failure(self):
        gl.append_event(self.root, A3, "started")
        gl.append_event(self.root, A3, "aborted", cause="human_intervention")
        gl.append_event(self.root, A3, "resumed")
        gl.append_event(self.root, A3, "succeeded")
        o = gl.summary(self.root)["runs"][A3]
        self.assertEqual((o["result"], o["class"], o["interventions"]), ("failure", "human_intervention", 1))

    def test_running_or_aborted_runs_stay_unresolved(self):
        gl.append_event(self.root, D1, "started")
        gl.append_event(self.root, D2, "started")
        gl.append_event(self.root, D2, "aborted", cause="budget_exceeded")
        runs = gl.summary(self.root)["runs"]
        self.assertEqual(runs[D1]["class"], "not_started_or_unresolved")
        self.assertEqual(runs[D2]["class"], "not_started_or_unresolved")

    def test_state_machine_rules(self):
        cases = [
            (lambda: gl.append_event(self.root, D1, "succeeded"), "cannot follow None"),
            (lambda: gl.append_event(self.root, D1, "resumed"), "cannot follow None"),
            (lambda: gl.append_event(self.root, D1, "failed"), "needs --cause"),
            (lambda: gl.append_event(self.root, D1, "started", cause="budget_exceeded"), "does not take"),
            (lambda: gl.append_event(self.root, D1, "failed", cause="bad_luck"), "unknown failure class"),
            (lambda: gl.append_event(self.root, D1, "paused"), "unknown state"),
            (lambda: gl.append_event(self.root, "game-suite-v1/delivery/s9999", "started"), "not a planned run"),
        ]
        for call, fragment in cases:
            with self.subTest(fragment=fragment):
                with self.assertRaisesRegex(gl.LedgerError, fragment):
                    call()
        gl.append_event(self.root, D1, "started")
        gl.append_event(self.root, D1, "succeeded")
        with self.assertRaisesRegex(gl.LedgerError, "append-only"):
            gl.append_event(self.root, D1, "failed", cause="requirement_or_game_logic")

    def test_never_started_run_may_be_recorded_as_failed(self):
        gl.append_event(self.root, D1, "failed", cause="infrastructure_abort", note="provider unavailable")
        self.assertEqual(gl.summary(self.root)["runs"][D1]["class"], "infrastructure_abort")

    def test_evidence_is_copied_and_hashed(self):
        src = self.base / "oracle.json"
        src.write_text('{"pass": true}', encoding="utf-8")
        gl.append_event(self.root, D1, "started")
        event = gl.append_event(self.root, D1, "succeeded", evidence=[src])
        item = event["evidence"][0]
        self.assertEqual(item["source_name"], "oracle.json")
        self.assertTrue((self.root / item["path"]).is_file())
        src.write_text("changed later", encoding="utf-8")  # the copy is what counts
        gl.summary(self.root)
        (self.root / item["path"]).write_text('{"pass": false}', encoding="utf-8")
        with self.assertRaisesRegex(gl.LedgerError, "missing or changed"):
            gl.summary(self.root)

    def test_tampering_breaks_the_chain(self):
        gl.append_event(self.root, D1, "started")
        gl.append_event(self.root, D1, "failed", cause="requirement_or_game_logic")
        path = self.root / "runs" / "delivery" / "s1101" / "events.jsonl"
        lines = path.read_text(encoding="utf-8").splitlines()
        forged = json.loads(lines[1]); forged["state"] = "succeeded"; forged["cause"] = None
        path.write_text(lines[0] + "\n" + json.dumps(forged) + "\n", encoding="utf-8")
        with self.assertRaisesRegex(gl.LedgerError, "hash chain broken"):
            gl.summary(self.root)
        path.write_text(lines[1] + "\n", encoding="utf-8")  # dropping the first event
        with self.assertRaisesRegex(gl.LedgerError, "bad format, seq"):
            gl.summary(self.root)

    def test_cli_exit_codes(self):
        self.assertEqual(gl.main(["event", "--root", str(self.root), "--run", D1, "--state", "started"]), 0)
        self.assertEqual(gl.main(["event", "--root", str(self.root), "--run", D1, "--state", "started"]), 1)
        self.assertEqual(gl.main(["verify", "--root", str(self.root)]), 0)
        self.assertEqual(gl.main(["summary", "--root", str(self.base / "missing")]), 1)


if __name__ == "__main__":
    unittest.main()
