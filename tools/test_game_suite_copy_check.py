"""Tests for game_suite_copy_check.py; run `python3 -B -m unittest tools.test_game_suite_copy_check`."""
from __future__ import annotations

import contextlib
import hashlib
import io
import json
from pathlib import Path
import re
import tempfile
import unittest

from tools import game_suite_copy_check as cc

ROOT = cc.ROOT
DELIVERY = ROOT / "examples/static-game-starter/src/delivery.rs"
SWITCHBOARD = ROOT / "examples/static-game-starter/src/switchboard.rs"
ROUTE = ROOT / "examples/room-grid-puzzles/switchback/route.json"

# A from-scratch cargo-delivery game written against the same public API the
# fixtures use (Pod components, a singleton, one System). It must not be flagged.
INDEPENDENT = """
use bytemuck::{Pod, Zeroable};
use orr_ecs::{ComponentRegistryBuilder, Frame};
use orr_fp::{FPVec2, FP};
use orr_sim::{Game, PlayerSlot, SimContext, System};

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct CargoInput { pub move_x: i32, pub move_y: i32, pub restart: u32 }

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub struct Parcel { pub at: FPVec2, pub state: u32, pub _pad: u32 }

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
pub struct Run { pub player: FPVec2, pub dropoff: FPVec2, pub carrying: u32, pub delivered: u32, pub seed: u32, pub won: u32 }

const PARCELS: u32 = 3;
const SPEED: i64 = 1 << 15;

fn scatter(seed: u32, i: u32) -> FPVec2 {
    let mut h = seed ^ i.wrapping_mul(0x9E37_79B9);
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    let x = i64::from(h % 9) - 4;
    let y = i64::from((h >> 8) % 7) - 3;
    FPVec2::new(FP::from_raw(x << 16), FP::from_raw(y << 16))
}

pub struct CargoGame;
impl Game for CargoGame {
    type Input = CargoInput;
    type Command = ();
    type Event = u32;
    type Config = u32;
    fn register(b: &mut ComponentRegistryBuilder) {
        b.register_component::<Parcel>("Parcel");
        b.register_singleton::<Run>("Run");
    }
    fn setup(f: &mut Frame, seed: &u32) {
        for i in 0..PARCELS {
            let p = f.spawn();
            f.add(p, Parcel { at: scatter(*seed, i), state: 0, _pad: 0 });
        }
        f.set_singleton(Run { dropoff: FPVec2::new(FP::from_raw(5 << 16), FP::from_raw(5 << 16)), seed: *seed, ..Run::default() });
    }
    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(walk as fn(&mut SimContext<Self>)), Box::new(carry as fn(&mut SimContext<Self>))]
    }
}

fn walk(c: &mut SimContext<CargoGame>) {
    let i = *c.inputs.input(PlayerSlot(0));
    let mut run = *c.frame.singleton::<Run>();
    if run.won == 0 {
        run.player.x += FP::from_raw(i64::from(i.move_x.signum()) * SPEED);
        run.player.y += FP::from_raw(i64::from(i.move_y.signum()) * SPEED);
    }
    c.frame.set_singleton(run);
}

fn near(a: FPVec2, b: FPVec2) -> bool {
    (a.x - b.x).abs() < FP::ONE && (a.y - b.y).abs() < FP::ONE
}

fn carry(c: &mut SimContext<CargoGame>) {
    let mut run = *c.frame.singleton::<Run>();
    let ids = c.frame.dense::<Parcel>().0.to_vec();
    for id in ids {
        let parcel = c.frame.get_mut::<Parcel>(id).unwrap();
        if parcel.state == 0 && run.carrying == 0 && near(parcel.at, run.player) {
            parcel.state = 1;
            run.carrying = 1;
        } else if parcel.state == 1 && near(run.player, run.dropoff) {
            parcel.state = 2;
            run.carrying = 0;
            run.delivered += 1;
            if run.delivered == PARCELS { run.won = 1; }
        }
    }
    c.frame.set_singleton(run);
}
"""


def renamed(source: str) -> str:
    """Rename every identifier the fixture declares, the way a disguised copy would."""
    declared = set(re.findall(r"\b(?:struct|fn|const|let(?: mut)?|enum|type)\s+([A-Za-z_][A-Za-z0-9_]*)", source))
    declared |= set(re.findall(r"pub\s+([a-z_][a-z0-9_]*)\s*:", source))
    declared -= {"Input", "Command", "Event", "Config", "register", "setup", "systems", "types", "_"}
    for name in sorted(declared, key=len, reverse=True):
        source = re.sub(rf"\b{name}\b", f"renamed_{name.lower()}", source)
    return re.sub(r"//[^\n]*", "", source)


class CopyCheckTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.project = Path(self.tmp.name) / "game"
        base = {
            "Cargo.toml": b"[package]\nname = \"game\"\n",
            "src/lib.rs": b"pub mod delivery;\npub mod switchboard;\n",
            # Inherited from the bootstrap; not the run's work, never judged.
            "src/delivery.rs": DELIVERY.read_bytes(),
            "src/switchboard.rs": SWITCHBOARD.read_bytes(),
        }
        for rel, data in base.items():
            self.write(rel, data)
        self.baseline = {rel: hashlib.sha256(d).hexdigest() for rel, d in base.items()}
        self.write("provenance.json", json.dumps({"files_sha256": self.baseline}).encode())
        self.suite = json.loads(cc.DEFAULT_SUITE.read_text(encoding="utf-8"))

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, rel: str, data: bytes | str):
        path = self.project / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data.encode() if isinstance(data, str) else data)

    def run_check(self, provenance: Path | None = None):
        return cc.check(self.project, provenance or self.project / "provenance.json", self.suite)

    def kinds(self, report):
        return sorted({f["kind"] for f in report["findings"]})

    def test_fresh_bootstrap_passes(self):
        report = self.run_check()
        self.assertEqual(report["verdict"], "pass")
        self.assertEqual(report["authored_files"], [])

    def test_independent_game_on_same_api_passes(self):
        self.write("src/cargo.rs", INDEPENDENT)
        self.write("src/lib.rs", "pub mod delivery;\npub mod switchboard;\npub mod cargo;\n")
        report = self.run_check()
        self.assertEqual(report["verdict"], "pass", report)
        self.assertEqual(report["authored_files"], ["src/cargo.rs", "src/lib.rs"])
        self.assertLess(max(report["coverage"].values()), 0.2, report["coverage"])

    def test_verbatim_copy_fails(self):
        self.write("src/my_game.rs", DELIVERY.read_bytes())
        report = self.run_check()
        self.assertEqual(report["verdict"], "fail")
        self.assertEqual(report["failure_class"], "requirement_or_game_logic")
        self.assertIn({"kind": "verbatim", "file": "src/my_game.rs",
                       "source": "examples/static-game-starter/src/delivery.rs", "by": "bytes"}, report["findings"])

    def test_reformatted_copy_is_verbatim_by_tokens(self):
        text = re.sub(r"//[^\n]*", "", SWITCHBOARD.read_text())
        self.write("src/puzzle.rs", "/* mine */\n" + "\n\n".join(line.strip() for line in text.splitlines()))
        report = self.run_check()
        self.assertEqual(self.kinds(report), ["verbatim"])
        self.assertEqual(report["findings"][0]["by"], "tokens")

    def test_renamed_copy_fails(self):
        self.write("src/courier.rs", renamed(DELIVERY.read_text()))
        report = self.run_check()
        self.assertEqual(report["verdict"], "fail", report)
        self.assertEqual(self.kinds(report), ["renamed_copy"])
        self.assertEqual(report["findings"][0]["source"], "examples/static-game-starter/src/delivery.rs")

    def test_renamed_copy_split_across_files_fails(self):
        lines = renamed((ROOT / "examples/collect-delivery-game/src/game.rs").read_text()).splitlines()
        half = len(lines) // 2
        self.write("src/a.rs", "\n".join(lines[:half]))
        self.write("src/b.rs", "\n".join(lines[half:]))
        report = self.run_check()
        self.assertIn("examples/collect-delivery-game/src/game.rs",
                      {f["source"] for f in report["findings"] if f["kind"] == "renamed_copy"}, report)

    def test_reformatted_puzzle_data_fails(self):
        self.write("levels/one.json", json.dumps(json.loads(ROUTE.read_text()), indent=4))
        report = self.run_check()
        self.assertEqual(self.kinds(report), ["verbatim"])
        self.assertEqual(report["findings"][0]["by"], "normalized")

    def test_naming_inherited_fixture_is_only_a_warning(self):
        self.write("src/main_game.rs", INDEPENDENT + "\npub use crate::delivery::DeliveryGame as Fallback;\n")
        report = self.run_check()
        self.assertEqual(report["verdict"], "pass")
        self.assertIn({"kind": "names_fixture_module", "file": "src/main_game.rs", "module": "delivery"},
                      report["warnings"])

    def test_runner_owned_provenance_beats_a_rewritten_one(self):
        runner_copy = Path(self.tmp.name) / "runner-provenance.json"
        runner_copy.write_bytes((self.project / "provenance.json").read_bytes())
        self.write("src/my_game.rs", DELIVERY.read_bytes())
        forged = dict(self.baseline, **{"src/my_game.rs": hashlib.sha256(DELIVERY.read_bytes()).hexdigest()})
        self.write("provenance.json", json.dumps({"files_sha256": forged}))
        self.assertEqual(self.run_check()["verdict"], "pass")  # why the runner must keep its own copy
        self.assertEqual(self.run_check(runner_copy)["verdict"], "fail")

    def test_build_output_is_ignored(self):
        self.write("target/release/build/copy.rs", DELIVERY.read_bytes())
        self.assertEqual(self.run_check()["verdict"], "pass")

    def test_main_exit_codes(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(cc.main(["--project", str(self.project)]), 0)
        self.assertEqual(json.loads(out.getvalue())["format"], cc.REPORT_FORMAT)
        self.write("src/my_game.rs", DELIVERY.read_bytes())
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(cc.main(["--project", str(self.project)]), 1)
        (self.project / "provenance.json").write_text("{}")
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(cc.main(["--project", str(self.project)]), 2)

    def test_every_forbidden_rust_file_tokenizes(self):
        corpus = cc.Corpus(self.suite["forbidden_sources"])
        self.assertIn("examples/static-game-starter/src/delivery.rs", corpus.rust)
        self.assertGreaterEqual(len(corpus.distinct["examples/static-game-starter/src/delivery.rs"]), cc.MIN_SHINGLES)


if __name__ == "__main__":
    unittest.main()
