"""Adapter tests with a fake CLI: no model, network or Rust build."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from tools import game_suite_claude_author as ga
from tools import game_suite_manifest as gsm

V2 = gsm.ROOT / "tools" / "game_suite" / "suite-v2.json"
FAKE = """#!{py}
import json, os, sys
from pathlib import Path
Path(os.environ["FAKE_OUT"]).write_text(json.dumps({{"argv": sys.argv, "stdin": sys.stdin.read(), "env": dict(os.environ)}}))
for i in range({turns}):
    print(json.dumps({{"type": "assistant", "message": {{"id": f"m{{i}}", "model": "fake", "usage": {{"input_tokens": {tokens}, "output_tokens": 1}}}}}}, separators=(",", ":")), flush=True)
print(json.dumps({{"type": "result", "subtype": "{subtype}", "is_error": False, "total_cost_usd": 1.5, "num_turns": {turns}}}))
"""


class ClaudeAuthor(unittest.TestCase):
    def run_adapter(self, suite=V2, turns=2, tokens=10, subtype="success"):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        (root / "runner").mkdir()
        fake = root / "claude"
        fake.write_text(FAKE.format(py=sys.executable, turns=turns, tokens=tokens, subtype=subtype))
        fake.chmod(0o755)
        (root / "prompt").write_text("PROMPT\n")
        (root / "contract").write_text("CONTRACT\n")
        env = dict(os.environ, FAKE_OUT=str(root / "seen.json"), GH_TOKEN="secret", ORR_SUITE_AUTHOR_DIR=str(root / "runner/author"),
                   ORR_SUITE_PROMPT_FILE=str(root / "prompt"), ORR_SUITE_CONTRACT_FILE=str(root / "contract"),
                   ORR_SUITE_REQUESTS_FILE=str(root / "requests"), ORR_SUITE_WALL_SECONDS="3600", CARGO_TARGET_DIR=str(root / "target"))
        done = subprocess.run([sys.executable, "-B", str(gsm.ROOT / "tools/game_suite_claude_author.py"), "--suite", str(suite),
                               "--engine", "/engine", "--deny", "/hidden", "--claude", str(fake)], env=env, capture_output=True, text=True)
        return root, done

    def test_sends_prompt_and_contract_with_isolation_and_budgets(self):
        root, done = self.run_adapter()
        self.assertEqual(done.returncode, 0, done.stderr)
        seen = json.loads((root / "seen.json").read_text())
        self.assertTrue(seen["stdin"].startswith("PROMPT\n"))
        self.assertTrue(seen["stdin"].endswith("CONTRACT\n"))
        self.assertNotIn("GH_TOKEN", seen["env"])
        self.assertEqual(seen["env"]["CARGO_NET_OFFLINE"], "true")
        argv = seen["argv"]
        self.assertEqual(argv[argv.index("--max-turns") + 1], "300")
        self.assertEqual(argv[argv.index("--max-budget-usd") + 1], "10")
        config = json.loads(Path(argv[argv.index("--settings") + 1]).read_text())
        self.assertFalse(config["sandbox"]["allowUnsandboxedCommands"])
        self.assertTrue(config["sandbox"]["failIfUnavailable"])
        self.assertEqual(config["sandbox"]["network"]["allowedDomains"], [])
        self.assertEqual(config["permissions"]["deny"], ["Read(//hidden/**)", "Edit(//hidden/**)"])
        self.assertEqual((root / "requests").read_text(), "2")
        usage = json.loads((root / "runner/author/usage.json").read_text())
        self.assertEqual((usage["requests"], usage["tokens"], usage["cost_usd"], usage["models"]), (2, 22, 1.5, ["fake"]))

    def test_budgets_and_errors_are_not_confused(self):
        self.assertEqual(self.run_adapter(tokens=30_000_000)[1].returncode, ga.EXIT_BUDGET)
        self.assertEqual(self.run_adapter(subtype="error_max_budget_usd")[1].returncode, ga.EXIT_BUDGET)
        self.assertEqual(self.run_adapter(subtype="error_max_turns")[1].returncode, ga.EXIT_BUDGET)
        self.assertEqual(self.run_adapter(subtype="error_during_execution")[1].returncode, 1)

    def test_unapproved_suite_is_refused(self):
        root, done = self.run_adapter(suite=gsm.DEFAULT)
        self.assertEqual(done.returncode, 1)
        self.assertFalse((root / "seen.json").exists())

    def test_v2_differs_from_v1_only_in_the_approval(self):
        v1, v2 = gsm.load(gsm.DEFAULT), gsm.validate(gsm.load(V2))
        changed = {k for k in v1 if v1[k] != v2[k]}
        self.assertEqual(changed, {"suite_id", "status", "frozen_on", "model"})


if __name__ == "__main__":
    unittest.main()
