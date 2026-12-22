#!/usr/bin/env python3
"""Behaviour oracle for the frozen design-v2 game suite (delivery, switch puzzle, action).

Drives the finished player through the observation contract in
tools/game_suite/probe-contract-<task>-v1.txt (one JSON request per line, one
observation per line) and judges the suite manifest's acceptance ids. The oracle
knows nothing about the map: it steers by observed positions, and when a wall is
in the way it searches with the game's own save/load. It fights the action game's enemies
by the same kind of search.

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
CONTRACTS = {
    "action": "2293471a2e163abba2c2bed193ad0c9496d10556980e45eabb688b38bad4d4d1",
    "delivery": "99e538c429e9b0fddc9b20bf4e02765e2222dbd11fca66f220a6396edf7d9797",
    "switch_puzzle": "25079d27617da578b96983daac70ca44aa6bb53ff7e454b34b37e0d61f6e4932",
}
RUNNER_IDS = ("builds",)  # judged by the runner, not here
LINE_LIMIT = 65536
REPLY_SECONDS = 10.0
BLOCKED_TICKS = 30   # a held direction with no movement for this long is blocked
AXIS_TICKS = 20000   # a single held direction must end within this many ticks
CONTACT_TICKS = 10   # health lost twice within this long to an enemy that stayed is one contact counted twice
WAIT_TICKS = 3600    # one minute: enemies must arrive, and cooldowns end, within this long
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


def check_observation(value: Any, check_state: Callable[[dict[str, Any]], str | None]) -> str | None:
    """Return why `value` is not an observation of the task, or None."""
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
    return check_state(state)


def delivery_state(state: dict[str, Any]) -> str | None:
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


def switch_state(state: dict[str, Any]) -> str | None:
    if state.get("screen") not in ("playing", "cleared", "failed"):
        return "state.screen must be playing, cleared or failed"
    if not _int(state.get("cell")) or state["cell"] <= 0:
        return "state.cell must be a positive integer"
    if not _vec(state.get("player")):
        return "state.player must be [int, int]"
    switches, door, traps = state.get("switches"), state.get("door"), state.get("traps")
    if not isinstance(switches, list) or len(switches) != 3:
        return "state.switches must have 3 entries"
    if any(not isinstance(s, dict) or not _vec(s.get("pos")) or not isinstance(s.get("on"), bool) for s in switches):
        return "each switch needs pos [int, int] and on true|false"
    if not isinstance(door, dict) or not _vec(door.get("pos")) or not isinstance(door.get("open"), bool):
        return "state.door needs pos [int, int] and open true|false"
    if not isinstance(traps, list) or not traps or not all(map(_vec, traps)):
        return "state.traps must be a non-empty list of [int, int]"
    return None


def action_state(state: dict[str, Any]) -> str | None:
    if state.get("screen") not in ("playing", "won", "lost"):
        return "state.screen must be playing, won or lost"
    if not _int(state.get("touch")) or state["touch"] <= 0:
        return "state.touch must be a positive integer"
    if not _vec(state.get("player")) or not _int(state.get("health")):
        return "state.player must be [int, int] and state.health an integer"
    enemies = state.get("enemies")
    if not isinstance(enemies, list) or len(enemies) != 4:
        return "state.enemies must have 4 entries"
    if any(not isinstance(e, dict) or not _vec(e.get("pos")) or not _int(e.get("hp")) for e in enemies):
        return "each enemy needs pos [int, int] and an integer hp"
    for name in ("attack", "dash"):
        skill = state.get(name)
        if not isinstance(skill, dict) or not isinstance(skill.get("active"), bool) \
                or not _int(skill.get("cooldown")) or skill["cooldown"] < 0:
            return f"state.{name} needs active true|false and a non-negative integer cooldown"
    return None


class Player:
    """One player process plus the invariants that every observation must keep."""

    check_state: Callable[[dict[str, Any]], str | None]

    def __init__(self, oracle: "Oracle", seed: int):
        self.oracle, self.seed = oracle, seed
        self.keys: list[tuple[str, ...]] = []
        self.checksums: list[str] = []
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
        self._check_start()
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
    def screen(self) -> str:
        return self.state["screen"]

    # --- task rules
    def _check_start(self) -> None:
        """Rules for the first observation of a process."""

    def _check_task(self, old: dict[str, Any], new: dict[str, Any]) -> None:
        """Rules between the states before and after one step."""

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
        problem = check_observation(value, type(self).check_state)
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
        held = len(self.keys) > 1 and self.keys[-2] == keys
        if moved and held:
            self.oracle.gap = max(self.oracle.gap, min(self.still, BLOCKED_TICKS - 1))
        self.still = 0 if moved or not keys else self.still + 1 if held else 1
        self._remember(now)
        self._check_step(before, now)
        return now

    def _check_step(self, before: dict[str, Any], now: dict[str, Any]) -> None:
        if now["tick"] != before["tick"] + 1:
            raise Fail("player_runs", f"step moved tick {before['tick']} to {now['tick']}, expected +1")
        old, new = before["state"], now["state"]
        self.oracle.speed = max(self.speed, *(abs(a - b) for a, b in zip(old["player"], new["player"])))
        self._check_task(old, new)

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


class DeliveryPlayer(Player):
    check_state = staticmethod(delivery_state)
    contact = 0  # distance to a cargo when it was picked up

    @property
    def cargo(self) -> list[dict[str, Any]]:
        return self.state["cargo"]

    @property
    def delivered(self) -> int:
        return self.state["delivered"]

    def held(self) -> list[int]:
        return [i for i, c in enumerate(self.cargo) if c["state"] == "held"]

    def _check_start(self) -> None:
        if self.delivered != 0 or any(c["state"] != "ground" for c in self.cargo):
            raise Fail("deliver_counts", "a new game must start with 0 delivered and 3 cargo on the ground")

    def _check_task(self, old: dict[str, Any], new: dict[str, Any]) -> None:
        if len(self.held()) > 1:
            raise Fail("pickup_single", f"{len(self.held())} cargo held at tick {self.obs['tick']}")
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


class SwitchPlayer(Player):
    check_state = staticmethod(switch_state)
    flips = 0  # switch changes seen in this process

    @property
    def cell(self) -> int:
        return self.state["cell"]

    def on(self) -> tuple[bool, ...]:
        return tuple(s["on"] for s in self.state["switches"])

    def in_front(self, target: Any) -> bool:
        """The last direction key points at `target`, which is the next cell (or closer)."""
        key = next((k for keys in reversed(self.keys) for k in keys if k in DIRS), None)
        if key is None:
            return False
        axis, sign = DIRS[key]
        ahead = (target[axis] - self.pos[axis]) * sign
        return 0 < ahead * 4 <= self.cell * 5 and abs(target[1 - axis] - self.pos[1 - axis]) * 4 <= self.cell

    def _check_task(self, old: dict[str, Any], new: dict[str, Any]) -> None:
        tick = self.obs["tick"]
        for name in ("cell", "traps"):
            if old[name] != new[name]:
                raise Fail("player_runs", f"{name} changed at tick {tick}")
        if [s["pos"] for s in old["switches"]] != [s["pos"] for s in new["switches"]]:
            raise Fail("player_runs", f"a switch moved at tick {tick}")
        changed = [i for i, (a, b) in enumerate(zip(old["switches"], new["switches"])) if a["on"] != b["on"]]
        self.flips += len(changed)
        if len(changed) > 1:
            raise Fail("toggle", f"switches {changed} changed together at tick {tick}")
        if changed:
            if not any("Space" in keys for keys in self.keys[-2:]):
                raise Fail("toggle", f"switch {changed[0]} changed at tick {tick} without Space")
            if distance(old["player"], new["switches"][changed[0]]["pos"]) >= 2 * new["cell"]:
                raise Fail("toggle", f"Space changed switch {changed[0]} from 2 or more cells away at tick {tick}")
        elif old["screen"] == new["screen"] == "playing":  # one tick after a change the door must have followed
            is_open = new["door"]["open"]
            if self.oracle.rules.setdefault((self.seed, self.on()), is_open) != is_open:
                raise Fail("door_rule", f"the door is {'open' if is_open else 'closed'} at tick {tick}, "
                                        f"but it was not with the same switches {self.on()} before")
        shut = not old["door"]["open"] and not new["door"]["open"]
        if old["screen"] == "playing" and shut:
            door = new["door"]["pos"]
            if new["screen"] == "cleared":
                raise Fail("exit_clear", f"cleared at tick {tick} with the door closed")
            if distance(new["player"], door) * 4 < new["cell"] <= distance(old["player"], door) * 4:
                raise Fail("exit_clear", f"the player walked into the closed door at tick {tick}")
        if old["screen"] != "playing" and new["screen"] != old["screen"]:
            raise Fail("exit_clear" if old["screen"] == "cleared" else "trap_fail",
                       f"the {old['screen']} state ended without a restart")


class ActionPlayer(Player):
    check_state = staticmethod(action_state)
    alone = False  # exactly one enemy was left at some point

    def __init__(self, oracle: "Oracle", seed: int):
        # (tick, health lost, enemies close enough as (index, last tick it was seen apart))
        self.hurts: list[tuple[int, int, frozenset[tuple[int, int]]]] = []
        self.apart = [0] * 4
        super().__init__(oracle, seed)

    @property
    def health(self) -> int:
        return self.state["health"]

    def hp(self) -> list[int]:
        return [e["hp"] for e in self.state["enemies"]]

    def cooldown(self, skill: str) -> int:
        return self.state[skill]["cooldown"]

    def active(self, skill: str) -> bool:
        return self.state[skill]["active"]

    def nearest(self) -> int:
        return min((distance(self.pos, e["pos"]) for e in self.state["enemies"] if e["hp"] > 0), default=0)

    def presses(self, key: str) -> int:
        return sum(key in now and key not in was for was, now in zip([IDLE, *self.keys], self.keys))

    def restart(self) -> None:
        super().restart()
        # the step rules count from tick 0
        self.keys, self.checksums, self.hurts, self.apart, self.alone = [], [], [], [0] * 4, False

    def _check_start(self) -> None:
        if self.health != 3:
            raise Fail("damage_and_lose", f"a new game starts with health {self.health}, expected 3")
        if self.hp() != [2] * 4:
            raise Fail("enemy_hp", f"a new game starts with enemy hp {self.hp()}, expected 2 each")

    def _check_task(self, old: dict[str, Any], new: dict[str, Any]) -> None:
        tick = self.obs["tick"]
        if old["touch"] != new["touch"]:
            raise Fail("player_runs", f"touch changed at tick {tick}")
        hp_was, hp_is = ([e["hp"] for e in s["enemies"]] for s in (old, new))
        if old["screen"] != "playing":
            check = "win_state" if old["screen"] == "won" else "damage_and_lose"
            if new["screen"] != old["screen"]:
                raise Fail(check, f"the {old['screen']} state ended without a restart")
            if new["health"] != old["health"] or hp_was != hp_is:
                raise Fail(check, f"health or enemies changed after the {old['screen']} state began")
            return
        self._check_skills(old, new, tick)
        self._check_hits(hp_was, hp_is, tick)
        self._check_damage(old, new, tick)
        self.alone = self.alone or sum(hp > 0 for hp in hp_is) == 1
        if new["screen"] == "won" and any(hp_is):
            raise Fail("win_state", f"won at tick {tick} with enemies left: hp {hp_is}")
        if new["screen"] == "lost" and new["health"] > 0:
            raise Fail("damage_and_lose", f"lost at tick {tick} with health {new['health']}")
        if new["screen"] == "playing":  # the end screen may follow one tick later
            if old["health"] <= 0:
                raise Fail("damage_and_lose", "health 0 does not enter the lose state")
            if not any(hp_was):
                raise Fail("win_state", "removing the last enemy does not enter the win state")

    def _check_skills(self, old: dict[str, Any], new: dict[str, Any], tick: int) -> None:
        for skill, key, other in (("attack", "J", "K"), ("dash", "K", "J")):
            was, is_ = old[skill], new[skill]
            if (is_["active"] and not was["active"] or is_["cooldown"] > was["cooldown"]) \
                    and not any(key in keys for keys in self.keys[-2:]):
                crossed = any(other in keys for keys in self.keys[-2:])
                raise Fail("two_actions" if crossed else "input_release",
                           f"{skill} started at tick {tick} without {key}" + f", on {other}" * crossed)

    def _check_hits(self, was: list[int], is_: list[int], tick: int) -> None:
        if was == is_:
            return
        presses = self.presses("J")
        for i, (a, b) in enumerate(zip(was, is_)):
            if b > a or b < 0:
                raise Fail("enemy_hp", f"enemy {i} went from hp {a} to {b} at tick {tick}")
            if a - b > 1:
                raise Fail("enemy_hp", f"enemy {i} lost {a - b} hp in one tick at tick {tick}")
            if a != b and not any("J" in keys for keys in self.keys[-60:]):
                raise Fail("enemy_hp", f"enemy {i} was hurt at tick {tick} without an attack")
            if 2 - b > presses:
                raise Fail("enemy_hp", f"enemy {i} lost {2 - b} hp to {presses} attack(s) by tick {tick}")

    def _check_damage(self, old: dict[str, Any], new: dict[str, Any], tick: int) -> None:
        lost = old["health"] - new["health"]
        if lost < 0 or new["health"] < 0:
            raise Fail("damage_and_lose", f"health went from {old['health']} to {new['health']} at tick {tick}")
        if not lost:
            for i, enemy in enumerate(new["enemies"]):
                if distance(new["player"], enemy["pos"]) > new["touch"]:
                    self.apart[i] = tick
            return
        moved, close = distance(old["player"], new["player"]), set()
        for i, (a, b) in enumerate(zip(old["enemies"], new["enemies"])):
            gap = min(distance(old["player"], a["pos"]), distance(new["player"], b["pos"]))
            # twice `touch` also covers round bodies; the rest is what both moved in this tick
            if a["hp"] > 0 and gap <= 2 * new["touch"] + moved + distance(a["pos"], b["pos"]):
                close.add((i, self.apart[i]))  # touching again after coming apart is a new contact
        if not close:
            raise Fail("damage_and_lose", f"health dropped at tick {tick} with no living enemy near")
        self.hurts.append((tick, lost, frozenset(close)))
        recent = [h for h in self.hurts if h[0] > tick - CONTACT_TICKS]
        total, contacts = sum(h[1] for h in recent), len(frozenset().union(*(h[2] for h in recent)))
        if total > contacts:
            raise Fail("damage_and_lose", f"{contacts} enemy contact(s) removed {total} health by tick {tick}")


def distance(a: Any, b: Any) -> int:
    return max(abs(a[0] - b[0]), abs(a[1] - b[1]))


class Oracle:
    """Launching, steering and the checks every task shares."""

    player_class: type[Player]

    def __init__(self, argv: list[str], seed: int, seeds: list[int], scratch: Path, seconds: float,
                 env: dict[str, str] | None = None):
        self.argv, self.seed, self.seeds, self.scratch, self.env = argv, seed, seeds, scratch, env
        self.deadline = time.monotonic() + seconds
        self.players: list[Player] = []
        self.seen: dict[tuple[int, str], Any] = {}
        self.saves = 0
        self.speed = 0  # largest one-tick displacement seen in any process (known after check_move)
        self.gap = 0  # longest pause between moves under one held key (cell-by-cell games)
        self.plan: list[tuple[str, ...]] = []

    def check_time(self) -> None:
        if time.monotonic() >= self.deadline:
            raise Stuck("oracle time limit reached")

    def launch(self, seed: int | None = None) -> Player:
        return self.player_class(self, self.seed if seed is None else seed)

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

    def goto(self, p: Player, target: Any, done: Callable[[], bool], abort: Callable[[], bool], what: str,
             stride: int = 0) -> None:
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
        ticks = stride or max(1, distance(origin, target) // (24 * max(1, p.speed)))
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
                    ok, p.still, reach = True, 0, ticks * max(1, p.speed)
                    while p.still <= self.gap and distance(p.pos, node[1]["state"]["player"]) < reach:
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

    # --- shared checks -----------------------------------------------------------
    @staticmethod
    def _check_way(p: Player, key: str, before: tuple[int, int]) -> None:
        axis, sign = DIRS[key]
        if (p.pos[axis] - before[axis]) * sign <= 0 or p.pos[1 - axis] != before[1 - axis]:
            raise Fail("player_runs", f"{key} moved the player from {before} to {p.pos}")

    def _reload(self, p: Player, then: list[tuple[str, ...]]) -> None:
        """Save `p`, load it in a new process and compare the same future."""
        path, saved = self.save_path(), p.obs
        p.save(path)
        fresh = self.launch()
        fresh.load(path, saved)
        fresh.keys, fresh.checksums = list(p.keys), list(p.checksums)
        for i, keys in enumerate(then):
            p.step(*keys)
            fresh.step(*keys)
            if fresh.obs != p.obs:
                raise Fail("save_reload", f"the loaded game diverges {i + 1} ticks after the load")
        fresh.close()

    def _after(self, ticks: int) -> Any:
        """A new process that has played the first `ticks` of the plan."""
        p = self.launch()
        for keys in self.plan[:ticks]:
            p.step(*keys)
        return p

    def check_replay(self, original: Player) -> str:
        p = self.launch()
        for i, keys in enumerate(original.keys):
            p.step(*keys)
            if p.checksums[i] != original.checksums[i]:
                raise Fail("replay_recheck", f"replay diverges at tick {i + 1}")
        p.close()
        return f"{len(original.keys)} per-tick checksums match in a new process"

    def check_restart(self, p: Player) -> str:
        ended = p.screen
        p.restart()
        if p.obs != p.initial:
            raise Fail("restart", f"after R: tick {p.obs['tick']} checksum {p.obs['checksum']}, "
                                  f"initial tick 0 checksum {p.initial['checksum']}")
        for keys in self.plan[:60]:
            p.step(*keys)
        return f"R after the {ended} state returns to checksum {p.initial['checksum']}"


class DeliveryOracle(Oracle):
    player_class = DeliveryPlayer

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

    def judge(self, ok: Callable[[str, str], None], attempt: Callable[..., Any]) -> None:
        ok("seeded_layout", self.check_seeded_layout())
        ok("move", self.check_move())
        ok("input_release", self.check_input_release())
        self.check_first_reload()  # the map search below relies on save/load
        attempt("pickup_single", self.check_pickup_single)
        self.make_plan()
        ok("deliver_counts", "3 deliveries, +1 each, carry cleared, waiting there adds nothing")
        winner, detail = self.check_win()
        ok("win_state", detail)
        ok("save_reload", "a new process restored the checksum early and halfway through the winning script")
        ok("replay_recheck", self.check_replay(winner))
        ok("restart", self.check_restart(winner))
        winner.quit()
        ok("player_runs", "started playing and exited 0 on quit (headless)")


class SwitchOracle(Oracle):
    """Finds the opening combination by trying all 8, so the game never has to report it."""

    player_class = SwitchPlayer

    def __init__(self, *args: Any):
        super().__init__(*args)
        self.rules: dict[tuple[int, tuple[bool, ...]], bool] = {}  # (seed, switches) -> door open
        self.solution: dict[int, tuple[bool, ...]] = {}

    def _walk(self, p: SwitchPlayer, target: Any, done: Callable[[], bool], what: str) -> None:
        # Whole-cell strides keep a player that is one cell wide lined up with one-cell corridors.
        self.goto(p, target, done, lambda: p.screen != "playing", what, max(1, p.cell // max(1, p.speed)))

    def _try_space(self, p: SwitchPlayer, want: int) -> bool:
        """Press and release Space; keep it only if switch `want` changed, otherwise rewind."""
        path, obs, before, still, n = self.save_path(), p.obs, p.on(), p.still, len(p.keys)
        p.save(path)
        p.step("Space")
        p.step(*IDLE)
        if p.on()[want] != before[want]:
            p.still = 0
            return True
        p.load(path, obs)
        del p.keys[n:], p.checksums[n:]
        p.still = still
        return False

    def toggle(self, p: SwitchPlayer, want: int) -> None:
        """Walk to switch `want` and change it once."""
        target = p.state["switches"][want]["pos"]
        tried: set[Any] = set()
        refused = False

        def pressed() -> bool:
            nonlocal refused
            if p.screen != "playing" or distance(p.pos, target) * 2 > p.cell * 3:
                return False
            spot = (p.pos, p.keys[-1] if p.keys else IDLE)
            if spot in tried:
                return False
            tried.add(spot)
            if self._try_space(p, want):
                return True
            refused = refused or p.in_front(target)
            return False

        try:
            self._walk(p, target, pressed, f"switch {want}")
        except Stuck:
            self.check_time()
            if refused:
                raise Fail("toggle", f"Space right in front of switch {want} does not change it") from None
            raise

    # --- checks ------------------------------------------------------------------
    def check_start(self) -> None:
        first, again = self.launch(), self.launch()
        if first.obs != again.obs:
            raise Fail("replay_recheck", "two launches with the same seed start differently")
        # The map search relies on save/load; this also learns the walking speed.
        self._reload(first, [(key,) for key in DIRS for _ in range(BLOCKED_TICKS)])
        for key, back in OPPOSITE.items():  # a key that moves the player must be undone by its opposite
            p = self.launch()
            start = p.pos
            for _ in range(BLOCKED_TICKS):
                p.step(key)
                if p.pos != start:
                    break
            else:
                p.close()
                continue
            self._check_way(p, key, start)
            before = p.pos
            for _ in range(BLOCKED_TICKS):
                p.step(back)
                if p.pos != before or p.screen != "playing":
                    break
            if p.screen == "playing":
                self._check_way(p, back, before)
            p.close()
        if not self.speed:
            raise Fail("player_runs", "no direction key moves the player from the start")
        first.close()
        again.close()

    def check_combinations(self, seed: int) -> None:
        """Visit all 8 switch combinations and come back; exactly one may open the door."""
        p = self.launch(seed)
        p.step(*IDLE)
        for n, want in enumerate((0, 1, 0, 2, 0, 1, 0, 2)):
            self.toggle(p, want)
            p.step(*IDLE)
            if n == 0:  # holding Space is one press
                path, obs, flips, keys = self.save_path(), p.obs, p.flips, len(p.keys)
                p.save(path)
                for held in [("Space",)] * 10 + [IDLE] * 10:
                    p.step(*held)
                if p.flips != flips + 1:
                    raise Fail("toggle", f"holding Space for 10 ticks changed a switch {p.flips - flips} times")
                p.load(path, obs)
                del p.keys[keys:], p.checksums[keys:]
        p.close()
        opening = [combo for (s, combo), is_open in self.rules.items() if s == seed and is_open]
        if len(opening) != 1:
            raise Fail("door_rule", f"{len(opening)} of the 8 switch combinations open the door for seed {seed}")
        self.solution[seed] = opening[0]
        if len(set(opening[0])) == 1:
            raise Fail("not_all_on", f"seed {seed} opens with all switches {'on' if opening[0][0] else 'off'}")

    def check_other_seeds(self) -> str:
        for seed in self.seeds:
            if seed not in self.solution:
                self.check_combinations(seed)
        return "opening combinations: " + ", ".join(
            f"{s}={''.join('1' if on else '0' for on in self.solution[s])}" for s in self.seeds)

    def make_plan(self) -> str:
        """Solve and leave through the door; then the same walk with the door closed must not clear."""
        p = self.launch()
        solution = self.solution[self.seed]
        todo = [i for i in range(3) if p.on()[i] != solution[i]] or [0, 0]
        todo.sort(key=lambda i: distance(p.pos, p.state["switches"][i]["pos"]))
        for want in todo:
            self.toggle(p, want)
        solved, obs, start = self.save_path(), p.obs, len(p.keys)
        p.save(solved)
        door, blocked = obs["state"]["door"]["pos"], False

        def through() -> bool:
            nonlocal blocked
            blocked = blocked or (p.still >= BLOCKED_TICKS and p.in_front(door))
            return p.screen == "cleared" or distance(p.pos, door) * 2 <= p.speed

        try:
            self._walk(p, door, through, "the open door")
        except Stuck:
            self.check_time()
            if blocked:
                raise Fail("exit_clear", "the open door blocks the player") from None
            raise
        if p.screen != "cleared":
            self._walk_out(p)
        self.plan = list(p.keys)
        walk = self.plan[start:]
        p.load(solved, obs)
        del p.keys[start:], p.checksums[start:]
        if not self._try_space(p, todo[-1]):
            raise Fail("toggle", f"a second Space at switch {todo[-1]} does not change it back")
        for keys in walk + [walk[-1]] * BLOCKED_TICKS:
            p.step(*keys)  # the step rules reject entering or clearing through the closed door
        p.close()
        return "the open door clears; the same walk with the door closed does not"

    def _walk_out(self, p: SwitchPlayer) -> None:
        """From the middle of the door cell, one straight direction must lead out."""
        path, obs, n = self.save_path(), p.obs, len(p.keys)
        p.save(path)
        for key in DIRS:
            p.still = 0
            while p.still < BLOCKED_TICKS and p.screen == "playing" \
                    and distance(p.pos, obs["state"]["player"]) <= 3 * p.cell:
                p.step(key)
            if p.screen == "cleared":
                return
            p.load(path, obs)
            del p.keys[n:], p.checksums[n:]
        raise Fail("exit_clear", "walking through the open door does not clear")

    def check_win(self) -> tuple[SwitchPlayer, list[tuple[int, int]]]:
        """Play the plan from tick 0 without any load, saving halfway on the way."""
        p, trace = self.launch(), []
        for i, keys in enumerate(self.plan):
            if i == len(self.plan) // 2:
                self._reload(p, [])
            trace.append(p.pos)
            p.step(*keys)
        if p.screen != "cleared":
            raise Fail("replay_recheck", "the winning script does not clear when replayed from tick 0")
        return p, trace

    def check_input_release(self, trace: list[tuple[int, int]]) -> str:
        for key, (axis, sign) in DIRS.items():
            # A place on the winning walk where `key` moved the player, or its opposite just did.
            for i in range(len(trace) - 1):
                delta = (trace[i + 1][axis] - trace[i][axis]) * sign
                if delta and self.plan[i] == ((key,) if delta > 0 else (OPPOSITE[key],)):
                    p = self._after(i if delta > 0 else i + 1)
                    break
            else:
                raise Stuck(f"the winning walk has no place to try {key}")
            before = p.pos
            for _ in range(BLOCKED_TICKS):
                p.step(key)
                if p.pos != before:
                    break
            self._check_way(p, key, before)
            p.step(*IDLE)
            stopped = p.pos
            for _ in range(30):
                p.step(*IDLE)
                if p.pos != stopped:
                    raise Fail("input_release", f"the player still moves after {key} was released")
            p.close()
        return "stopped within 1 tick after releasing each direction"

    def check_space_elsewhere(self, trace: list[tuple[int, int]]) -> str:
        switches = [s["pos"] for s in self.players[0].initial["state"]["switches"]]
        cell = self.players[0].initial["state"]["cell"]
        away, at = max((min(distance(pos, s) for s in switches), -i) for i, pos in enumerate(trace))
        if away < 2 * cell:
            raise Stuck("the winning walk never gets 2 cells away from every switch")
        p = self._after(-at)
        before = p.state
        for keys in (("Space",), IDLE, IDLE):
            p.step(*keys)
        if p.state["switches"] != before["switches"] or p.state["door"] != before["door"]:
            raise Fail("toggle", "Space away from every switch changed something")
        p.close()
        return "each switch changes alone, once per press; Space away from them changes nothing"

    def check_trap(self) -> str:
        reason = "no trap could be reached"
        first = self.launch()
        traps = sorted(first.state["traps"], key=lambda t: distance(first.pos, t))
        first.close()
        for trap in traps:
            p = self.launch()
            try:
                self.goto(p, trap, lambda: p.screen == "failed" or distance(p.pos, trap) * 2 <= p.speed,
                          lambda: p.screen != "playing", f"the trap at {trap}", max(1, p.cell // max(1, p.speed)))
            except Stuck as stuck:
                reason = str(stuck)
                self.check_time()
                continue
            for _ in range(2):
                if p.screen == "playing":
                    p.step(*IDLE)
            if p.screen != "failed":
                raise Fail("trap_fail", f"standing on the trap at {trap} does not fail")
            if min(distance(p.pos, t) for t in traps) > 2 * p.cell:
                raise Fail("trap_fail", "failed 2 cells away from every trap")
            frozen = p.state
            for key in (*DIRS, "Space"):
                for keys in [(key,)] * 10 + [IDLE]:
                    p.step(*keys)
                    if p.state != frozen:
                        raise Fail("trap_fail", f"{key} still changes the game in the failure state")
            self.check_restart(p)
            p.close()
            return "a trap enters the failure state, which ignores movement and Space until R"
        raise Stuck(reason)

    def judge(self, ok: Callable[[str, str], None], attempt: Callable[..., Any]) -> None:
        self.check_start()
        self.check_combinations(self.seed)
        ok("door_rule", "exactly one of 8 combinations opens the door, and leaving it closes the door")
        attempt("not_all_on", self.check_other_seeds)
        ok("exit_clear", self.make_plan())
        winner, trace = self.check_win()
        ok("save_reload", "a new process restored the checksum early and halfway through the winning script")
        ok("replay_recheck", self.check_replay(winner))
        attempt("input_release", lambda: self.check_input_release(trace))
        attempt("toggle", lambda: self.check_space_elsewhere(trace))
        attempt("trap_fail", self.check_trap)
        ok("restart", self.check_restart(winner))
        winner.quit()
        ok("player_runs", "started playing and exited 0 on quit (headless)")


class ActionOracle(Oracle):
    """Wins by searching over short moves and attacks; judges the two skills by comparing twins.

    A twin is the same saved moment played twice, once with the key and once without.
    """

    player_class = ActionPlayer
    point_blank = 0  # attacks pressed with a living enemy right in front

    # --- rewinding ---------------------------------------------------------------
    def _mark(self, p: ActionPlayer) -> tuple[Any, ...]:
        path = self.save_path()
        p.save(path)
        return path, p.obs, list(p.keys), list(p.checksums), list(p.hurts), p.alone, list(p.apart)

    def _back(self, p: ActionPlayer, mark: tuple[Any, ...]) -> None:
        p.load(mark[0], mark[1])
        p.keys, p.checksums, p.hurts, p.still = list(mark[2]), list(mark[3]), list(mark[4]), 0
        p.alone, p.apart = mark[5], list(mark[6])

    @staticmethod
    def _play(p: ActionPlayer, script: list[tuple[str, ...]]) -> list[dict[str, Any]]:
        """Step through `script` while the game goes on; returns the states."""
        states = []
        for keys in script:
            if p.screen != "playing":
                break
            states.append(p.step(*keys)["state"])
        return states

    # --- fighting ----------------------------------------------------------------
    def _strike(self, p: ActionPlayer, face: str) -> bool:
        """Turn, attack once and wait for the swing to end; True when an enemy was hurt."""
        self._play(p, [(face,)])
        before, touch, (axis, sign) = p.hp(), p.state["touch"], DIRS[face]
        self.point_blank += any(
            e["hp"] > 0 and 0 < (e["pos"][axis] - p.pos[axis]) * sign <= 2 * touch
            and abs(e["pos"][1 - axis] - p.pos[1 - axis]) * 2 <= touch for e in p.state["enemies"])
        self._play(p, [("J",)])
        for _ in range(60):
            if p.screen != "playing" or not p.active("attack"):
                break
            p.step(*IDLE)
        if any(was - now > 1 for was, now in zip(before, p.hp())):
            raise Fail("enemy_hp", f"one attack hurt an enemy twice by tick {p.obs['tick']}")
        return p.hp() != before

    def _fight(self, p: ActionPlayer, goal: Callable[[bool, bool], bool], what: str, *,
               dashes: bool = False, flee: bool = False, enough: Callable[[], bool] = lambda: False) -> None:
        """Best-first search until goal(hurt an enemy, dash was cooling when attacking) holds.

        Once enough() holds only a tenth of the budget is left for a better goal.
        """
        stride = max(1, min(30, 2 * p.state["touch"] // max(1, self.speed)))
        moves: list[tuple[str, list[tuple[str, ...]]]] = [("", [IDLE] * 8)]
        moves += [("", [(d,)] * stride) for d in DIRS]
        if dashes:
            moves += [("", [(d, "K"), IDLE]) for d in DIRS]
        if not flee:
            moves += [(d, []) for d in DIRS]
        count, budget = 0, SEARCH_STEPS
        seen: set[Any] = set()
        first = self._mark(p)
        queue: list[Any] = [(0, 0, first)]
        while queue and budget > 0:
            _, _, mark = heapq.heappop(queue)
            self._back(p, mark)
            can_strike = p.nearest() <= 8 * p.state["touch"] and not p.cooldown("attack")
            for face, script in moves:
                if face and not can_strike:
                    continue
                self._back(p, mark)
                budget -= 1  # a move that takes no tick still costs a load
                cooling = p.cooldown("dash") > 2 and not p.active("dash")
                self._play(p, script)
                hurt = bool(face) and self._strike(p, face)
                budget -= len(p.keys) - len(mark[2])
                if goal(hurt, cooling):
                    return
                if enough():
                    budget = min(budget, SEARCH_STEPS // 10)
                if p.screen != "playing":
                    continue
                # Coarse positions: without this, thousands of near-equal walks hide the way on.
                touch = p.state["touch"]
                rough = (tuple(v // touch for v in p.pos), p.health, p.cooldown("attack") > 0, p.cooldown("dash") // 8,
                         tuple((e["hp"], *(v // touch for v in e["pos"])) for e in p.state["enemies"] if e["hp"]))
                if rough in seen:
                    continue
                seen.add(rough)
                count += 1
                # Enemies that merge into one spot die together; finishing one first keeps them apart.
                foes = [e for e in p.state["enemies"] if e["hp"] > 0]
                merged = sum(a["hp"] == b["hp"] and distance(a["pos"], b["pos"]) <= touch // 2
                             for i, a in enumerate(foes) for b in foes[:i])
                lost, near = 3 - p.health, p.nearest() // touch
                if flee:
                    score = 300 * lost - 4 * min(8, near) - (len(p.keys) - len(first[2])) // 4
                else:
                    score = 100 * sum(p.hp()) + 50 * len(foes) + 60 * merged + 60 * lost + min(40, near)
                heapq.heappush(queue, (score, -count, self._mark(p)))  # ties: the latest moment first
            mark[0].unlink()
        raise Stuck(f"could not {what} (searched {SEARCH_STEPS - max(0, budget)} ticks)")

    # --- checks ------------------------------------------------------------------
    def check_start(self) -> None:
        first, again = self.launch(), self.launch()
        if first.obs != again.obs:
            raise Fail("replay_recheck", "two launches with the same seed start differently")
        # Every search and twin below relies on save/load, also in the middle of a dash and a swing.
        self._reload(first, [(key,) for key in DIRS for _ in range(5)])
        self._play(first, [("Right", "K"), IDLE, ("J",)])
        self._reload(first, [IDLE] * 10 + [("Up",)] * 10)
        first.close()
        again.close()
        self.speed = 0  # that dash must not count as walking speed

    def check_input_release(self) -> str:
        for key in DIRS:
            for prefix in ((), *((k,) * 10 for k in DIRS if k != key)):  # back off a wall first
                p = self.launch()
                self._play(p, [(k,) for k in prefix])
                before = p.pos
                for _ in range(BLOCKED_TICKS):
                    p.step(key)
                    if p.pos != before:
                        break
                if p.pos != before:
                    break
                p.close()
            else:
                raise Fail("player_runs", f"holding {key} never moves the player")
            self._check_way(p, key, before)
            self._play(p, [(key,)] * 5 + [IDLE])
            stopped, health = p.pos, p.health
            for _ in range(20):
                p.step(*IDLE)
                if p.health != health:
                    break  # being hit may push the player
                if p.pos != stopped:
                    raise Fail("input_release", f"the player still moves after {key} was released")
            p.close()
        for key in "JK":  # the step rules reject a skill that starts again after the release
            p = self.launch()
            self._play(p, [(key,)] * 5 + [IDLE] * 90)
            p.close()
        return "stopped within 1 tick after releasing each direction; held-then-released J and K stay quiet"

    def check_lose(self) -> str:
        p, touching = self.launch(), 0
        wander = [(key,) for key in DIRS for _ in range(60)]
        for i in range(3 * WAIT_TICKS):
            touching = touching + 1 if p.nearest() <= p.state["touch"] and p.health == 3 else 0
            if touching >= 120:
                raise Fail("damage_and_lose", "touching an enemy for 120 ticks never costs health")
            p.step(*(IDLE if i < WAIT_TICKS else wander[i % len(wander)]))
            if p.screen != "playing":
                break
        if p.screen != "lost":
            raise Stuck(f"no loss within {3 * WAIT_TICKS} ticks without attacking (health {p.health})")
        ticks = p.obs["tick"]
        for key in (*DIRS, "J", "K"):
            for keys in [(key,)] * 10 + [IDLE]:
                p.step(*keys)
        self.check_restart(p)
        p.close()
        return f"without attacking, lost after 3 single contacts at tick {ticks}"

    def make_plan(self) -> None:
        """Find a winning input script; leaves it in self.plan.

        A script that at some point leaves exactly one enemy is preferred: an early win
        shows there, and check_lone_contact needs it. Merged enemies can make it impossible.
        """
        p = self.launch()
        wins: list[list[tuple[str, ...]]] = []

        def won(hurt: bool, cooling: bool) -> bool:
            if any(p.hp()) or p.screen == "lost":
                return False
            if p.screen == "playing":
                p.step(*IDLE)
            wins.append(list(p.keys))
            return p.alone

        try:
            self._fight(p, won, "defeat all 4 enemies", enough=lambda: bool(wins))
        except Stuck:
            self.check_time()
            if not wins:
                if self.point_blank >= 12 and all(hp == [2] * 4 for hp in self._hp_seen()):
                    raise Fail("enemy_hp", f"{self.point_blank} attacks right in front of an enemy never hurt "
                                           "one") from None
                raise
        self.plan = wins[-1]
        p.close()

    def _hp_seen(self) -> list[list[int]]:
        return [[e["hp"] for e in state["enemies"]] for (seed, _), state in self.seen.items() if seed == self.seed]

    def check_win(self) -> tuple[ActionPlayer, list[int]]:
        """Play the plan from tick 0 without any load, saving halfway; also returns the enemies left per tick."""
        p, left = self.launch(), []
        for i, keys in enumerate(self.plan):
            if i == len(self.plan) // 2:
                self._reload(p, [])
            left.append(sum(hp > 0 for hp in p.hp()))
            p.step(*keys)
        if p.screen != "won":
            raise Fail("replay_recheck", "the winning script does not win when replayed from tick 0")
        for key in (*DIRS, "J", "K"):  # the step rules hold the win state, health and enemies still
            for keys in [(key,)] * 10 + [IDLE]:
                p.step(*keys)
        return p, left

    def check_lone_contact(self, last: int) -> str:
        """With one enemy left nobody else can explain a second loss of health."""
        p = self._after(last)
        health = p.health
        while p.screen == "playing" and p.obs["tick"] < last + 1200:
            p.step(*IDLE)
        p.close()
        return f"the last enemy alone took {health - p.health} of {health} health, 1 per contact"

    def _ready(self, start: int) -> ActionPlayer | None:
        """The plan's position after `start` ticks, once both skills are ready and their keys are up."""
        p = self._after(start)
        p.step(*IDLE)
        for _ in range(WAIT_TICKS):
            if p.screen != "playing" or not any(p.active(s) or p.cooldown(s) for s in ("attack", "dash")):
                break
            p.step(*IDLE)
        return p if p.screen == "playing" else None

    def _dash(self, p: ActionPlayer, check: str, when: str) -> tuple[str, tuple[Any, ...]]:
        """Dash from here; returns the direction that beat walking and the moment after the K tick."""
        here, reason = self._mark(p), ""
        for key, (axis, sign) in DIRS.items():
            self._back(p, here)
            walk = [s["player"][axis] * sign for s in self._play(p, [(key,)] * 40)]
            self._back(p, here)
            p.step(key, "K")
            if p.screen != "playing":
                continue
            if not p.active("dash"):
                raise Fail(check, f"K {when} does not dash")
            if not p.cooldown("dash"):
                raise Fail("dash_cooldown", "a dash starts no cooldown")
            after = self._mark(p)
            dash = [p.pos[axis] * sign] + [s["player"][axis] * sign for s in self._play(p, [(key,)] * 39)]
            if any(d > w for d, w in zip(dash, walk)):
                return key, after
            reason = f"a dash {when} moves no farther than walking"
        if reason:
            raise Fail(check, reason)
        raise Stuck(f"the player loses before a dash {when} can be measured")

    def _somewhere(self, starts: list[int], judge: Callable[[ActionPlayer], str], what: str) -> str:
        """Judge from the first of the plan's moments where the player survives long enough."""
        reason = f"the player never survives long enough to judge {what}"
        for start in starts:
            p = self._ready(start)
            if p is None:
                continue
            try:
                return judge(p)
            except Stuck as stuck:
                self.check_time()
                reason = str(stuck)
            finally:
                p.close()
        raise Stuck(reason)

    def _dash_cooldown(self, p: ActionPlayer) -> str:
        _, dashed = self._dash(p, "dash_cooldown", "with cooldown 0")
        self._back(p, dashed)
        full, start = p.cooldown("dash"), len(p.keys)

        def over(hurt: bool, cooling: bool) -> bool:
            if p.cooldown("dash"):
                return p.screen == "playing" and len(p.keys) - start > full + 5
            return p.screen == "playing" and not p.cooldown("attack")

        self._fight(p, over, "survive a whole dash cooldown", flee=True)
        if p.cooldown("dash"):
            raise Fail("dash_cooldown", f"a dash cooldown of {full} is not over {full + 5} ticks later")
        script, marks, ready = p.keys[start:], {}, 0
        self._back(p, dashed)
        for i, keys in enumerate(script):
            left = p.cooldown("dash")
            if not left:
                break
            ready = i + 1
            for part, at in (("early", full - 2), ("halfway", full // 2)):
                if part not in marks and 2 < left <= at:  # the last ticks are left out: off-by-one is no defect
                    marks[part] = i, self._mark(p)
            p.step(*keys)
        if not marks:
            raise Stuck(f"a dash cooldown of {full} ticks is too short to judge")
        for part, (i, mark) in marks.items():
            rest = script[i:ready] + [IDLE] * 5
            self._back(p, mark)
            without = self._play(p, rest)
            self._back(p, mark)
            if self._play(p, [(*rest[0], "K"), *rest[1:]]) != without:
                raise Fail("dash_cooldown", f"K {part} in the cooldown is not ignored")
        self._back(p, dashed)
        self._play(p, script)
        self._dash(p, "dash_cooldown", "after the cooldown")
        return f"K is ignored {' and '.join(marks)} in the {full}-tick cooldown and dashes again after it"

    def _two_actions(self, p: ActionPlayer) -> str:
        here = self._mark(p)
        for key, skill, other in (("J", "attack", "dash"), ("K", "dash", "attack")):
            self._back(p, here)
            alone = [s[other] for s in self._play(p, [IDLE] * 30)]
            self._back(p, here)
            pressed = [s[other] for s in self._play(p, [(key,)] + [IDLE] * 29)]
            if any(a != b for a, b in zip(alone, pressed)):
                raise Fail("two_actions", f"{key} also changes the {other}")
        self._back(p, here)
        p.step("J")
        if p.screen == "playing" and not p.active("attack"):
            raise Fail("two_actions", "J with cooldown 0 does not attack")
        self._play_out(p, "attack")
        note = "the attack has no cooldown of its own"
        if p.cooldown("attack") > 1:
            self._dash(p, "two_actions", "while the attack cools down")
            note = "K dashes while the attack cools down"
        self._back(p, here)
        _, dashed = self._dash(p, "two_actions", "with cooldown 0")
        self._back(p, dashed)
        self._play_out(p, "dash")
        if p.screen == "playing" and p.cooldown("dash") > 1:
            p.step("J")
            if p.screen == "playing" and not p.active("attack"):
                raise Fail("two_actions", "J does not attack while the dash cools down")
        self._back(p, here)
        self._fight(p, lambda hurt, cooling: hurt and cooling, "hurt an enemy while the dash cools down", dashes=True)
        return f"J hurts an enemy while the dash cools down; {note}; neither key starts the other"

    @staticmethod
    def _play_out(p: ActionPlayer, skill: str) -> None:
        """Release everything until the skill's own motion is over."""
        p.step(*IDLE)
        while p.screen == "playing" and p.active(skill) and p.cooldown(skill):
            p.step(*IDLE)

    def judge(self, ok: Callable[[str, str], None], attempt: Callable[..., Any]) -> None:
        self.check_start()
        ok("input_release", self.check_input_release())
        lost: list[str] = []
        attempt("damage_and_lose", lambda: lost.append(self.check_lose()) or lost[0])
        self.make_plan()
        winner, left = self.check_win()
        ok("win_state", f"won at tick {len(self.plan)} with health {winner.health}, and it stays won")
        ok("enemy_hp", "each of the 4 enemies survived one hit and was removed by the second")
        ok("save_reload", "a new process restored the checksum early, in a dash and halfway through the winning script")
        ok("replay_recheck", self.check_replay(winner))
        fewest = min(n for n in left if n)
        first = left.index(fewest)
        last = len(left) - 1 - left[::-1].index(fewest)
        if lost:
            attempt("damage_and_lose", lambda: f"{lost[0]}; " + (
                self.check_lone_contact(first) if fewest == 1 else "no moment with one enemy left was found"))
        starts = [first, (first + last) // 2, 0]
        attempt("dash_cooldown", lambda: self._somewhere(starts, self._dash_cooldown, "the dash cooldown"))
        attempt("two_actions", lambda: self._somewhere(starts, self._two_actions, "the two actions"))
        ok("restart", self.check_restart(winner))
        winner.quit()
        ok("player_runs", "started playing and exited 0 on quit (headless)")


ORACLES: dict[str, type[Oracle]] = {"action": ActionOracle, "delivery": DeliveryOracle,
                                  "switch_puzzle": SwitchOracle}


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
        oracle = ORACLES[task](argv, seed, suite["seeds"], Path(tmp).resolve(), seconds, env)

        def ok(check: str, detail: str) -> None:
            checks[check] = {"result": "pass", "detail": detail}

        stuck: list[str] = []

        def attempt(check: str, judge: Callable[[], str]) -> None:
            """Judge one id; when the oracle cannot reach it, go on with the others."""
            try:
                ok(check, judge())
            except Stuck as reason:
                stuck.append(str(reason))
                checks[check]["detail"] = str(reason)
                oracle.check_time()

        try:
            oracle.judge(ok, attempt)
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
