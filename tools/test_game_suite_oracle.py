"""Tests for game_suite_oracle.py; run `python3 -B -m unittest tools.test_game_suite_oracle`.

Small Python games speak the observation contracts. One correct build must pass,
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
SPEED, LIMIT, TOUCH = ONE // {"slow_walls": 8, "hop_walls": 1}.get(defect, 4), 12 * ONE, ONE // 2
# A cup that opens to the left stands between the start and the cargo on the right.
WALLS = [(3, -5, 4, 5), (0, 4, 4, 5), (0, -5, 4, -4)] if defect in ("walls", "slow_walls", "hop_walls", "sealed") else []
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
    if defect == "hop_walls":  # one cell, then a pause of 4 ticks
        g["wait"] = max(0, g.get("wait", 0) - 1)
        if g["wait"]:
            dx = dy = 0
        elif dx or dy:
            g["wait"] = 5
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

# Same argv. A one-cell-wide player in a walled map; `grid` jumps a whole cell every 4 ticks.
FAKE_PUZZLE = r'''
import hashlib, json, random, sys
defect, seed = sys.argv[1], int(sys.argv[4])
ONE = 1 << 16
MAP = ["###########",
       "#...#..0..#",
       "#.P.#.....#",
       "#...#.###.#",
       "#.......#.D",
       "#.1.T.#.#.#",
       "#.....#...#",
       "###.###.T.#",
       "#....2....#",
       "###########"]
if defect == "open_floor":  # no solid switches: they are walked over
    MAP = [row.replace("#.", "..") if 0 < i < 9 else row for i, row in enumerate(MAP)]
    MAP = [row if i in (0, 9) else "#" + row[1:] for i, row in enumerate(MAP)]
if defect == "sealed":
    MAP[4] = "#.......#.#"
    MAP[1] = "#...#..0.#D"
CELLS = {(x, -y): c for y, row in enumerate(MAP) for x, c in enumerate(row)}
def find(ch):
    return [list(k) for k, c in sorted(CELLS.items()) if c == ch]
SWITCHES = [find(str(i))[0] for i in range(3)]
DOOR, TRAPS = find("D")[0], find("T")
r = random.Random(seed)
CODE = [True] * 3 if defect == "all_on" else [bool(int(b)) for b in format(r.randrange(1, 7), "03b")]
if defect == "other_seed_all_off" and seed == 2202:
    CODE = [False] * 3
SPEED = ONE if defect == "grid" else ONE // 8
SOLID = defect not in ("open_floor", "floor_no_space")
DIRS = {"Right": (1, 0), "Left": (-1, 0), "Up": (0, 1), "Down": (0, -1)}

def fresh():
    x, y = find("P")[0]
    return {"tick": 0, "player": [x * ONE, y * ONE], "face": [0, -1], "on": [False] * 3, "open": False,
            "space": False, "screen": "playing", "wait": 0, "slide": [0, 0]}

g = fresh()
extra = 0

def observe():
    state = {"screen": g["screen"], "cell": ONE, "player": g["player"],
             "switches": [{"pos": [c * ONE for c in p], "on": on} for p, on in zip(SWITCHES, g["on"])],
             "door": {"pos": [c * ONE for c in DOOR], "open": g["open"]}, "traps": [[c * ONE for c in t] for t in TRAPS]}
    body = {"tick": 1} if defect == "constant_checksum" else [g, extra]
    sums = hashlib.sha256(json.dumps(body).encode()).hexdigest()[:16]
    print(json.dumps({"tick": g["tick"], "checksum": sums, "state": state}), flush=True)

def solid(c):
    if c == "#" or c == "D" and not g["open"] and defect not in ("ghost_door", "clear_when_closed"):
        return True
    return c == "D" and defect == "stuck_door" or SOLID and c in "012"

def blocked(x, y):
    near = {(a, b) for a in (x // ONE, -(-x // ONE)) for b in (y // ONE, -(-y // ONE))}
    return any(solid(CELLS.get(cell, ".")) for cell in near)

def touches(cell, reach):
    return max(abs(g["player"][i] - cell[i] * ONE) for i in (0, 1)) * 4 <= reach

def space():
    ahead = [g["player"][i] + g["face"][i] * ONE for i in (0, 1)]
    for i, s in enumerate(SWITCHES):
        gap = max(abs(ahead[k] - s[k] * ONE) for k in (0, 1))
        if gap * 2 <= ONE or defect == "remote" or defect == "any_place" and i == 0:
            if defect == "remote" and i != 1:
                continue
            g["on"][i] = not g["on"][i]
            if defect == "two_switches":
                g["on"][i - 1] = not g["on"][i - 1]
            return

def step(keys):
    global g, extra
    if g["screen"] != "playing" and "R" in keys:
        g = fresh()
        if defect == "bad_restart":
            g["on"][0] = True
        return
    g["tick"] += 1
    if defect == "wall_clock":
        extra = random.SystemRandom().random()
    if g["screen"] == "cleared" or g["screen"] == "failed" and defect != "walking_dead":
        if defect == "revive" and g["screen"] == "failed" and "Space" in keys:
            g["screen"] = "playing"
        return
    way = next((DIRS[k] for k in ("Left", "Right", "Up", "Down") if k in keys), None)
    if defect == "no_left" and way == (-1, 0):
        way = None
    if defect == "slide":
        if way:
            g["slide"] = list(way)
        way = g["slide"] if any(g["slide"]) else None
    if way:
        g["face"] = list(way)
    g["wait"] = max(0, g["wait"] - 1)
    if way and not g["wait"]:
        x, y = (g["player"][i] + way[i] * SPEED for i in (0, 1))
        if not blocked(x, y):
            g["player"] = [x, y]
            if defect == "grid":
                g["wait"] = 4
    if "Space" in keys and (not g["space"] or defect == "auto_repeat") and defect not in ("no_space", "floor_no_space"):
        space()
    g["space"] = "Space" in keys
    right = g["on"] == CODE
    if defect == "two_codes":
        right = right or g["on"] == [not c for c in CODE]
    g["open"] = right or defect == "latched" and g["open"]
    if defect == "never_opens":
        g["open"] = False
    if any(touches(t, ONE) for t in TRAPS) and defect != "no_trap":
        g["screen"] = "failed"
    if touches(DOOR, ONE) and (g["open"] or defect == "clear_when_closed") and defect != "no_clear":
        g["screen"] = "cleared"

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
            g["on"] = [False] * 3
            g["tick"] = 0
    observe()
    if q["op"] == "quit":
        sys.exit(4 if defect == "bad_exit" else 0)
'''

# Same argv. Enemies chase in an open arena; the attack reaches 1.5 cells ahead.
FAKE_ACTION = r'''
import hashlib, json, random, sys
defect, seed = sys.argv[1], int(sys.argv[4])
ONE = 1 << 16
SPEED, CHASE, TOUCH, LIMIT = ONE // 8, ONE // 14, ONE * 3 // 4, 8 * ONE
SWING, REST = 8, 0 if defect == "free_attack" else 24
RUSH, COOL = 6, {"short_cooldown": 30, "long_cooldown": 180}.get(defect, 60)
DIRS = {"Right": (1, 0), "Left": (-1, 0), "Up": (0, 1), "Down": (0, -1)}
WALLS = [(-3, 2, 3, 3), (-3, -3, 3, -2)] if defect == "walls" else []

def fresh():
    r = random.Random(seed)
    spots = [(sx * r.randrange(4, 8) * ONE, sy * r.randrange(4, 8) * ONE) for sx in (-1, 1) for sy in (-1, 1)]
    return {"tick": 0, "player": [0, 0], "face": [1, 0], "health": 3, "safe": 0, "screen": "playing",
            "foes": [[x, y, 2, 0] for x, y in spots], "attack": [0, 0], "dash": [0, 0], "way": [1, 0],
            "keys": [], "slide": [0, 0], "queued": 0}

g = fresh()
extra = 0

def observe():
    skill = lambda s: {"active": s[0] > 0, "cooldown": s[1]}
    dash = skill(g["dash"])
    if defect == "no_cooldown":
        dash["cooldown"] = 0
    state = {"screen": g["screen"], "touch": TOUCH, "player": g["player"], "health": g["health"],
             "enemies": [{"pos": f[:2], "hp": f[2]} for f in g["foes"]], "attack": skill(g["attack"]), "dash": dash}
    body = {"tick": 1} if defect == "constant_checksum" else [g, extra]
    sums = hashlib.sha256(json.dumps(body).encode()).hexdigest()[:16]
    print(json.dumps({"tick": g["tick"], "checksum": sums, "state": state}), flush=True)

def move(body, dx, dy):
    x, y = (max(-LIMIT, min(LIMIT, body[i] + d)) for i, d in enumerate((dx, dy)))
    if not any(a * ONE < x < c * ONE and b * ONE < y < d * ONE for a, b, c, d in WALLS):
        body[:2] = [x, y]

def start_dash():
    g["dash"], g["way"] = [0 if defect == "dead_dash" else RUSH, COOL], list(g["face"])

def step(keys):
    global g, extra
    if g["screen"] != "playing":
        if "R" in keys:
            g = fresh()
            g["health"] -= defect == "bad_restart"
            return
        g["tick"] += 1
        if defect == "undead" and g["screen"] == "lost":
            g["screen"] = "playing"
        if defect == "late_hurt" and g["screen"] == "won":
            g["health"] -= 1
        return
    g["tick"] += 1
    if defect == "wall_clock":
        extra = random.SystemRandom().random()
    pressed = [k for k in keys if k not in g["keys"]]
    if defect == "auto_attack" and "J" in g["keys"]:
        g["queued"] = 1
    g["keys"] = list(keys)
    for s in ("attack", "dash"):
        if defect != "stuck_cooldown" or s == "attack" or g["dash"][0]:
            g[s] = [max(0, n - 1) for n in g[s]]
    way = next((DIRS[k] for k in DIRS if k in keys and (defect, k) != ("no_left", "Left")), None)
    if way:
        g["face"] = list(way)
    if defect == "slide":
        g["slide"] = list(way) if way else g["slide"]
        way = g["slide"]
    j = "J" in pressed or defect == "auto_attack" and g["queued"] and not g["attack"][1]
    k = "K" in pressed
    dash_ok = not g["dash"][1] or defect == "spam_dash" or defect == "short_lock" and g["dash"][1] < COOL // 2
    if k and defect == "attack_locks_dash" and g["attack"][1]:
        dash_ok = False
    if j and not g["attack"][1] and not g["attack"][0] and not (defect == "dash_locks_attack" and g["dash"][1]):
        g["attack"], g["queued"] = [SWING, SWING + REST if REST else 0], 0
        for f in g["foes"]:
            f[3] = 0
        if defect == "attack_dashes":
            start_dash()
        if defect == "shared_cooldown":
            g["dash"][1] = max(g["dash"][1], 20)
    if k and dash_ok:
        start_dash()
        if defect == "dash_attacks":
            g["attack"] = [SWING, SWING + REST]
    if g["dash"][0]:
        way = g["way"]
    rate = SPEED * (3 if g["dash"][0] and defect != "slow_dash" else 1)
    if way:
        move(g["player"], way[0] * rate, way[1] * rate)
    p, face = g["player"], g["face"]
    for f in g["foes"]:
        if not f[2]:
            continue
        d = [p[0] - f[0], p[1] - f[1]]
        move(f, *(max(-CHASE, min(CHASE, n)) for n in d))
        d = [f[0] - p[0], f[1] - p[1]]
        ahead, side = d[0] * face[0] + d[1] * face[1], abs(d[0] * face[1]) + abs(d[1] * face[0])
        # the blow lands in the middle of the swing
        if g["attack"][0] == SWING // 2 and 0 <= ahead <= 3 * ONE // 2 and side <= ONE and not f[3]:
            f[2] = max(0, f[2] - {"one_hit": 2, "no_damage": 0}.get(defect, 1))
            f[3] = defect != "double_hit"
        if g["attack"][0] == SWING // 2 - 1 and defect == "double_hit" and f[2] == 1 and ahead >= 0:
            f[2] = 0
    g["safe"] = max(0, g["safe"] - 1)
    for f in g["foes"]:
        near = max(abs(f[0] - p[0]), abs(f[1] - p[1])) <= TOUCH and (f[2] or defect == "ghost")
        if near and not g["safe"] and defect != "harmless":
            g["health"] = max(0, g["health"] - (2 if defect == "double_damage" else 1))
            g["safe"] = 0 if defect == "drain" else 45
            if defect == "drain":
                break
    if defect == "far_hurt" and g["tick"] == 10:
        g["health"] -= 1
    if not any(f[2] for f in g["foes"]) and defect != "no_win":
        g["screen"] = "won"
    if defect == "early_win" and sum(f[2] > 0 for f in g["foes"]) == 1:
        g["screen"] = "won"
    if not g["health"] and defect != "immortal":
        g["screen"] = "lost"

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
            g["dash"] = [0, 0]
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
        # hop_walls: one whole cell per move with a pause in between
        with ThreadPoolExecutor(4) as pool:
            open_map, walled, slow, hop = pool.map(self.judge, ("none", "walls", "slow_walls", "hop_walls"))
        self.assertEqual(hop["verdict"], "pass", hop)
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
            gso.load_contract("racing")
        with self.assertRaisesRegex(ValueError, "not in the suite"):
            gso.run("delivery", ["true"], 7)


class SwitchPuzzleOracleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls._tmp = tempfile.TemporaryDirectory()
        cls.game = Path(cls._tmp.name) / "puzzle.py"
        cls.game.write_text(FAKE_PUZZLE)

    @classmethod
    def tearDownClass(cls):
        cls._tmp.cleanup()

    def judge(self, defect: str, seed: int = 1101, **kw):
        return gso.run("switch_puzzle", [sys.executable, "-B", str(self.game), defect], seed, **kw)

    def test_correct_games_pass_every_id(self):
        cases = [("none", 1101), ("none", 2202), ("none", 3303), ("grid", 1101), ("open_floor", 1101)]
        with ThreadPoolExecutor(4) as pool:
            reports = list(pool.map(lambda case: self.judge(*case), cases))
        for case, report in zip(cases, reports):
            with self.subTest(case):
                self.assertEqual(report["verdict"], "pass", report)
                self.assertEqual({c["result"] for c in report["checks"].values()}, {"pass"})
                self.assertEqual(len(report["checks"]), 10)

    def test_unreachable_door_is_inconclusive_not_a_game_failure(self):
        with mock.patch.object(gso, "SEARCH_STEPS", 3000):
            report = self.judge("sealed")
        self.assertEqual((report["verdict"], report["failure_class"]), ("inconclusive", None), report)
        self.assertIn("the open door", report["stuck"][0])

    def test_each_defect_is_blamed_on_its_id(self):
        logic, view, replay = "requirement_or_game_logic", "input_view_or_delivery", "determinism_or_replay"
        cases = [
            ("no_space", "toggle", logic), ("floor_no_space", "toggle", logic), ("two_switches", "toggle", logic),
            ("auto_repeat", "toggle", logic), ("remote", "toggle", logic), ("any_place", "toggle", logic),
            ("two_codes", "door_rule", logic), ("latched", "door_rule", logic), ("never_opens", "door_rule", logic),
            ("all_on", "not_all_on", logic), ("other_seed_all_off", "not_all_on", logic),
            ("ghost_door", "exit_clear", logic), ("clear_when_closed", "exit_clear", logic),
            ("stuck_door", "exit_clear", logic), ("no_clear", "exit_clear", logic),
            ("no_trap", "trap_fail", logic), ("walking_dead", "trap_fail", logic), ("revive", "trap_fail", logic),
            ("slide", "input_release", view), ("no_left", "player_runs", view), ("bad_exit", "player_runs", view),
            ("bad_load", "save_reload", replay), ("wall_clock", "save_reload", replay),
            ("bad_restart", "restart", replay), ("constant_checksum", "replay_recheck", replay),
        ]
        suite = gso.gsm.validate(gso.gsm.load(gso.gsm.DEFAULT))
        one_seed = {**suite, "seeds": [1101]}  # the other seeds' maps cost 2/3 of the time

        def judge(case):
            return self.judge(case[0], suite=suite if case[0].startswith("other_seed") else one_seed)

        with mock.patch.object(gso, "SEARCH_STEPS", 6000), ThreadPoolExecutor(4) as pool:
            reports = list(pool.map(judge, cases))
        for (defect, check, cause), report in zip(cases, reports):
            with self.subTest(defect):
                failed = [i for i, c in report["checks"].items() if c["result"] == "fail"]
                self.assertEqual(failed, [check], report)
                self.assertEqual((report["verdict"], report["failure_class"]), ("fail", cause))


class ActionOracleTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls._tmp = tempfile.TemporaryDirectory()
        cls.game = Path(cls._tmp.name) / "action.py"
        cls.game.write_text(FAKE_ACTION)

    @classmethod
    def tearDownClass(cls):
        cls._tmp.cleanup()

    def judge(self, defect: str, seed: int = 1101, **kw):
        return gso.run("action", [sys.executable, "-B", str(self.game), defect], seed, **kw)

    def test_correct_games_pass_every_id(self):
        cases = [("none", 1101), ("none", 2202), ("none", 3303), ("walls", 1101), ("free_attack", 1101),
                 ("short_cooldown", 1101), ("long_cooldown", 1101)]
        with ThreadPoolExecutor(4) as pool:
            reports = list(pool.map(lambda case: self.judge(*case), cases))
        for case, report in zip(cases, reports):
            with self.subTest(case):
                self.assertEqual(report["verdict"], "pass", report)
                self.assertEqual({c["result"] for c in report["checks"].values()}, {"pass"})
                self.assertEqual(len(report["checks"]), 10)

    def test_a_search_that_finds_no_win_is_inconclusive(self):
        with mock.patch.object(gso, "SEARCH_STEPS", 300):
            report = self.judge("none")
        self.assertEqual((report["verdict"], report["failure_class"]), ("inconclusive", None), report)
        self.assertIn("could not defeat all 4 enemies", report["stuck"][0])

    def test_touching_again_after_coming_apart_is_a_new_contact(self):
        # 2026-12-22 Rust rehearsal: the player walked back into an enemy that a touch had thrown off
        def moment(gap: int, health: int):
            foes = [{"pos": [x, 0], "hp": 2} for x in (gap, 10**6, 10**6, 10**6)]
            return {"touch": 100, "player": [0, 0], "health": health, "enemies": foes}

        def play(gaps_and_health):
            p = object.__new__(gso.ActionPlayer)
            p.hurts, p.apart = [], [0] * 4
            states = [moment(*m) for m in gaps_and_health]
            for tick, (old, new) in enumerate(zip(states, states[1:]), 1):
                p._check_damage(old, new, tick)

        play([(120, 3), (90, 2), (150, 2), (90, 1)])
        with self.assertRaises(gso.Fail) as caught:
            play([(120, 3), (90, 2), (90, 2), (90, 1)])
        self.assertEqual(caught.exception.check, "damage_and_lose")

    def test_each_defect_is_blamed_on_its_id(self):
        logic, view, replay = "requirement_or_game_logic", "input_view_or_delivery", "determinism_or_replay"
        cases = [
            ("attack_dashes", "two_actions", logic), ("dash_attacks", "two_actions", logic),
            ("shared_cooldown", "two_actions", logic), ("attack_locks_dash", "two_actions", logic),
            ("dash_locks_attack", "two_actions", logic),
            ("no_cooldown", "dash_cooldown", logic), ("spam_dash", "dash_cooldown", logic),
            ("short_lock", "dash_cooldown", logic), ("stuck_cooldown", "dash_cooldown", logic),
            ("slow_dash", "dash_cooldown", logic), ("dead_dash", "dash_cooldown", logic),
            ("one_hit", "enemy_hp", logic), ("double_hit", "enemy_hp", logic), ("no_damage", "enemy_hp", logic),
            ("double_damage", "damage_and_lose", logic), ("drain", "damage_and_lose", logic),
            ("harmless", "damage_and_lose", logic), ("far_hurt", "damage_and_lose", logic),
            ("immortal", "damage_and_lose", logic), ("undead", "damage_and_lose", logic),
            ("no_win", "win_state", logic), ("early_win", "win_state", logic), ("late_hurt", "win_state", logic),
            ("slide", "input_release", view), ("auto_attack", "input_release", view),
            ("no_left", "player_runs", view), ("bad_exit", "player_runs", view),
            ("bad_load", "save_reload", replay), ("wall_clock", "save_reload", replay),
            ("bad_restart", "restart", replay), ("constant_checksum", "replay_recheck", replay),
        ]
        with mock.patch.object(gso, "SEARCH_STEPS", 20000), ThreadPoolExecutor(4) as pool:
            reports = list(pool.map(lambda case: self.judge(case[0]), cases))
        for (defect, check, cause), report in zip(cases, reports):
            with self.subTest(defect):
                failed = [i for i, c in report["checks"].items() if c["result"] == "fail"]
                self.assertEqual(failed, [check], report)
                self.assertEqual((report["verdict"], report["failure_class"]), ("fail", cause))


if __name__ == "__main__":
    unittest.main()
