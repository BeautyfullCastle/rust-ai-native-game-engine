#!/usr/bin/env python3
"""Measure the static-Rust game-logic loop: edit gameplay source -> cargo build -> run.

Design v2 §4 asks for the build/link share of the edit->run loop before any
WASM scripting prototype. This tool edits one real gameplay constant in
`examples/static-game-starter/src/delivery.rs` (the courier goal x), rebuilds a
chosen binary, runs the headless player trace, and records wall times. The file
is always restored on exit. Output is one JSON object on stdout.

Example:
    python3 tools/logic_iteration_bench.py --profile dev --bin player --no-default-features --reps 3
    python3 tools/logic_iteration_bench.py --profile iterate --bin editor --reps 3 --no-run
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
STARTER = ROOT / "examples/static-game-starter"
TARGET = STARTER / "src/delivery.rs"
SCENE = STARTER / "scenes/delivery.scene.yaml"
ORIGINAL = "goal: FPVec2::new(FP::from_raw(4 << 16), FP::ZERO),"
# Win trace for the stock scene (goal comes from the scene, so the run checks the
# rebuilt binary end to end; the edited setup() default is real gameplay code).
TRACE = '[{"ticks":4,"input":{"dx":1,"dy":0,"deliver":0}},{"ticks":1,"input":{"dx":0,"dy":0,"deliver":1}}]'


def edited(text: str, rep: int) -> str:
    # Alternate 5,6,5,... so every rep is a real source change from the previous build.
    return text.replace(ORIGINAL, ORIGINAL.replace("4 << 16", f"{5 + rep % 2} << 16"))


def cargo_build(args, env) -> tuple[float, int, str]:
    cmd = ["cargo", "build", "-p", "orr_static_starter", "--bin", args.bin]
    if args.profile != "dev":
        cmd += ["--profile", args.profile]
    if args.no_default_features:
        cmd.append("--no-default-features")
    if args.features:
        cmd += ["--features", args.features]
    t0 = time.monotonic()
    p = subprocess.run(cmd, cwd=ROOT, env=env, capture_output=True, text=True)
    dt = time.monotonic() - t0
    if p.returncode != 0:
        sys.stderr.write(p.stderr[-4000:])
        raise SystemExit(f"build failed: {' '.join(cmd)}")
    compiled = sum(1 for line in p.stderr.splitlines() if line.strip().startswith("Compiling "))
    return dt, compiled, " ".join(cmd)


def run_player(args, env, trace_path: Path) -> tuple[float, str]:
    target_dir = Path(env.get("CARGO_TARGET_DIR", ROOT / "target"))
    exe = target_dir / ("debug" if args.profile == "dev" else args.profile) / args.bin
    t0 = time.monotonic()
    p = subprocess.run([str(exe), "delivery", str(SCENE), str(trace_path)], cwd=ROOT,
                       env=env, capture_output=True, text=True)
    dt = time.monotonic() - t0
    if p.returncode != 0 or "outcome=won" not in p.stdout:
        raise SystemExit(f"player run failed: {p.stdout} {p.stderr}")
    return dt, p.stdout.strip()


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--profile", choices=["dev", "iterate", "release"], default="dev")
    ap.add_argument("--bin", default="player")
    ap.add_argument("--features", default="")
    ap.add_argument("--no-default-features", action="store_true")
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--no-run", action="store_true", help="build only (for windowed binaries)")
    ap.add_argument("--target-dir", help="CARGO_TARGET_DIR (use an empty one for a cold build)")
    args = ap.parse_args()

    env = dict(os.environ)
    if args.target_dir:
        env["CARGO_TARGET_DIR"] = args.target_dir
    original = TARGET.read_text()
    if original.count(ORIGINAL) != 1:
        raise SystemExit("delivery.rs no longer contains the expected goal line")
    trace_path = Path(env.get("CARGO_TARGET_DIR", ROOT / "target")) / "logic_iteration_trace.json"
    trace_path.parent.mkdir(parents=True, exist_ok=True)
    trace_path.write_text(TRACE)

    result = {"profile": args.profile, "bin": args.bin, "features": args.features,
              "no_default_features": args.no_default_features,
              "host": {"cpus": os.cpu_count(), "machine": platform.machine(), "system": platform.system()},
              "rustc": subprocess.run(["rustc", "-V"], capture_output=True, text=True).stdout.strip()}
    try:
        first, compiled, cmd = cargo_build(args, env)
        result["command"] = cmd
        result["initial_build_s"] = round(first, 2)
        result["initial_crates_compiled"] = compiled
        reps = []
        for rep in range(args.reps):
            TARGET.write_text(edited(original, rep))
            build, compiled, _ = cargo_build(args, env)
            row = {"build_s": round(build, 2), "crates_compiled": compiled}
            if not args.no_run:
                run, line = run_player(args, env, trace_path)
                row["run_s"] = round(run, 3)
                row["build_share"] = round(build / (build + run), 4)
                row["output"] = line
            reps.append(row)
        result["reps"] = reps
        builds = [r["build_s"] for r in reps]
        result["median_build_s"] = statistics.median(builds)
        if not args.no_run:
            result["median_run_s"] = statistics.median(r["run_s"] for r in reps)
            result["median_build_share"] = statistics.median(r["build_share"] for r in reps)
    finally:
        TARGET.write_text(original)
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
