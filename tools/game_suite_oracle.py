#!/usr/bin/env python3
"""Behaviour oracle for the frozen design-v2 game suite (delivery task).

Drives the finished player through the observation contract in
tools/game_suite/probe-contract-<task>-v1.txt (one JSON request per line, one
observation per line) and judges the suite manifest's acceptance ids. The oracle
knows nothing about the map: it steers by observed positions, and when a wall is
in the way it searches with the game's own save/load.

Verdicts: `fail` when a check is violated, `inconclusive` when the oracle could
not drive the game far enough to judge every id, `pass` only when every id passed.
The oracle trusts the numbers the player reports; it only cross-checks them
(one checksum never stands for two states, ticks advance by one, counts agree).

Usage: python3 tools/game_suite_oracle.py --task delivery --seed N -- PLAYER [ARGS...]
(`--probe --seed N` is appended). Exit codes: 0 pass, 1 fail, 2 input error, 3 inconclusive.
"""
from __future__ import annotations

import argparse
import hashlib
import heapq
import json
import os
from pathlib import Path
import re
import selectors
import signal
import subprocess
import sys
import tempfile
import time
from typing import Any, Callable

if __package__:
    from tools import game_suite_manifest as gsm
else:  # run as a script
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import game_suite_manifest as gsm  # type: ignore

FORMAT = "orr.game-suite-oracle/1"
# Contract text is part of what a run is given, so its bytes are frozen like the suite.
CONTRACTS = {"delivery": "99e538c429e9b0fddc9b20bf4e02765e2222dbd11fca66f220a6396edf7d9797"}
RUNNER_IDS = ("builds",)  # judged by the runner, not here
LINE_LIMIT = 65536
REPLY_SECONDS = 10.0
BLOCKED_TICKS = 30   # a held direction with no movement for this long is blocked
AXIS_TICKS = 20000   # a single held direction must end within this many ticks
SEARCH_STEPS = 200_000  # per destination; a few seconds of a native player
IDLE = ()
DIRS = {"Right": (0, 1), "Left": (0, -1), "Up": (1, 1), "Down": (1, -1)}
OPPOSITE = {"Right": "Left", "Left": "Right", "Up": "Down", "Down": "Up"}
CLASS_OF = {
    "player_runs": "input_view_or_delivery", "input_release": "input_view_or_delivery",
    "restart": "determinism_or_replay", "save_reload": "determinism_or_replay",
    "replay_recheck": "determinism_or_replay",
}


class Fail(Exception):
    """The game violated one acceptance id."""

    def __init__(self, check: str, detail: str):
        super().__init__(detail)
        self.check = check


class Stuck(Exception):
    """The oracle could not reach the state it needed; says nothing about the game."""


def contract_path(task: str) -> Path:
    return gsm.ROOT / "tools" / "game_suite" / f"probe-contract-{task}-v1.txt"


def load_contract(task: str) -> str:
    if task not in CONTRACTS:
        raise ValueError(f"no behaviour oracle for task {task!r}")
    data = contract_path(task).read_bytes()
    if hashlib.sha256(data).hexdigest() != CONTRACTS[task]:
        raise ValueError(f"probe contract for {task} changed; add a new version instead")
    return data.decode("utf-8")


def _int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _vec(value: Any) -> bool:
    return isinstance(value, list) and len(value) == 2 and all(map(_int, value))


