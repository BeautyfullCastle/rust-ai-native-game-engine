#!/usr/bin/env python3
"""Author command for game_suite_runner.py: one headless Claude Code session per run.

Sends the frozen prompt and the observation contract, unchanged, plus the fixed
ENVIRONMENT note below. Budgets come from the approved suite: turns (requests),
tokens and USD. Nobody answers questions, so a run cannot get human help.

Isolation: the CLI's Bash sandbox has no network, writes only to the project, the
target directory, a per-run temp directory and CARGO_HOME, and cannot read any --deny path; the same paths
are denied to the Read/Edit tools. User and project settings are not loaded, and
repository credentials are removed from the environment. This is one account with
a sandbox, not a separate machine.

Files written to $ORR_SUITE_AUTHOR_DIR: transcript.jsonl, usage.json, stderr.txt.
Exit codes: 0 the session ended by itself, 75 a budget ran out, 1 anything else.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
from typing import Any, Iterable

if __package__:
    from tools import game_suite_manifest as gsm
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import game_suite_manifest as gsm  # type: ignore

EXIT_BUDGET = 75
TOOLS = "Bash,Read,Edit,Write,Glob,Grep"
SECRET_PREFIXES = ("GH_", "GITHUB_", "AWS_", "GOOGLE_", "GIT_")
ENVIRONMENT = """실행 환경 안내 (과제 요구를 바꾸지 않는다)
- 현재 폴더가 방금 만든 새 사용자 프로젝트다. README.md를 먼저 읽는다. 게임과 `player` 실행 파일을 이 프로젝트에 만든다.
- 엔진 소스는 {engine} 에 있고 읽기만 한다. 고치지 않는다.
- 네트워크가 없다. 필요한 크레이트는 이미 받아 두었으므로 cargo는 오프라인으로 돈다. 화면(디스플레이)도 없다.
- 예제 게임(delivery.rs, switchboard.rs 등)은 API 참고로만 읽는다. 그대로 또는 이름만 바꿔 베끼면 실패다.
- 질문에 답할 사람은 없다. 스스로 정하고 끝까지 만든 뒤 직접 시험한다.
- 전체 시간은 빌드를 포함해 {wall}초다. 끝난 뒤 러너가 빈 target 폴더에서 `cargo build --release`(약 5분)를 다시 하므로 그 시간을 남긴다.
"""


def settings(deny: Iterable[str], writable: Iterable[str]) -> dict[str, Any]:
    deny = [str(Path(p)) for p in deny]
    return {
        "sandbox": {
            "enabled": True, "failIfUnavailable": True, "allowUnsandboxedCommands": False,
            "autoAllowBashIfSandboxed": True, "enableWeakerNestedSandbox": True,
            "filesystem": {"denyRead": deny, "allowWrite": list(writable)},
            "network": {"allowedDomains": []},
        },
        "permissions": {"deny": [f"{tool}(/{p}/**)" for p in deny for tool in ("Read", "Edit")]},
    }


def meter(lines: Iterable[str]) -> dict[str, Any]:
    """Count requests and tokens from stream-json, independently of the final summary."""
    usage: dict[str, dict[str, int]] = {}
    models: set[str] = set()
    result: dict[str, Any] = {}
    for line in lines:
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if event.get("type") == "assistant":
            message = event["message"]
            usage[message["id"]] = message.get("usage") or {}
            models.add(message.get("model", "unknown"))
        elif event.get("type") == "result":
            result = event
    keys = ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens", "output_tokens")
    return {"requests": len(usage), "tokens": sum(u.get(k) or 0 for u in usage.values() for k in keys),
            "models": sorted(models), "cost_usd": result.get("total_cost_usd"), "subtype": result.get("subtype"),
            "is_error": result.get("is_error"), "num_turns": result.get("num_turns"),
            "result_usage": result.get("modelUsage"), "permission_denials": len(result.get("permission_denials") or [])}


def classify(report: dict[str, Any], *, returncode: int, over_budget: bool) -> int:
    if over_budget or report["subtype"] in ("error_max_turns", "error_max_budget_usd"):
        return EXIT_BUDGET
    return 0 if returncode == 0 and report["subtype"] == "success" and not report["is_error"] else 1


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--suite", type=Path, required=True)
    parser.add_argument("--engine", type=Path, required=True)
    parser.add_argument("--deny", action="append", default=[], help="absolute path the session must not read")
    parser.add_argument("--claude", default="claude")
    args = parser.parse_args(argv)
    suite = gsm.validate(gsm.load(args.suite))
    if suite["status"] != "approved" or suite["model"]["provider"] != "anthropic":
        print("error: the suite does not approve this provider", file=sys.stderr)
        return 1
    model, budget = suite["model"], suite["budget"]
    env = {k: v for k, v in os.environ.items() if not k.startswith(SECRET_PREFIXES)}
    env["CARGO_NET_OFFLINE"] = "true"
    out = Path(env["ORR_SUITE_AUTHOR_DIR"])
    out.mkdir(parents=True, exist_ok=True)
    target = env["CARGO_TARGET_DIR"]
    Path(target).mkdir(parents=True, exist_ok=True)
    # The CLI records the shell's directory here after every command; if the sandbox cannot
    # write it, successful commands report exit 1.
    scratch = out.parent.parent / "tmp"
    scratch.mkdir(exist_ok=True)
    env.update(CLAUDE_CODE_TMPDIR=str(scratch), TMPDIR=str(scratch))
    cargo_home = env.get("CARGO_HOME") or str(Path.home() / ".cargo")
    config = out / "settings.json"
    config.write_text(json.dumps(settings(args.deny, [target, cargo_home, str(scratch)]), indent=2), encoding="utf-8")
    prompt = "\n".join([Path(env["ORR_SUITE_PROMPT_FILE"]).read_text(encoding="utf-8"),
                        ENVIRONMENT.format(engine=args.engine, wall=env["ORR_SUITE_WALL_SECONDS"]),
                        Path(env["ORR_SUITE_CONTRACT_FILE"]).read_text(encoding="utf-8")])
    (out / "prompt.txt").write_text(prompt, encoding="utf-8")
    command = [args.claude, "-p", "--model", model["version"], "--output-format", "stream-json", "--verbose",
               "--setting-sources", "", "--settings", str(config), "--strict-mcp-config",
               "--tools", TOOLS, "--permission-mode", "acceptEdits", "--no-session-persistence",
               "--max-turns", str(budget["max_requests_per_run"]), "--max-budget-usd", str(model["cost_budget_usd"])]
    requests_file = Path(env["ORR_SUITE_REQUESTS_FILE"])
    lines: list[str] = []
    over = False
    with (out / "transcript.jsonl").open("w", encoding="utf-8") as log, (out / "stderr.txt").open("wb") as err:
        proc = subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err,
                                text=True, encoding="utf-8")
        assert proc.stdin and proc.stdout
        proc.stdin.write(prompt)
        proc.stdin.close()
        for line in proc.stdout:
            log.write(line)
            log.flush()
            lines.append(line)
            if '"type":"assistant"' in line and not over:
                now = meter(lines)
                requests_file.write_text(str(now["requests"]), encoding="utf-8")
                if now["tokens"] > model["token_budget"] or now["requests"] > budget["max_requests_per_run"]:
                    over = True
                    proc.terminate()
        code = proc.wait()
    report = meter(lines)
    report.update(returncode=code, over_budget=over, model_alias=model["version"], model_seed="unsupported")
    (out / "usage.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    requests_file.write_text(str(report["requests"]), encoding="utf-8")
    print(json.dumps({k: report[k] for k in ("requests", "tokens", "cost_usd", "subtype", "models")}))
    return classify(report, returncode=code, over_budget=over)


if __name__ == "__main__":
    sys.exit(main())
