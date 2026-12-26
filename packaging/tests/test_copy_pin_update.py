"""The privileged publisher treats generated artifacts as untrusted data."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location('copy_pin_update', Path(__file__).parents[1] / 'copy_pin_update.py')
copy = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(copy)


class CopyPinUpdate(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.artifact, self.checkout = self.root / 'artifact', self.root / 'checkout'
        for relative in copy.FILES:
            for root, data in [(self.artifact, b'new pin data'), (self.checkout, b'old pin data')]:
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)

    def test_extra_git_metadata_and_executables_never_enter_checkout(self):
        for relative in ['.git/config', '.git/hooks/pre-commit', 'packaging/copy_pin_update.py']:
            path = self.artifact / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('hostile artifact content')
        copy.copy_update(self.artifact, self.checkout)
        for relative in copy.FILES:
            self.assertEqual((self.checkout / relative).read_bytes(), b'new pin data')
        self.assertFalse((self.checkout / '.git').exists())
        self.assertFalse((self.checkout / 'packaging').exists())

    def assert_checkout_unchanged(self):
        for relative in copy.FILES:
            self.assertEqual((self.checkout / relative).read_bytes(), b'old pin data')

    def test_missing_final_file_refuses_before_any_write(self):
        (self.artifact / copy.FILES[-1]).unlink()
        with self.assertRaises(FileNotFoundError):
            copy.copy_update(self.artifact, self.checkout)
        self.assert_checkout_unchanged()

    def test_source_symlink_cannot_read_outside_artifact(self):
        path = self.artifact / copy.FILES[-1]
        path.unlink()
        path.symlink_to(self.checkout / copy.FILES[0])
        with self.assertRaises(ValueError):
            copy.copy_update(self.artifact, self.checkout)
        self.assert_checkout_unchanged()

    def test_destination_symlink_cannot_write_outside_checkout(self):
        outside = self.root / 'outside'
        outside.write_bytes(b'preserve')
        path = self.checkout / copy.FILES[-1]
        path.unlink()
        path.symlink_to(outside)
        with self.assertRaises(ValueError):
            copy.copy_update(self.artifact, self.checkout)
        self.assertEqual(outside.read_bytes(), b'preserve')
        self.assertEqual((self.checkout / copy.FILES[0]).read_bytes(), b'old pin data')

    def test_oversized_data_is_refused_before_any_write(self):
        with (self.artifact / copy.FILES[-1]).open('wb') as stream:
            stream.truncate(copy.MAX_FILE_BYTES + 1)
        with self.assertRaises(ValueError):
            copy.copy_update(self.artifact, self.checkout)
        self.assert_checkout_unchanged()


class CopyReport(unittest.TestCase):
    """The update-kinds report is bounded data; anything else is dropped, never copied."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.artifact = self.root / 'artifact'
        self.artifact.mkdir()
        self.destination = self.root / 'validated.json'
        for relative in copy.FILES:
            for root in (self.artifact, self.root / 'checkout'):
                path = root / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b'pin data')

    def report(self, **adapters):
        return {'schema': 1, 'adapters': adapters or {
            'claude': {'package': '@agentclientprotocol/claude-agent-acp', 'version': '0.120.1',
                       'kinds': ['token_usage', 'tool_call', 'tool_call']},
            'codex': {'package': '@agentclientprotocol/codex-acp', 'version': '2.18.0', 'kinds': ['plan']}}}

    def write(self, data):
        (self.artifact / copy.REPORT).write_text(data if isinstance(data, str) else json.dumps(data))

    def test_an_acceptable_report_is_reserialised_from_its_accepted_fields_only(self):
        report = self.report()
        report['extra'] = 'ignored'
        report['adapters']['claude']['note'] = '`injected`'
        self.write(report)
        self.assertTrue(copy.copy_report(self.artifact, self.destination))
        self.assertEqual(json.loads(self.destination.read_text()), {'schema': 1, 'adapters': {
            'claude': {'package': '@agentclientprotocol/claude-agent-acp', 'version': '0.120.1',
                       'kinds': ['token_usage', 'tool_call']},
            'codex': {'package': '@agentclientprotocol/codex-acp', 'version': '2.18.0', 'kinds': ['plan']}}})

    def test_hostile_names_too_many_kinds_or_oversized_reports_are_dropped(self):
        hostile = ['token_usage\n::error ::injected', '`token_usage`', 'token usage', '$(id)', '', 'a' * 65, '1kind', '*']
        cases = {f'kind {kind!r}': {'claude': {'package': 'x', 'version': '1', 'kinds': [kind]}} for kind in hostile}
        cases['kind not a string'] = {'claude': {'package': 'x', 'version': '1', 'kinds': [1]}}
        cases['too many kinds'] = {'claude': {'package': 'x', 'version': '1', 'kinds': [f'k{i}' for i in range(copy.MAX_KINDS + 1)]}}
        cases['no kinds'] = {'claude': {'package': 'x', 'version': '1', 'kinds': []}}
        cases['version'] = {'claude': {'package': 'x', 'version': '1.0 [link](x)', 'kinds': ['a']}}
        # `$` alone would let a trailing newline through: every name is matched whole.
        cases['kind with a newline'] = {'claude': {'package': 'x', 'version': '1', 'kinds': ['token_usage\n']}}
        cases['version with a newline'] = {'claude': {'package': 'x', 'version': '1.0.0\n', 'kinds': ['a']}}
        cases['package with a newline'] = {'claude': {'package': 'x\n', 'version': '1', 'kinds': ['a']}}
        cases['adapter with a newline'] = {'claude\n': {'package': 'x', 'version': '1', 'kinds': ['a']}}
        cases['package'] = {'claude': {'package': '@scope/Name with spaces', 'version': '1', 'kinds': ['a']}}
        cases['adapter name'] = {'Claude::x': {'package': 'x', 'version': '1', 'kinds': ['a']}}
        cases['too many adapters'] = {f'a{i}': {'package': 'x', 'version': '1', 'kinds': ['a']} for i in range(copy.MAX_ADAPTERS + 1)}
        for name, adapters in cases.items():
            with self.subTest(name=name):
                self.write(self.report(**adapters))
                self.assertFalse(copy.copy_report(self.artifact, self.destination))
                self.assertFalse(self.destination.exists())
        for name, text in {'not json': '{', 'a list': '[]', 'no schema': json.dumps({'adapters': {}}),
                           'oversized': json.dumps(self.report()) + ' ' * copy.MAX_REPORT_BYTES}.items():
            with self.subTest(name=name):
                self.write(text)
                self.assertFalse(copy.copy_report(self.artifact, self.destination))
                self.assertFalse(self.destination.exists())

    def test_a_missing_report_or_a_symlink_is_dropped_without_an_error(self):
        self.assertFalse(copy.copy_report(self.artifact, self.destination))
        outside = self.root / 'outside.json'
        outside.write_text(json.dumps(self.report()))
        (self.artifact / copy.REPORT).symlink_to(outside)
        self.assertFalse(copy.copy_report(self.artifact, self.destination))
        self.assertFalse(self.destination.exists())

    def test_the_command_line_copies_pins_first_and_the_report_only_when_asked(self):
        checkout = self.root / 'checkout'
        self.write(self.report())
        script = Path(copy.__file__)
        run = subprocess.run([sys.executable, '-I', str(script), str(self.artifact), str(checkout)], check=True,
                             capture_output=True, text=True)
        self.assertEqual(run.stdout, '')
        self.assertFalse(self.destination.exists())
        run = subprocess.run([sys.executable, '-I', str(script), str(self.artifact), str(checkout), str(self.destination)],
                             check=True, capture_output=True, text=True)
        self.assertTrue(self.destination.exists())
        (self.artifact / copy.REPORT).write_text('{')
        run = subprocess.run([sys.executable, '-I', str(script), str(self.artifact), str(checkout), str(self.root / 'second.json')],
                             check=True, capture_output=True, text=True)
        self.assertIn('update-kinds report not copied', run.stdout)
        self.assertFalse((self.root / 'second.json').exists())