def check_observation(value: Any) -> str | None:
    """Return why `value` is not a delivery observation, or None."""
    if not isinstance(value, dict):
        return "not a JSON object"
    if "error" in value:
        return f"player error: {str(value['error'])[:200]}"
    if not _int(value.get("tick")) or value["tick"] < 0:
        return "tick must be a non-negative integer"
    if not isinstance(value.get("checksum"), str) or not re.fullmatch(r"[0-9a-f]{16}", value["checksum"]):
        return "checksum must be 16 lowercase hex digits"
    state = value.get("state")
    if not isinstance(state, dict):
        return "state is missing"
    if state.get("screen") not in ("playing", "won"):
        return "state.screen must be playing or won"
    if not _vec(state.get("player")) or not _vec(state.get("dropoff")):
        return "state.player and state.dropoff must be [int, int]"
    if not _int(state.get("delivered")):
        return "state.delivered must be an integer"
    cargo = state.get("cargo")
    if not isinstance(cargo, list) or len(cargo) != 3:
        return "state.cargo must have 3 entries"
    for item in cargo:
        if not isinstance(item, dict) or not _vec(item.get("pos")) \
                or item.get("state") not in ("ground", "held", "delivered"):
            return "each cargo needs pos [int, int] and state ground|held|delivered"
    return None


