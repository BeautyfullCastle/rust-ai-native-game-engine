"""Tests for game_suite_oracle.py; run `python3 -B -m unittest tools.test_game_suite_oracle`.

A small Python game speaks the observation contract. One correct build must pass,
also with walls that straight lines cannot cross; each deliberate defect must be
blamed on its own acceptance id.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

from tools import game_suite_oracle as gso

# argv: DEFECT --probe --seed N
FAKE_GAME = r'''
import hashlib, json, random, sys
defect, seed = sys.argv[1], int(sys.argv[4])
ONE = 1 << 16
SPEED, LIMIT, TOUCH = ONE // (8 if defect == "slow_walls" else 4), 12 * ONE, ONE // 2
# A cup that opens to the left stands between the start and the cargo on the right.
WALLS = [(3, -5, 4, 5), (0, 4, 4, 5), (0, -5, 4, -4)] if defect in ("walls", "slow_walls", "sealed") else []
if defect == "sealed":
    WALLS = [(-4, 3, 4, 4), (-4, -4, 4, -3), (-4, -4, -3, 4), (3, -4, 4, 4)]

def fresh():
    r = random.Random(0 if defect == "same_layout" else seed)
    xs = r.sample(range(5, 11), 3)
    return {"tick": 0, "player": [0, 0], "drop": [-8 * ONE, 0], "score": 0, "slide": [0, 0],
            "cargo": [[xs[i] * ONE, (i * 6 - 6 + r.randrange(2)) * ONE, 0] for i in range(3)]}

g = fresh()
extra = 0

def observe():
    names = ["ground", "held", "delivered"]
    won = g["score"] >= 3 and defect != "no_win"
    state = {"screen": "won" if won else "playing", "player": g["player"], "dropoff": g["drop"],
             "delivered": g["score"], "cargo": [{"pos": c[:2], "state": names[c[2]]} for c in g["cargo"]]}
    body = {"tick": 1} if defect == "constant_checksum" else [g, extra]
    sums = hashlib.sha256(json.dumps(body).encode()).hexdigest()[:16]
    print(json.dumps({"tick": g["tick"], "checksum": sums, "state": state}), flush=True)

def near(a, b):
    return max(abs(a[0] - b[0]), abs(a[1] - b[1])) <= TOUCH

def step(keys):
    global g, extra
    won = g["score"] >= 3
    if won and "R" in keys:
        g = fresh()
        if defect == "bad_restart":
            g["cargo"][0][0] += ONE
        return
    g["tick"] += 1
    if defect == "wall_clock":
        extra = random.SystemRandom().random()
    if won and defect != "late_count":
        return
    dx = ("Right" in keys) - ("Left" in keys)
    dy = ("Up" in keys) - ("Down" in keys)
    if defect == "no_up" and dy > 0:
        dy = 0
    if defect == "slide":
        if dx or dy:
            g["slide"] = [dx, dy]
        dx, dy = g["slide"]
    if defect != "slide" or dx or dy:
        p = g["player"]
        x, y = p[0] + dx * SPEED, p[1] + dy * SPEED
        if defect != "no_bounds":
            x, y = max(-LIMIT, min(LIMIT, x)), max(-LIMIT, min(LIMIT, y))
        if not any(a * ONE < x < c * ONE and b * ONE < y < d * ONE for a, b, c, d in WALLS):
            g["player"] = [x, y]
    held = [c for c in g["cargo"] if c[2] == 1]
    for c in g["cargo"]:
        if c[2] == 0 and near(g["player"], c) and (not held or defect == "two_cargo") and defect != "no_pickup":
            c[2] = 1
            held.append(c)
        if c[2] == 1:
            c[:2] = g["player"]
    if near(g["player"], g["drop"]) and held and defect != "no_delivery":
        held[0][2] = 2
        g["score"] += 2 if defect == "double_count" else 1
    if won and defect == "late_count" and g["tick"] % 7 == 0:
        g["score"] += 1

observe()
for line in sys.stdin:
    q = json.loads(line)
    if q["op"] == "step":
        step(q["keys"])
    elif q["op"] == "save":
        json.dump([g, extra], open(q["path"], "w"))
    elif q["op"] == "load":
        g, extra = json.load(open(q["path"]))
        if defect == "bad_load":
            g["score"] = 0
            g["tick"] = 0
    if defect == "chatty":
        print("debug", flush=True)
    observe()
    if q["op"] == "quit":
        sys.exit(4 if defect == "bad_exit" else 0)
'''


class GameSuiteOracleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls._tmp = tempfile.TemporaryDirectory()
        cls.game = Path(cls._tmp.name) / "game.py"
        cls.game.write_text(FAKE_GAME)

    @classmethod
    def tearDownClass(cls):
        cls._tmp.cleanup()

    def judge(self, defect: str, seed: int = 1101, **kw):
        return gso.run("delivery", [sys.executable, "-B", str(self.game), defect], seed, **kw)

    def test_correct_game_passes_every_id_for_every_seed(self):
        with ThreadPoolExecutor(3) as pool:
            reports = list(pool.map(lambda seed: self.judge("none", seed), (1101, 2202, 3303)))
        for report in reports:
            self.assertEqual(report["verdict"], "pass", report)
            self.assertIsNone(report["failure_class"])
            self.assertEqual({c["result"] for c in report["checks"].values()}, {"pass"})
            self.assertEqual(len(report["checks"]), 10)

    def test_walls_are_searched_around_with_the_games_own_save_and_load(self):
        # slow_walls: the 2026-12-21 Rust rehearsal game ran out of search budget at 1/8 cell per tick
        with ThreadPoolExecutor(3) as pool:
            open_map, walled, slow = pool.map(self.judge, ("none", "walls", "slow_walls"))
        self.assertEqual(slow["verdict"], "pass", slow)
        self.assertEqual(walled["verdict"], "pass", walled)
        self.assertGreater(walled["saves"], open_map["saves"] + 20)  # straight lines were not enough

    def test_unreachable_cargo_is_inconclusive_not_a_game_failure(self):
        with mock.patch.object(gso, "SEARCH_STEPS", 1500):
            report = self.judge("sealed")
        self.assertEqual(report["verdict"], "inconclusive", report)
        self.assertIsNone(report["failure_class"])
        self.assertTrue(report["stuck"])

    def test_time_limit_is_inconclusive(self):
        self.assertEqual(self.judge("none", seconds=0.3)["verdict"], "inconclusive")

    def test_each_defect_is_blamed_on_its_id(self):
        logic, view, replay = "requirement_or_game_logic", "input_view_or_delivery", "determinism_or_replay"
        cases = [
            ("same_layout", "seeded_layout", logic), ("no_up", "move", logic), ("no_bounds", "move", logic),
            ("slide", "input_release", view), ("no_pickup", "pickup_single", logic),
            ("two_cargo", "pickup_single", logic), ("no_delivery", "deliver_counts", logic),
            ("double_count", "deliver_counts", logic), ("no_win", "win_state", logic),
            ("bad_load", "save_reload", replay), ("wall_clock", "save_reload", replay),
            ("bad_restart", "restart", replay), ("constant_checksum", "replay_recheck", replay),
            ("chatty", "player_runs", view), ("bad_exit", "player_runs", view),
        ]
        with ThreadPoolExecutor(4) as pool:
            reports = list(pool.map(lambda case: self.judge(case[0]), cases))
        for (defect, check, cause), report in zip(cases, reports):
            with self.subTest(defect):
                failed = [i for i, c in report["checks"].items() if c["result"] == "fail"]
                self.assertEqual(failed, [check], report)
                self.assertEqual((report["verdict"], report["failure_class"]), ("fail", cause))

    def test_count_after_the_win_is_caught(self):
        report = self.judge("late_count")
        self.assertEqual(report["verdict"], "fail", report)

    def test_missing_player_fails_player_runs(self):
        report = gso.run("delivery", ["/nonexistent/player"], 1101)
        self.assertEqual(report["checks"]["player_runs"]["result"], "fail")

    def test_contract_is_frozen_and_only_known_tasks_are_judged(self):
        self.assertIn("--probe", gso.load_contract("delivery"))
        with self.assertRaisesRegex(ValueError, "no behaviour oracle"):
            gso.load_contract("action")
        with self.assertRaisesRegex(ValueError, "not in the suite"):
            gso.run("delivery", ["true"], 7)


if __name__ == "__main__":
    unittest.main()
