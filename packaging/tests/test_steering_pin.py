"""The pinned Claude adapter against the verified native ACP v2 steering list."""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location('steering_pin', Path(__file__).parents[1] / 'steering_pin.py')
pin = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pin)
PACKAGE = '@agentclientprotocol/claude-agent-acp'
UPDATE = {'pkg': 'runtime', 'branch': 'pins/runtime-0123456789abcdef',
          'pins': {'claude': '0.120.1', 'codex': '2.16.1'}, 'npm_before': '2026-12-26T00:00:00Z'}


class SteeringPin(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.manifest = self.root / 'manifest.json'
        self.verified = self.root / 'native-steering.json'
        self.write_manifest('0.119.2')
        self.write_verified(['0.115.1', '0.119.2'])

    def write_manifest(self, version, package=PACKAGE, text=None):
        body = text if text is not None else json.dumps({'schema': 1, 'adapters': {
            'claude': {'package': package, 'version': version, 'platforms': {}},
            'codex': {'package': '@agentclientprotocol/codex-acp', 'version': '2.16.1'}}})
        self.manifest.write_text(body)

    def write_verified(self, versions, package=PACKAGE, text=None):
        self.verified.write_text(text if text is not None else json.dumps(
            {'schema': 1, 'package': package, 'versions': versions}))

    def run_script(self, *args, env=None):
        return subprocess.run([sys.executable, '-I', str(Path(pin.__file__)), '--manifest', str(self.manifest),
                               '--verified', str(self.verified), *args],
                              capture_output=True, text=True, env=dict(os.environ, **(env or {})))

    def test_pinned_version_on_the_list_passes(self):
        self.assertTrue(pin.assess(self.manifest, self.verified)['verified'])
        result = self.run_script('check')
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn('0.119.2 has a verified', result.stdout)
        self.assertNotIn('::error', result.stdout)

    def test_pinned_version_off_the_list_fails_with_an_annotation_naming_the_consequence_and_the_fix(self):
        self.write_manifest('0.120.1')
        result = self.run_script('check')
        self.assertEqual(result.returncode, 1)
        line, = result.stdout.splitlines()
        self.assertTrue(line.startswith('::error file=crates/hennery-host/manifest.json,title='), line)
        for text in ('0.120.1', '0.115.1, 0.119.2', 'fall back to ACP v1', 'acp_v2_feature_gap',
                     'steering_acceptance.py', 'add 0.120.1 to crates/hennery-host/native-steering.json'):
            self.assertIn(text, line)

    def test_another_package_name_is_not_verified_even_with_a_listed_version(self):
        self.write_manifest('0.119.2', package='@agentclientprotocol/claude-agent-acp-fork')
        verdict = pin.assess(self.manifest, self.verified)
        self.assertFalse(verdict['verified'])
        result = self.run_script('check')
        self.assertEqual(result.returncode, 1)
        self.assertIn('not the package the verified native steering list names', result.stdout)

    def test_corrupted_inputs_fail_closed_without_a_verdict(self):
        cases = [('manifest', lambda: self.write_manifest(None, text='{not json')),
                 ('manifest', lambda: self.write_manifest(None, text='[]')),
                 ('manifest', lambda: self.write_manifest(None, text='{"adapters": {"codex": {}}}')),
                 ('manifest', lambda: self.write_manifest(None, text=json.dumps(
                     {'adapters': {'claude': {'package': PACKAGE, 'version': 7}}}))),
                 ('verified', lambda: self.write_verified(None, text='{"package": "x"}')),
                 ('verified', lambda: self.write_verified([])),
                 ('verified', lambda: self.write_verified(['0.119.2', 3])),
                 ('verified', lambda: self.write_verified(None, text='garbage')),
                 ('verified', lambda: self.verified.unlink())]
        for name, corrupt in cases:
            with self.subTest(name=name, case=cases.index((name, corrupt))):
                self.setUp()
                corrupt()
                with self.assertRaises(ValueError):
                    pin.assess(self.manifest, self.verified)
                result = self.run_script('check')
                self.assertEqual(result.returncode, 2)
                self.assertIn('::error title=Claude steering check could not run::', result.stderr)
                self.assertEqual(result.stdout, '')

    def test_listed_pin_opens_a_ready_pr_with_the_plain_description(self):
        output = self.root / 'body'
        result = self.run_script('pr-body', '--output', str(output), env={'PIN_UPDATE': json.dumps(UPDATE)})
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(result.stdout.strip(), 'draft=false')
        body = output.read_text()
        self.assertTrue(body.startswith('Update the managed runtime pins'), body)
        self.assertNotIn('Draft', body)
        self.assertIn('"claude": "0.120.1"', body)
        self.assertIn('"npm_before": "2026-12-26T00:00:00Z"', body)
        self.assertIn('“Pin bumps” checklist', body)

    def test_unlisted_pin_opens_a_draft_whose_description_starts_with_the_steering_steps(self):
        self.write_manifest('0.120.1')
        output = self.root / 'body'
        result = self.run_script('pr-body', '--output', str(output), '--pin-update', json.dumps(UPDATE))
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertEqual(result.stdout.strip(), 'draft=true')
        body = output.read_text()
        self.assertTrue(body.startswith('> **Draft: Claude adapter 0.120.1 is untested under ACP v2.**'), body)
        head, rest = body.split('\n\n', 1)
        self.assertIn('fall back to ACP v1', head)
        self.assertIn('1. run the steering check from `docs/runtime-acceptance.md`', head)
        self.assertIn('2. add `0.120.1` to `crates/hennery-host/native-steering.json` in this PR', head)
        self.assertIn('3. mark the PR ready for review.', head)
        self.assertTrue(rest.startswith('Update the managed runtime pins'), rest)

    def test_a_kinds_notice_comes_first_with_or_without_the_steering_notice(self):
        output, notice = self.root / 'body', self.root / 'notice.md'
        notice.write_text('> **Draft: the pinned adapters send ACP updates Hennery does not know.**\n> codex 2.18.0: `token_usage`.\n')
        result = self.run_script('pr-body', '--output', str(output), '--pin-update', json.dumps(UPDATE), '--notice', str(notice))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.strip(), 'draft=false')
        body = output.read_text()
        self.assertTrue(body.startswith('> **Draft: the pinned adapters send ACP updates'), body)
        kinds, rest = body.split('\n\n', 1)
        self.assertIn('`token_usage`', kinds)
        self.assertTrue(rest.startswith('Update the managed runtime pins'), rest)
        self.write_manifest('0.120.1')
        result = self.run_script('pr-body', '--output', str(output), '--pin-update', json.dumps(UPDATE), '--notice', str(notice))
        self.assertEqual(result.stdout.strip(), 'draft=true')
        kinds, steering, rest = output.read_text().split('\n\n', 2)
        self.assertIn('`token_usage`', kinds)
        self.assertTrue(steering.startswith('> **Draft: Claude adapter 0.120.1 is untested under ACP v2.**'), steering)
        self.assertTrue(rest.startswith('Update the managed runtime pins'), rest)
        for empty in ('', '\n'):
            notice.write_text(empty)
            self.run_script('pr-body', '--output', str(output), '--pin-update', json.dumps(UPDATE), '--notice', str(notice))
            self.assertTrue(output.read_text().startswith('> **Draft: Claude adapter 0.120.1'))
        notice.unlink()
        self.run_script('pr-body', '--output', str(output), '--pin-update', json.dumps(UPDATE), '--notice', str(notice))
        self.assertTrue(output.read_text().startswith('> **Draft: Claude adapter 0.120.1'))

    def test_pr_body_needs_a_complete_update_and_a_readable_manifest(self):
        output = self.root / 'body'
        for update in ('{', '[]', json.dumps({'pins': {}}), json.dumps({'npm_before': 'x'})):
            with self.subTest(update=update):
                result = self.run_script('pr-body', '--output', str(output), '--pin-update', update)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(result.stdout, '')
                self.assertFalse(output.exists())
        self.write_manifest(None, text='{')
        result = self.run_script('pr-body', '--output', str(output), '--pin-update', json.dumps(UPDATE))
        self.assertEqual(result.returncode, 2)
        self.assertFalse(output.exists())

    def test_the_repository_pin_and_list_agree_with_the_host(self):
        # The same bytes the host compiles in: a drift here is the bug this guards.
        root = Path(pin.__file__).resolve().parents[1]
        verdict = pin.assess(root / pin.MANIFEST, root / pin.VERIFIED)
        self.assertTrue(verdict['verified'], verdict)
        source = (root / 'crates/hennery-host/src/acp_driver.rs').read_text()
        self.assertIn('include_str!("../native-steering.json")', source)
        self.assertNotIn('"0.115.0" | ', source)


if __name__ == '__main__':
    unittest.main()
