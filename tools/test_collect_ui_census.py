#!/usr/bin/env python3
"""Source census checks for the Collect UI layout tests; not Rust/native execution evidence.

The CI inventories this file used to audit lived in `.github/workflows/determinism.yml`,
which was removed. Only the source checks remain.
"""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
ADDED = [
    "collect_ui::tests::layout_document_matches_rendered_frame_order_geometry_and_clips",
    "collect_ui::tests::layout_document_rejects_invalid_document_and_viewport",
]

# `pub mod collect_ui;` compiled whenever `collect-ui` is on: either that feature
# alone or an `any(...)` list of plain features that names it (room-ui shares it).
_FEATURE = r'feature = "[a-z0-9-]+"'
MODULE_CFG = re.compile(
    r'#\[cfg\((?:feature = "collect-ui"|any\((?:' + _FEATURE + r', )*feature = "collect-ui"'
    r'(?:, ' + _FEATURE + r')*\))\)\]\npub mod collect_ui;\n')


class CollectUiCensusTests(unittest.TestCase):
    def test_ordinary_layout_tests_are_in_the_collect_ui_source(self):
        source = (ROOT / "crates/orr_sample/src/collect_ui.rs").read_text()
        for name in ADDED:
            self.assertRegex(source, r"#\[test\]\s+fn " + name.split("::")[-1] + r"\(")
        self.assertRegex((ROOT / "crates/orr_sample/src/lib.rs").read_text(), MODULE_CFG)

    def test_module_cfg_pattern(self):
        # `collect-ui` must still compile the module; other features may share it.
        for cfg in ('feature = "collect-ui"',
                    'any(feature = "collect-ui", feature = "room-ui")',
                    'any(feature = "room-ui", feature = "collect-ui")'):
            self.assertRegex(f"#[cfg({cfg})]\npub mod collect_ui;\n", MODULE_CFG)
        for cfg in ('feature = "room-ui"', 'all(feature = "collect-ui", feature = "room-ui")',
                    'not(feature = "collect-ui")', 'feature = "collect-ui-extra"'):
            self.assertNotRegex(f"#[cfg({cfg})]\npub mod collect_ui;\n", MODULE_CFG)


if __name__ == "__main__":
    unittest.main()
