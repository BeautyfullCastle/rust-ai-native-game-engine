#!/usr/bin/env python3
"""Independent gate contract and negative fixtures; standard library only."""
import ast
import pathlib
import re
import tempfile
import unittest
from unittest import mock
import static_model_assemble_gate as gate

ROOT = pathlib.Path(__file__).resolve().parents[1]

class Fixtures(unittest.TestCase):
    def test_exact_model_census_and_socket_required(self):
        source=(ROOT/'crates/orr_model/tests/static_model_assemble.rs').read_text()
        names=re.findall(r'#\[test\]\n(?:#\[ignore[^\n]*\n)?fn (\w+)',source)
        ignored=re.findall(r'#\[test\]\n#\[ignore[^\n]*\nfn (\w+)',source)
        self.assertEqual(ignored,[gate.CLI_TEST])
        self.assertEqual(set(names),set(gate.model_tests('linux'))|{'cli_windows_nonlocal_prefixes_reject',gate.CLI_TEST})
        self.assertNotIn(gate.CLI_TEST,gate.model_tests('linux'))
        self.assertIn('cli_unix_socket_inputs_reject_without_opening_or_publishing',gate.model_tests('linux'))
        self.assertNotIn('cli_unix_socket_inputs_reject_without_opening_or_publishing',gate.model_tests('win32'))

    def test_source_snapshot_bytes_modes_and_inventory(self):
        with tempfile.TemporaryDirectory() as root:
            root=pathlib.Path(root); p=root/'a';p.write_bytes(b'a')
            with mock.patch.object(gate,'source_root',root):
                first=gate.snapshot(); p.write_bytes(b'b'); self.assertNotEqual(first,gate.snapshot())
                p.write_bytes(b'a')
                original_mode = p.stat().st_mode
                try:
                    # Windows chmod exposes readonly, not POSIX execute-bit changes.
                    p.chmod(original_mode & ~0o222)
                    self.assertNotEqual(first,gate.snapshot())
                finally:
                    p.chmod(original_mode)
                self.assertEqual(first,gate.snapshot())
                (root/'extra').write_bytes(b'x'); self.assertNotEqual(set(first),set(gate.snapshot()))

    def test_source_fence_detects_mutation(self):
        with tempfile.TemporaryDirectory() as root:
            root=pathlib.Path(root); p=root/'a';p.write_bytes(b'a')
            with mock.patch.object(gate,'source_root',root):
                frozen=gate.snapshot()
                with mock.patch.object(gate,'frozen',frozen):
                    gate.source_fence(); p.write_bytes(b'b')
                    with self.assertRaises(AssertionError): gate.source_fence()

    def test_exact_test_results_reject_skip_failure_or_missing(self):
        names=['one','two']
        good='running 2 tests\ntest one ... ok\ntest two ... ok\n\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n'
        gate.runner.result(good,names)
        for bad in [good.replace('two ... ok','two ... ignored'),good.replace('2 passed','1 passed'),good.replace('0 filtered','1 filtered'),good.replace('two ... ok','wrong ... ok')]:
            with self.assertRaises(AssertionError): gate.runner.result(bad,names)

    def test_required_sources_include_runner_and_gpu_checker(self):
        names=set(gate.FEATURE_PATHS+gate.INFRA_PATHS)
        for package in ('orr_model','orr_render'):
            names.update([f'crates/{package}/Cargo.toml',f'crates/{package}/src/lib.rs'])
        gate.require_sources(dict.fromkeys(names))
        for name in ('tools/static_model_extract_gate.py','tools/static_model_assemble_gpu_check.py',*gate.FEATURE_PATHS):
            with self.assertRaises(AssertionError): gate.require_sources(dict.fromkeys(names-{name}))

    def test_producer_and_final_fence_are_mandatory(self):
        source=(ROOT/'tools/static_model_assemble_gate.py').read_text(); ast.parse(source)
        self.assertIn("runner.fence()",source)
        self.assertIn("source_fence()",source)
        self.assertIn("--message-format=json",source)
        self.assertIn("expected=2",source)
        self.assertIn("'--', '-D', 'warnings'",source)
        self.assertIn("check_coverage()",source)
        self.assertNotIn("'--skip'",source)

if __name__=='__main__':
    suite=unittest.defaultTestLoader.loadTestsFromTestCase(Fixtures)
    result=unittest.TextTestRunner(verbosity=2).run(suite)
    if not result.wasSuccessful() or result.testsRun != 6 or result.skipped:
        raise SystemExit(1)
    print('STATIC_ASSEMBLE_GATE_FIXTURES: 6 passed; 0 failed; 0 skipped')
