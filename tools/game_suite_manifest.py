#!/usr/bin/env python3
"""Validate the frozen design-v2 game suite manifest and print its run plan.

The suite (docs/game-suite-v1.md) fixes the three task prompts, the three
seeds, budgets, acceptance checks and failure classes *before* any run.
Editing a frozen manifest changes its digest and fails `--check`; make a new
suite version instead.

Usage:
  python3 tools/game_suite_manifest.py --check [PATH]
  python3 tools/game_suite_manifest.py --plan  [PATH]
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import sys
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
DEFAULT = ROOT / "tools" / "game_suite" / "suite-v1.json"
FORMAT = "orr.game-suite-manifest/1"

# suite_id -> sha256 of the canonical JSON. Never edit an entry; add a new suite.
FROZEN = {
    "game-suite-v1": "eb6b9a27526e1fbd6c80f97d31fef99874e12ae94c45edcb37333e06125cd0a6",
    # Same tasks, seeds, budgets and acceptance as v1; adds the approved model (#620).
    "game-suite-v2": "6579a5a83c81d066204061ef61a1818106193c2a441d636e08841993569910de",
}

TASK_IDS = ("delivery", "switch_puzzle", "action")
COMMON_IDS = ("builds", "player_runs", "input_release", "restart", "save_reload", "replay_recheck")
FAILURE_CLASSES = (
    "requirement_or_game_logic", "authoring_or_compile", "input_view_or_delivery",
    "determinism_or_replay", "budget_exceeded", "infrastructure_abort",
    "human_intervention", "not_started_or_unresolved",
)
STATUSES = ("frozen-unmeasured", "approved")
MODEL_FIELDS = ("provider", "version", "token_budget", "cost_budget_usd")


class SuiteError(ValueError):
    pass


def canonical(value: Any) -> bytes:
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode("utf-8")


def digest(value: Any) -> str:
    return hashlib.sha256(canonical(value)).hexdigest()


def _require(cond: bool, message: str) -> None:
    if not cond:
        raise SuiteError(message)


def _ids(items: Any, where: str) -> list[str]:
    _require(isinstance(items, list) and items, f"{where} must be a non-empty list")
    ids = []
    for item in items:
        _require(isinstance(item, dict) and set(item) == {"id", "check"}, f"{where} entries need exactly id and check")
        _require(isinstance(item["id"], str) and item["id"], f"{where} id must be a non-empty string")
        _require(isinstance(item["check"], str) and len(item["check"]) >= 20, f"{where}.{item['id']} check is too short")
        ids.append(item["id"])
    _require(len(set(ids)) == len(ids), f"{where} has duplicate ids")
    return ids


def validate(value: Any, *, frozen: dict[str, str] | None = None) -> dict[str, Any]:
    """Return the manifest if it satisfies the suite contract; raise SuiteError otherwise."""
    frozen = FROZEN if frozen is None else frozen
    _require(isinstance(value, dict), "manifest must be an object")
    _require(value.get("format") == FORMAT, "unsupported manifest format")
    suite = value.get("suite_id")
    _require(isinstance(suite, str) and suite, "suite_id is required")
    _require(value.get("status") in STATUSES, "status must be frozen-unmeasured or approved")

    seeds = value.get("seeds")
    _require(isinstance(seeds, list) and len(seeds) == 3, "exactly three seeds are required")
    _require(all(type(s) is int and 0 <= s <= 0xFFFF_FFFF for s in seeds), "seeds must be u32 integers")
    _require(len(set(seeds)) == 3, "seeds must be distinct")

    start = value.get("start", {})
    _require(start.get("kind") == "new_user_project", "every run must start from a new user project")
    _require((ROOT / start.get("bootstrap", "")).is_file(), "start.bootstrap must name a file in the repository")

    budget = value.get("budget", {})
    _require(budget.get("max_interventions") == 0, "interventions must be 0")
    _require(budget.get("extend_after_failure") is False, "budgets cannot be extended after a failure")
    for key in ("wall_seconds_per_run", "max_requests_per_run"):
        _require(type(budget.get(key)) is int and budget[key] > 0, f"budget.{key} must be a positive integer")
    _require({"build", "downtime", "resume"} <= set(budget.get("includes", [])),
             "the wall budget must include build, downtime and resume")

    model = value.get("model", {})
    _require(all(k in model for k in MODEL_FIELDS), "model must declare provider, version, token and cost budgets")
    if value["status"] == "approved":
        _require(all(model[k] is not None for k in MODEL_FIELDS), "an approved suite must pin provider, version and budgets")
        _require(model["provider"] != "mock", "mock runs do not count toward the success rate")
    else:
        _require(model["provider"] is None, "an unapproved suite must not name a provider")

    _require(tuple(value.get("failure_classes", ())) == FAILURE_CLASSES, "failure classes must match design-v2 §3")
    forbidden = value.get("forbidden_sources")
    _require(isinstance(forbidden, list) and forbidden, "forbidden_sources is required")
    for path in forbidden:
        _require((ROOT / path).exists(), f"forbidden source {path} does not exist")

    _require(tuple(_ids(value.get("common_acceptance"), "common_acceptance")) == COMMON_IDS,
             "common acceptance must cover build, player, input release, restart, save and replay")
    tasks = value.get("tasks")
    _require(isinstance(tasks, list) and tuple(t.get("id") for t in tasks) == TASK_IDS,
             "tasks must be delivery, switch_puzzle, action in that order")
    for task in tasks:
        _require(isinstance(task.get("prompt"), str) and len(task["prompt"]) >= 80, f"{task['id']} prompt is too short")
        _require("새 Orrery 사용자 프로젝트" in task["prompt"], f"{task['id']} prompt must ask for a new user project")
        ids = _ids(task.get("acceptance"), f"{task['id']}.acceptance")
        _require(len(ids) >= 3, f"{task['id']} needs at least three task-specific checks")
        _require(not set(ids) & set(COMMON_IDS), f"{task['id']} repeats a common acceptance id")

    expected = frozen.get(suite)
    _require(expected is not None, f"{suite} is not registered in FROZEN")
    actual = digest(value)
    _require(actual == expected, f"{suite} digest {actual} differs from the frozen {expected}; add a new suite version")
    return value


def plan(value: dict[str, Any]) -> list[str]:
    """The pre-registered run ids: task-major, then seed order. All count in the denominator."""
    return [f"{value['suite_id']}/{task['id']}/s{seed}" for task in value["tasks"] for seed in value["seeds"]]


def load(path: Path) -> Any:
    return json.loads(path.read_text(encoding="utf-8"))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--plan", action="store_true")
    mode.add_argument("--digest", action="store_true", help="print the digest without checking the freeze")
    parser.add_argument("path", nargs="?", type=Path, default=DEFAULT)
    args = parser.parse_args(argv)
    value = load(args.path)
    if args.digest:
        print(digest(value))
        return 0
    try:
        validate(value)
    except SuiteError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    if args.plan:
        print("\n".join(plan(value)))
    else:
        print(f"ok {value['suite_id']} {value['status']} {digest(value)} runs={len(plan(value))}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