class Player:
    """One player process plus the invariants that every observation must keep."""

    def __init__(self, oracle: "Oracle", seed: int):
        self.oracle, self.seed = oracle, seed
        self.keys: list[tuple[str, ...]] = []
        self.checksums: list[str] = []
        self.contact = 0    # distance to a cargo when it was picked up
        self.still = 0      # ticks in a row that a key was held without moving
        self._buffer = b""
        self._stderr = tempfile.TemporaryFile()
        argv = [*oracle.argv, "--probe", "--seed", str(seed)]
        try:
            self.proc = subprocess.Popen(argv, cwd=oracle.scratch, env=oracle.env, stdin=subprocess.PIPE,
                                         stdout=subprocess.PIPE, stderr=self._stderr, start_new_session=True)
        except OSError as error:
            self._stderr.close()
            raise Fail("player_runs", f"cannot start {argv[0]}: {error}") from None
        oracle.players.append(self)
        self._selector = selectors.DefaultSelector()
        self._selector.register(self.proc.stdout, selectors.EVENT_READ)
        os.set_blocking(self.proc.stdout.fileno(), False)
        self.obs = self._read("start")
        if self.obs["tick"] != 0 or self.screen != "playing":
            raise Fail("player_runs", "the first observation must be tick 0 on the playing screen")
        if self.delivered != 0 or any(c["state"] != "ground" for c in self.cargo):
            raise Fail("deliver_counts", "a new game must start with 0 delivered and 3 cargo on the ground")
        self._remember(self.obs)
        self.initial = self.obs

    # --- observation shortcuts
    @property
    def state(self) -> dict[str, Any]:
        return self.obs["state"]

    @property
    def speed(self) -> int:
        return self.oracle.speed

    @property
    def pos(self) -> tuple[int, int]:
        return tuple(self.state["player"])  # type: ignore[return-value]

    @property
    def cargo(self) -> list[dict[str, Any]]:
        return self.state["cargo"]

    @property
    def delivered(self) -> int:
        return self.state["delivered"]

    @property
    def screen(self) -> str:
        return self.state["screen"]

    def held(self) -> list[int]:
        return [i for i, c in enumerate(self.cargo) if c["state"] == "held"]

    # --- protocol
    def _stderr_tail(self) -> str:
        self._stderr.seek(0, os.SEEK_END)
        self._stderr.seek(max(0, self._stderr.tell() - 400))
        return self._stderr.read().decode("utf-8", "replace").strip()

    def _read(self, what: str) -> dict[str, Any]:
        limit = time.monotonic() + REPLY_SECONDS
        while b"\n" not in self._buffer:
            if len(self._buffer) > LINE_LIMIT:
                raise Fail("player_runs", f"reply to {what} is longer than {LINE_LIMIT} bytes")
            left = min(limit, self.oracle.deadline) - time.monotonic()
            if left <= 0 or not self._selector.select(left):
                self.oracle.check_time()
                raise Fail("player_runs", f"no reply to {what} within {REPLY_SECONDS:.0f}s")
            chunk = self.proc.stdout.read(LINE_LIMIT)
            if not chunk:
                raise Fail("player_runs", f"player closed its output at {what}: {self._stderr_tail()}")
            self._buffer += chunk
        line, self._buffer = self._buffer.split(b"\n", 1)
        if self._buffer:
            raise Fail("player_runs", f"extra output after the reply to {what}")
        try:
            value = json.loads(line)
        except (ValueError, RecursionError):
            raise Fail("player_runs", f"reply to {what} is not JSON: {line[:120]!r}") from None
        problem = check_observation(value)
        if problem:
            check = {"save": "save_reload", "load": "save_reload"}.get(what, "player_runs")
            raise Fail(check, f"bad reply to {what}: {problem}")
        return value

    def _ask(self, request: dict[str, Any]) -> dict[str, Any]:
        try:
            self.proc.stdin.write(json.dumps(request).encode() + b"\n")
            self.proc.stdin.flush()
        except (BrokenPipeError, ConnectionResetError):
            raise Fail("player_runs", f"player exited before {request['op']}: {self._stderr_tail()}") from None
        return self._read(request["op"])

    def _remember(self, obs: dict[str, Any]) -> None:
        known = self.oracle.seen.setdefault((self.seed, obs["checksum"]), obs["state"])
        if known != obs["state"]:
            raise Fail("replay_recheck", f"checksum {obs['checksum']} was reported for two different states")

    def step(self, *keys: str) -> dict[str, Any]:
        self.oracle.check_time()
        before, now = self.obs, self._ask({"op": "step", "keys": list(keys)})
        self.keys.append(keys)
        self.checksums.append(now["checksum"])
        self.obs = now
        moved = now["state"]["player"] != before["state"]["player"]
        self.still = self.still + 1 if keys and not moved else 0
        self._remember(now)
        self._check_step(before, now)
        return now

    def _check_step(self, before: dict[str, Any], now: dict[str, Any]) -> None:
        if now["tick"] != before["tick"] + 1:
            raise Fail("player_runs", f"step moved tick {before['tick']} to {now['tick']}, expected +1")
        old, new = before["state"], now["state"]
        self.oracle.speed = max(self.speed, *(abs(a - b) for a, b in zip(old["player"], new["player"])))
        if len(self.held()) > 1:
            raise Fail("pickup_single", f"{len(self.held())} cargo held at tick {now['tick']}")
        for i, (was, is_) in enumerate(zip(old["cargo"], new["cargo"])):
            if was["state"] == "ground" and is_["state"] == "held":
                self.contact = max(self.contact, distance(new["player"], was["pos"]))
            if was["state"] == "delivered" and is_["state"] != "delivered":
                raise Fail("deliver_counts", f"cargo {i} was taken back after delivery")
            if was["state"] == "ground" and is_["state"] == "delivered":
                raise Fail("deliver_counts", f"cargo {i} was delivered without being carried")
        done = sum(c["state"] == "delivered" for c in new["cargo"])
        if new["delivered"] != done:
            raise Fail("deliver_counts", f"delivered count {new['delivered']} but {done} cargo delivered")
        if new["delivered"] - old["delivered"] not in (0, 1):
            raise Fail("deliver_counts", f"delivered jumped {old['delivered']} -> {new['delivered']}")
        if new["screen"] == "won" and new["delivered"] < 3:
            raise Fail("win_state", f"won with {new['delivered']} delivered")
        if old["screen"] == "won" and new["screen"] != "won":
            raise Fail("win_state", "the win state ended without a restart")

    def save(self, path: Path) -> None:
        reply = self._ask({"op": "save", "path": str(path)})
        if reply != self.obs:
            raise Fail("save_reload", "saving changed the state")
        if not path.is_file():
            raise Fail("save_reload", "save wrote no file")

    def load(self, path: Path, expected: dict[str, Any]) -> None:
        self.obs = self._ask({"op": "load", "path": str(path)})
        if self.obs != expected:
            raise Fail("save_reload", f"load gave tick {self.obs['tick']} checksum {self.obs['checksum']}, "
                                      f"saved tick {expected['tick']} checksum {expected['checksum']}")

    def restart(self) -> None:
        self.obs = self._ask({"op": "step", "keys": ["R"]})

    def quit(self) -> None:
        self._ask({"op": "quit"})
        try:
            code = self.proc.wait(timeout=REPLY_SECONDS)
        except subprocess.TimeoutExpired:
            raise Fail("player_runs", "player kept running after quit") from None
        if code != 0:
            raise Fail("player_runs", f"player exited with {code} after quit")

    def close(self) -> None:
        try:
            os.killpg(self.proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        self.proc.wait()
        self._selector.close()
        for stream in (self.proc.stdin, self.proc.stdout, self._stderr):
            try:
                stream.close()
            except OSError:
                pass


def distance(a: Any, b: Any) -> int:
    return max(abs(a[0] - b[0]), abs(a[1] - b[1]))


class Oracle:
    def __init__(self, argv: list[str], seed: int, seeds: list[int], scratch: Path, seconds: float,
                 env: dict[str, str] | None = None):
        self.argv, self.seed, self.seeds, self.scratch, self.env = argv, seed, seeds, scratch, env
        self.deadline = time.monotonic() + seconds
        self.players: list[Player] = []
        self.seen: dict[tuple[int, str], Any] = {}
        self.saves = 0
        self.speed = 0  # largest one-tick displacement seen in any process (known after check_move)
        self.plan: list[tuple[str, ...]] = []

    def check_time(self) -> None:
        if time.monotonic() >= self.deadline:
            raise Stuck("oracle time limit reached")

    def launch(self, seed: int | None = None) -> Player:
        return Player(self, self.seed if seed is None else seed)

    def save_path(self) -> Path:
        self.saves += 1
        return self.scratch / f"probe-{self.saves}.save"

    # --- driving -----------------------------------------------------------------
    def _steer(self, p: Player, target: Any, done: Callable[[], bool], abort: Callable[[], bool],
               first: int) -> bool:
        """Hold one axis at a time toward `target`; True when done, False when blocked or aborted."""
        idle_turns = 0
        for turn in range(8):
            axis = (first + turn) % 2
            start, p.still = p.pos, 0
            side = target[axis] - start[axis]
            key = next(k for k, (a, s) in DIRS.items() if a == axis and s * side >= 0)
            while p.still < BLOCKED_TICKS:
                left = target[axis] - p.pos[axis]
                if left * side <= 0 or abs(left) * 2 <= p.speed:
                    break
                p.step(key)
                if done():
                    return True
                if abort():
                    return False
            idle_turns = idle_turns + 1 if p.pos == start else 0
            if idle_turns == 2:
                break
        return done()

    def goto(self, p: Player, target: Any, done: Callable[[], bool], abort: Callable[[], bool], what: str) -> None:
        """Reach `done` near `target`: straight lines first, then a best-first search over save/load."""
        if done():
            return
        root = (self.save_path(), p.obs, len(p.keys))

        def back(node: tuple[Path, dict[str, Any], int]) -> None:
            p.load(node[0], node[1])

        budget = SEARCH_STEPS
        origin, keys0, sums0 = p.pos, list(p.keys), list(p.checksums)
        p.save(root[0])
        # stride: about 1/24 of the way, in ticks of the fastest movement seen so far
        ticks = max(1, distance(origin, target) // (24 * max(1, p.speed)))
        while True:
            cell = max(1, ticks * max(1, p.speed) // 2)
            queue: list[Any] = [(distance(origin, target), 0, root, keys0, sums0)]
            seen = {(origin[0] // cell, origin[1] // cell)}
            count, closest = 0, None
            while queue and budget > 0:
                away, _, node, keys, sums = heapq.heappop(queue)
                # Straight lines cost hundreds of ticks: retry them only from a new closest
                # point or right next to the target, not from every searched cell.
                straight = closest is None or away < closest or away <= 4 * cell
                closest = away if closest is None else min(closest, away)
                for first in (0, 1) if straight else ():
                    back(node)
                    p.keys, p.checksums = list(keys), list(sums)
                    if self._steer(p, target, done, abort, first):
                        return
                    budget -= len(p.keys) - len(keys)
                for key in DIRS:
                    back(node)
                    p.keys, p.checksums = list(keys), list(sums)
                    ok = True
                    for _ in range(ticks):
                        p.step(key)
                        budget -= 1
                        if done():
                            return
                        if abort():
                            ok = False
                            break
                    spot = (p.pos[0] // cell, p.pos[1] // cell)
                    if ok and spot not in seen:
                        seen.add(spot)
                        count += 1
                        path = self.save_path()
                        p.save(path)
                        heapq.heappush(queue, (distance(p.pos, target), count, (path, p.obs, len(p.keys)),
                                               list(p.keys), list(p.checksums)))
            if ticks == 1 or budget <= 0:
                raise Stuck(f"could not reach {what} (searched {SEARCH_STEPS - max(0, budget)} ticks)")
            ticks = max(1, ticks // 3)

    # --- checks ------------------------------------------------------------------
    def check_seeded_layout(self) -> str:
        first, again = self.launch(), self.launch()
        if first.obs != again.obs:
            raise Fail("seeded_layout", "two launches with the same seed start differently")
        layout = [c["pos"] for c in first.cargo]
        others = [s for s in self.seeds if s != self.seed]
        if all([c["pos"] for c in self.launch(s).cargo] == layout for s in others):
            raise Fail("seeded_layout", f"seeds {others} give the same cargo positions as {self.seed}")
        return f"same start twice; differs from at least one of {others}"

    def _moving(self, key: str) -> Player:
        """A fresh game in which holding `key` moves the player (backs off a wall first)."""
        axis, sign = DIRS[key]
        others = [k for k in DIRS if DIRS[k][0] != axis]
        for prefix in ((), *((k,) * n for n in (20, 60) for k in (OPPOSITE[key], *others))):
            p = self.launch()
            for retreat in prefix:
                p.step(retreat)
            before = p.pos
            for _ in range(BLOCKED_TICKS):
                p.step(key)
                if p.pos != before:
                    delta = [b - a for a, b in zip(before, p.pos)]
                    if delta[axis] * sign <= 0 or delta[1 - axis] != 0:
                        raise Fail("move", f"{key} moved the player by {delta}")
                    return p
            p.close()
        raise Fail("move", f"holding {key} never moves the player")

    def check_move(self) -> str:
        for key in DIRS:
            p, still = self._moving(key), 0
            for _ in range(AXIS_TICKS):
                before = p.pos
                p.step(key)
                still = still + 1 if p.pos == before else 0
                if still >= BLOCKED_TICKS or p.screen == "won":
                    break
            else:
                raise Fail("move", f"nothing stops the player after {AXIS_TICKS} ticks of {key}")
            p.close()
        return "4 directions move and are stopped by a wall or the map bounds"

    def check_input_release(self) -> str:
        for key in DIRS:
            p = self._moving(key)
            for _ in range(5):
                p.step(key)
            p.step(*IDLE)
            stopped = p.pos
            for _ in range(30):
                p.step(*IDLE)
                if p.pos != stopped:
                    raise Fail("input_release", f"the player still moves after {key} was released")
            p.close()
        return "stopped within 1 tick after releasing each direction"

    def _reload(self, p: Player, then: list[tuple[str, ...]]) -> None:
        """Save `p`, load it in a new process and compare the same future."""
        path, saved = self.save_path(), p.obs
        p.save(path)
        fresh = self.launch()
        fresh.load(path, saved)
        for i, keys in enumerate(then):
            p.step(*keys)
            fresh.step(*keys)
            if fresh.obs != p.obs:
                raise Fail("save_reload", f"the loaded game diverges {i + 1} ticks after the load")
        fresh.close()

    def check_first_reload(self) -> None:
        p = self._moving("Right")
        self._reload(p, [("Right",)] * 5 + [("Up",)] * 5 + [IDLE] * 5)
        p.close()

    def check_pickup_single(self) -> str:
        reason = "no cargo pair could be reached"
        for a in range(3):
            for b in range(3):
                if a == b:
                    continue
                p = self.launch()
                spot = p.cargo[a]["pos"]
                try:
                    self._collect(p, a)
                    target = p.cargo[b]["pos"]

                    def touching() -> bool:
                        near = distance(p.pos, target)
                        return near * 2 <= p.speed or (near <= p.contact + p.speed and p.still >= BLOCKED_TICKS)

                    self.goto(p, target, touching, lambda: p.held() != [a], f"cargo {b} while carrying {a}")
                except Stuck as stuck:
                    reason = str(stuck)
                    self.check_time()
                    continue
                for _ in range(10):
                    p.step(*IDLE)
                if p.held() != [a] or p.cargo[b]["state"] != "ground":
                    raise Fail("pickup_single", f"touching cargo {b} while carrying {a} changed the carry")
                p.close()
                return f"cargo {a} at {spot} picked up; touching cargo {b} left it on the ground"
        raise Stuck(reason)

    def _collect(self, p: Player, want: int) -> None:
        target = p.cargo[want]["pos"]

        def centred() -> bool:
            return distance(p.pos, target) * 2 <= p.speed

        self.goto(p, target, lambda: p.held() == [want] or (centred() and not p.held()),
                  lambda: bool(p.held()) and p.held() != [want], f"cargo {want}")
        for _ in range(2):
            if not p.held():
                p.step(*IDLE)
        if p.held() != [want]:
            raise Fail("pickup_single", f"standing on cargo {want} does not pick it up")

    def make_plan(self) -> None:
        """Find a winning input script; leaves it in self.plan."""
        p = self.launch()
        while p.delivered < 3:
            count = p.delivered
            loose = [i for i, c in enumerate(p.cargo) if c["state"] == "ground"]
            if not p.held():
                loose.sort(key=lambda i: distance(p.pos, p.cargo[i]["pos"]))
                target = p.cargo[loose[0]]["pos"]
                self.goto(p, target, lambda: bool(p.held()) or distance(p.pos, target) * 2 <= p.speed,
                          lambda: False, f"cargo {loose[0]}")
                for _ in range(2):
                    if not p.held():
                        p.step(*IDLE)
                if not p.held():
                    raise Fail("pickup_single", f"standing on cargo {loose[0]} does not pick it up")
            goal = p.state["dropoff"]
            self.goto(p, goal, lambda: p.delivered > count or distance(p.pos, goal) * 2 <= p.speed,
                      lambda: False, "the drop-off")
            for _ in range(2):
                if p.delivered == count:
                    p.step(*IDLE)
            if p.delivered == count:
                raise Fail("deliver_counts", "standing on the drop-off with a cargo does not deliver it")
            if p.delivered < 3:  # staying there must not count again
                for _ in range(20):
                    p.step(*IDLE)
                if p.delivered != count + 1:
                    raise Fail("deliver_counts", "waiting at the drop-off changed the delivered count")
        self.plan = list(p.keys)
        p.close()

    def check_win(self) -> tuple[Player, str]:
        """Play the plan from tick 0 without any load, saving halfway on the way."""
        p = self.launch()
        half = len(self.plan) // 2
        for i, keys in enumerate(self.plan):
            if i == half:
                self._reload(p, [])
            p.step(*keys)
        if p.delivered != 3:
            raise Fail("replay_recheck", f"the winning script delivers {p.delivered} when replayed from tick 0")
        if p.screen != "won":
            p.step(*IDLE)
        if p.screen != "won":
            raise Fail("win_state", "three deliveries do not enter the win state")
        for key in DIRS:
            for _ in range(20):
                p.step(key)
        if p.delivered != 3:
            raise Fail("win_state", "the count changed after the win")
        return p, f"won at tick {len(self.plan)}; still 3 delivered 80 ticks later"

    def check_replay(self, original: Player) -> str:
        p = self.launch()
        for i, keys in enumerate(original.keys):
            p.step(*keys)
            if p.checksums[i] != original.checksums[i]:
                raise Fail("replay_recheck", f"replay diverges at tick {i + 1}")
        p.close()
        return f"{len(original.keys)} per-tick checksums match in a new process"

    def check_restart(self, p: Player) -> str:
        p.restart()
        if p.obs != p.initial:
            raise Fail("restart", f"after R: tick {p.obs['tick']} checksum {p.obs['checksum']}, "
                                  f"initial tick 0 checksum {p.initial['checksum']}")
        for keys in self.plan[:60]:
            p.step(*keys)
        return f"R after the win returns to checksum {p.initial['checksum']}"


def run(task: str, argv: list[str], seed: int, *, suite: dict[str, Any] | None = None, seconds: float = 600.0,
        scratch: Path | None = None, env: dict[str, str] | None = None) -> dict[str, Any]:
    load_contract(task)
    suite = suite or gsm.validate(gsm.load(gsm.DEFAULT))
    if seed not in suite["seeds"]:
        raise ValueError(f"seed {seed} is not in the suite")
    spec = next(t for t in suite["tasks"] if t["id"] == task)
    ids = [a["id"] for a in suite["common_acceptance"] + spec["acceptance"] if a["id"] not in RUNNER_IDS]
    checks: dict[str, dict[str, str]] = {i: {"result": "not_judged", "detail": ""} for i in ids}
    started = time.monotonic()
    with tempfile.TemporaryDirectory(dir=scratch) as tmp:
        oracle = Oracle(argv, seed, suite["seeds"], Path(tmp).resolve(), seconds, env)

        def ok(check: str, detail: str) -> None:
            checks[check] = {"result": "pass", "detail": detail}

        stuck: list[str] = []
        try:
            ok("seeded_layout", oracle.check_seeded_layout())
            ok("move", oracle.check_move())
            ok("input_release", oracle.check_input_release())
            oracle.check_first_reload()  # the map search below relies on save/load
            try:
                ok("pickup_single", oracle.check_pickup_single())
            except Stuck as reason:
                stuck.append(str(reason))
                checks["pickup_single"]["detail"] = str(reason)
            oracle.make_plan()
            ok("deliver_counts", "3 deliveries, +1 each, carry cleared, waiting there adds nothing")
            winner, detail = oracle.check_win()
            ok("win_state", detail)
            ok("save_reload", "a new process restored the checksum early and halfway through the winning script")
            ok("replay_recheck", oracle.check_replay(winner))
            ok("restart", oracle.check_restart(winner))
            winner.quit()
            ok("player_runs", "started playing and exited 0 on quit (headless)")
        except Fail as fail:
            checks[fail.check] = {"result": "fail", "detail": str(fail)}
        except Stuck as reason:
            stuck.append(str(reason))
        finally:
            for player in oracle.players:
                player.close()
        ticks, saves = len(oracle.plan), oracle.saves
    failed = [i for i, c in checks.items() if c["result"] == "fail"]
    verdict = "fail" if failed else "pass" if all(c["result"] == "pass" for c in checks.values()) else "inconclusive"
    return {
        "format": FORMAT, "task": task, "seed": seed, "verdict": verdict,
        "failure_class": CLASS_OF.get(failed[0], "requirement_or_game_logic") if failed else None,
        "checks": checks, "stuck": stuck, "winning_script_ticks": ticks, "saves": saves,
        "contract_sha256": CONTRACTS[task], "seconds": round(time.monotonic() - started, 3),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--task", required=True, choices=sorted(CONTRACTS))
    parser.add_argument("--seed", type=int, required=True)
    parser.add_argument("--seconds", type=float, default=600.0)
    parser.add_argument("player", nargs="+", help="player command, after --")
    args = parser.parse_args(argv)
    command = list(args.player)
    if os.sep in command[0]:
        command[0] = str(Path(command[0]).resolve())
    try:
        report = run(args.task, command, args.seed, seconds=args.seconds)
    except (ValueError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return {"pass": 0, "fail": 1, "inconclusive": 3}[report["verdict"]]


if __name__ == "__main__":
    sys.exit(main())
