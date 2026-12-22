"""Tests for game_suite_manifest.py; run `python3 -B -m unittest tools.test_game_suite_manifest`."""
from __future__ import annotations

import copy
import unittest

from tools import game_suite_manifest as gs


class GameSuiteManifestTests(unittest.TestCase):
    def setUp(self):
        self.value = gs.load(gs.DEFAULT)

    def mutated(self, change):
        value = copy.deepcopy(self.value)
        change(value)
        # Re-pin the digest so each test exercises the rule, not only the freeze.
        return value, {value["suite_id"]: gs.digest(value)}

    def assertRejects(self, change, fragment):
        value, frozen = self.mutated(change)
        with self.assertRaisesRegex(gs.SuiteError, fragment):
            gs.validate(value, frozen=frozen)

    def test_frozen_suite_is_valid(self):
        gs.validate(self.value)
        self.assertEqual(gs.main(["--check"]), 0)

    def test_plan_is_nine_preregistered_runs(self):
        runs = gs.plan(self.value)
        self.assertEqual(len(runs), 9)
        self.assertEqual(len(set(runs)), 9)
        self.assertEqual(runs[0], "game-suite-v1/delivery/s1101")
        self.assertEqual(runs[-1], "game-suite-v1/action/s3303")

    def test_any_edit_breaks_the_freeze(self):
        value = copy.deepcopy(self.value)
        value["tasks"][0]["prompt"] += " "
        with self.assertRaisesRegex(gs.SuiteError, "differs from the frozen"):
            gs.validate(value)
        value = copy.deepcopy(self.value)
        value["seeds"] = [1101, 2202, 3304]
        with self.assertRaisesRegex(gs.SuiteError, "differs from the frozen"):
            gs.validate(value)

    def test_unregistered_suite_is_rejected(self):
        value = copy.deepcopy(self.value)
        value["suite_id"] = "game-suite-unregistered"
        with self.assertRaisesRegex(gs.SuiteError, "not registered"):
            gs.validate(value)

    def test_seed_rules(self):
        self.assertRejects(lambda v: v.update(seeds=[1, 2]), "three seeds")
        self.assertRejects(lambda v: v.update(seeds=[1, 1, 2]), "distinct")
        self.assertRejects(lambda v: v.update(seeds=[1, 2, -3]), "u32")
        self.assertRejects(lambda v: v.update(seeds=[1, 2, True]), "u32")

    def test_budget_rules(self):
        self.assertRejects(lambda v: v["budget"].update(max_interventions=1), "interventions")
        self.assertRejects(lambda v: v["budget"].update(extend_after_failure=True), "extended")
        self.assertRejects(lambda v: v["budget"].update(wall_seconds_per_run=0), "wall_seconds")
        self.assertRejects(lambda v: v["budget"].update(includes=["build"]), "downtime")

    def test_model_approval_rules(self):
        self.assertRejects(lambda v: v["model"].update(provider="anything"), "must not name a provider")
        self.assertRejects(lambda v: v.update(status="approved"), "must pin provider")

        def mock(v):
            v["status"] = "approved"
            v["model"].update(provider="mock", version="1", token_budget=1, cost_budget_usd=1)
        self.assertRejects(mock, "mock runs do not count")

    def test_task_and_acceptance_rules(self):
        self.assertRejects(lambda v: v["tasks"].reverse(), "in that order")
        self.assertRejects(lambda v: v["tasks"][1].update(prompt="짧다"), "too short")
        self.assertRejects(lambda v: v["tasks"][2]["acceptance"].append({"id": "restart", "check": "x" * 30}),
                           "repeats a common")
        self.assertRejects(lambda v: v["common_acceptance"].pop(), "common acceptance")
        self.assertRejects(lambda v: v["failure_classes"].pop(), "failure classes")
        self.assertRejects(lambda v: v["forbidden_sources"].append("examples/no-such"), "does not exist")
        self.assertRejects(lambda v: v["start"].update(kind="existing_fixture"), "new user project")


if __name__ == "__main__":
    unittest.main()
