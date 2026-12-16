#!/usr/bin/env python3
"""Source census checks for the Collect UI layout tests; not Rust/native execution evidence.

The CI inventories this file used to audit lived in `.github/workflows/determinism.yml`,
which was removed. Only the source checks remain.
"""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]
ADDED = [
    "collect_ui::tests::layout_document_matches_rendered_frame_order_geometry_and_clips",
    "collect_ui::tests::layout_document_rejects_invalid_document_and_viewport",
]


class CollectUiCensusTests(unittest.TestCase):
    def test_ordinary_layout_tests_are_in_the_collect_ui_source(self):
        source = (ROOT / "crates/orr_sample/src/collect_ui.rs").read_text()
        for name in ADDED:
            self.assertRegex(source, r"#\[test\]\s+fn " + name.split("::")[-1] + r"\(")
        self.assertIn('#[cfg(feature = "collect-ui")]\npub mod collect_ui;',
                      (ROOT / "crates/orr_sample/src/lib.rs").read_text())


if __name__ == "__main__":
    unittest.main()
