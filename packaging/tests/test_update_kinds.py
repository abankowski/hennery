"""The pinned adapters' ACP update kinds against the list Hennery knows."""
import base64
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location('update_kinds', Path(__file__).parents[1] / 'update_kinds.py')
kinds = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(kinds)
ROOT = Path(__file__).resolve().parents[2]
CLAUDE = '@agentclientprotocol/claude-agent-acp'
CODEX = '@agentclientprotocol/codex-acp'

# The shapes the adapters use, side by side with the ones that are not sending.
CLAUDE_SOURCE = '''
export function tokenUsageUpdate({ model, usage }) {
    return { sessionUpdate: "token_usage", model, usage };
}
const update = {
    sessionUpdate: role === "assistant" ? "agent_message_chunk" : "user_message_chunk",
    content: { type: "text", text },
};
if (update.sessionUpdate !== "tool_call" && update.sessionUpdate === "plan_removed") { }
switch (kind) { case "compaction_update": break; }
const client = { sessionUpdate: async (notification) => this.emit([notification]) };
const { sessionUpdate: _tag, ...rest } = update;
emptyMessage(kind) { return { ...message, sessionUpdate: kind }; }
const quoted = { "sessionUpdate": 'notice', severity: "warning" };
const multiline = {
    sessionUpdate: isNarration(chunk)
        ? "agent_thought_chunk"
        : "agent_message_chunk",
};
'''
CODEX_SOURCE = '''
var zSessionUpdate = union([
  object({ sessionUpdate: literal("usage_update") }),
  object({ sessionUpdate: literal("prompt_suggestions_update") }),
  excludeKnownTags(object({ sessionUpdate: string2() }), "sessionUpdate", ["usage_update"]),
]);
await this.publishUpdate({ sessionUpdate: "token_usage", usage }, sessionId);
return { sessionUpdate: "plan", entries };
'''


def tarball(files, compress=True):
    """An npm tarball in memory: `files` maps `package/...` names to text."""
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode='w:gz' if compress else 'w') as tar:
        for name, text in files.items():
            data = text.encode()
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return buffer.getvalue()


def corrupted_gzip(offset, source=CODEX_SOURCE * 200):
    """A gzip stream damaged inside its deflate data: zlib, not the tar reader, notices."""
    data = bytearray(tarball({'package/dist/index.js': source}))
    for i in range(offset, offset + 8):
        data[i] ^= 0x55
    return bytes(data)


def sri(data):
    return 'sha512-' + base64.b64encode(hashlib.sha512(data).digest()).decode()


class ScanText(unittest.TestCase):
    def test_property_sites_count_and_comparisons_schema_and_methods_do_not(self):
        scan = kinds.scan_text(CLAUDE_SOURCE, 'a.js')
        self.assertEqual(set(scan.kinds), {
            'token_usage', 'agent_message_chunk', 'user_message_chunk', 'notice', 'agent_thought_chunk'})
        # The conditional's condition literal is a comparison, not a kind.
        self.assertNotIn('assistant', scan.kinds)
        self.assertEqual(scan.kinds['agent_message_chunk'], 2)
        self.assertEqual(scan.schema_sites, 0)
        # `sessionUpdate: kind` cannot be resolved as text; the destructuring and the method are not sites.
        self.assertEqual(len(scan.unresolved), 1)
        self.assertIn('a.js:13: sessionUpdate: kind', scan.unresolved[0])

    def test_bundled_schema_literals_are_skipped_but_sending_sites_count(self):
        scan = kinds.scan_text(CODEX_SOURCE)
        self.assertEqual(set(scan.kinds), {'token_usage', 'plan'})
        self.assertEqual(scan.schema_sites, 2)
        self.assertEqual(len(scan.unresolved), 1)  # `string2()`

    def test_a_kind_that_is_not_a_wire_name_is_an_unresolved_site_not_a_kind(self):
        scan = kinds.scan_text('x = { sessionUpdate: `${prefix}_update` }; y = { sessionUpdate: "not a kind" };')
        self.assertEqual(scan.kinds, {})
        self.assertEqual(len(scan.unresolved), 2)


class ScanTarball(unittest.TestCase):
    def test_reads_every_source_file_and_nothing_else(self):
        data = tarball({'package/dist/a.js': CLAUDE_SOURCE, 'package/dist/v2/b.mjs': CODEX_SOURCE,
                        'package/dist/a.d.ts': 'sessionUpdate: "from_a_type";', 'package/dist/a.js.map': '{"sessionUpdate": "from_a_map"}',
                        'package/README.md': 'sessionUpdate: "from_the_readme"'})
        scan = kinds.scan_tarball(data, 10_000)
        self.assertEqual(scan.files, 2)
        self.assertEqual(set(scan.kinds), {
            'token_usage', 'agent_message_chunk', 'user_message_chunk', 'notice', 'agent_thought_chunk', 'plan'})

    def test_zero_kinds_is_an_error_not_a_pass(self):
        data = tarball({'package/dist/index.js': 'console.log("nothing here")'})
        with self.assertRaisesRegex(ValueError, 'no sessionUpdate kinds'):
            kinds.finish(kinds.scan_tarball(data, 10_000), 'x 1.0.0')
        with self.assertRaisesRegex(ValueError, 'no source files'):
            kinds.finish(kinds.scan_tarball(tarball({'package/README.md': 'x'}), 10_000), 'x 1.0.0')

    def test_a_broken_or_oversized_package_fails_closed(self):
        with self.assertRaisesRegex(ValueError, 'not a readable npm tarball'):
            kinds.scan_tarball(b'\x1f\x8b garbage', 10_000)
        for offset in (10, 20, 40, 100):
            with self.subTest(offset=offset), self.assertRaisesRegex(ValueError, 'not a readable npm tarball'):
                kinds.scan_tarball(corrupted_gzip(offset), 10_000)
        with self.assertRaisesRegex(ValueError, 'not a readable npm tarball'):
            kinds.scan_tarball(tarball({'package/dist/index.js': CODEX_SOURCE}, compress=False), 10_000)
        big = tarball({'package/dist/index.js': CODEX_SOURCE * 50})
        with self.assertRaisesRegex(ValueError, 'larger than its pinned unpacked size'):
            kinds.scan_tarball(big, -kinds.SIZE_ALLOWANCE)


class Pins(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.packages = self.root / 'packages'
        self.packages.mkdir()
        self.manifest = self.root / 'manifest.json'
        self.known = self.root / 'update-kinds.json'
        self.write_known(['agent_message_chunk', 'user_message_chunk', 'notice', 'agent_thought_chunk', 'plan'])
        self.write_manifest()

    def pin(self, agent, package, version, data):
        name = package.rsplit('/', 1)[-1]
        (self.packages / f'{name}-{version}.tgz').write_bytes(data)
        file = {'path': f'node_modules/{package}', 'url': f'https://registry.npmjs.org/{package}/-/{name}-{version}.tgz',
                'integrity': sri(data), 'archive_size': len(data), 'unpacked_size': 10_000}
        return agent, {'package': package, 'version': version, 'platforms': {
            'linux-x64': [file, {'path': 'node_modules/other', 'url': 'u', 'integrity': 'i', 'archive_size': 1, 'unpacked_size': 1}],
            'darwin-arm64': [file]}}

    def write_manifest(self, claude=None, codex=None, text=None):
        if text is None:
            claude = claude or tarball({'package/dist/a.js': CLAUDE_SOURCE.replace('"token_usage"', '"plan"')})
            codex = codex or tarball({'package/dist/index.js': CODEX_SOURCE.replace('"token_usage"', '"plan"')})
            adapters = dict([self.pin('claude', CLAUDE, '0.119.2', claude), self.pin('codex', CODEX, '2.16.1', codex)])
            text = json.dumps({'schema': 1, 'adapters': adapters})
        self.manifest.write_text(text)

    def write_known(self, names, text=None):
        self.known.write_text(text if text is not None else json.dumps({'schema': 1, 'kinds': {
            name: {'status': 'handled', 'sample': {}} for name in names}}))

    def run_script(self, *args, env=None):
        return subprocess.run([sys.executable, '-I', str(Path(kinds.__file__)), '--manifest', str(self.manifest),
                               '--known', str(self.known), '--packages', str(self.packages), *args],
                              capture_output=True, text=True, env=dict(os.environ, **(env or {})))

    def test_every_kind_known_passes_and_names_what_it_read(self):
        result = self.run_script('check')
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn('::error', result.stdout)
        self.assertIn(f'claude: {CLAUDE} 0.119.2 can send 5 kinds (1 source files, 0 schema sites skipped, 1 computed sites unresolved)', result.stdout)
        self.assertIn(f'codex: {CODEX} 2.16.1 can send 1 kinds', result.stdout)

    def test_a_new_kind_fails_with_an_annotation_naming_adapter_version_kind_consequence_and_fix(self):
        self.write_manifest(codex=tarball({'package/dist/index.js': CODEX_SOURCE}))
        result = self.run_script('check')
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        errors = [line for line in result.stdout.splitlines() if line.startswith('::error')]
        self.assertEqual(len(errors), 1)
        line, = errors
        self.assertTrue(line.startswith('::error file=crates/hennery-view/update-kinds.json,title='), line)
        for text in (f'{CODEX} 2.16.1 can send sessionUpdate token_usage', 'Unsupported update (acp_update/token_usage)',
                     'teach the fold', 'crates/hennery-view/update-kinds.json with a status and reason',
                     'python3 -I packaging/update_kinds.py check'):
            self.assertIn(text, line)
        self.assertNotIn('\n', line)

    def test_both_adapters_can_fail_at_once_and_each_annotation_lists_its_kinds(self):
        self.write_manifest(claude=tarball({'package/dist/a.js': CLAUDE_SOURCE + 'z = { sessionUpdate: "brand_new" };'}),
                            codex=tarball({'package/dist/index.js': CODEX_SOURCE}))
        result = self.run_script('check')
        self.assertEqual(result.returncode, 1)
        errors = [line for line in result.stdout.splitlines() if line.startswith('::error')]
        self.assertEqual(len(errors), 2)
        self.assertIn(f'{CLAUDE} 0.119.2 can send sessionUpdate brand_new, token_usage', errors[0])
        self.assertIn(f'{CODEX} 2.16.1 can send sessionUpdate token_usage', errors[1])

    def test_zero_kinds_a_wrong_digest_a_wrong_size_or_a_missing_package_cannot_pass(self):
        cases = {
            'zero kinds': lambda: self.write_manifest(codex=tarball({'package/dist/index.js': 'nothing'})),
            'corrupted gzip': lambda: self.write_manifest(codex=corrupted_gzip(40)),
            'digest': lambda: (self.packages / 'codex-acp-2.16.1.tgz').write_bytes(
                tarball({'package/dist/index.js': CODEX_SOURCE + '\n'})),
            'missing': lambda: (self.packages / 'codex-acp-2.16.1.tgz').unlink(),
            'not a tarball': lambda: self.manifest.write_text(self.manifest.read_text().replace(
                '"archive_size": %d' % len(tarball({'package/dist/index.js': CODEX_SOURCE.replace('"token_usage"', '"plan"')})), '"archive_size": 3')),
        }
        for name, corrupt in cases.items():
            with self.subTest(name=name):
                self.setUp()
                corrupt()
                result = self.run_script('check')
                self.assertEqual(result.returncode, 2, name + result.stdout + result.stderr)
                self.assertEqual(result.stdout, '')
                self.assertIn('::error title=ACP update kinds check could not run::', result.stderr)
                self.assertNotIn('Traceback', result.stderr)

    def test_corrupted_manifest_or_list_fail_closed(self):
        cases = [('manifest', lambda: self.write_manifest(text='{')),
                 ('manifest', lambda: self.write_manifest(text='{"adapters": {}}')),
                 ('manifest', lambda: self.write_manifest(text=json.dumps({'adapters': {'claude': {'package': CLAUDE, 'version': '1', 'platforms': {}}}}))),
                 ('list', lambda: self.write_known(None, text='[]')),
                 ('list', lambda: self.write_known(None, text='{"schema": 1, "kinds": {}}')),
                 ('list', lambda: self.write_known(None, text=json.dumps({'schema': 1, 'kinds': {'plan': {'status': 'maybe'}}}))),
                 ('list', lambda: self.write_known(None, text=json.dumps({'schema': 1, 'kinds': {'bad name!': {'status': 'handled'}}}))),
                 ('list', lambda: self.known.unlink())]
        for name, corrupt in cases:
            with self.subTest(name=name, case=cases.index((name, corrupt))):
                self.setUp()
                corrupt()
                result = self.run_script('check')
                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
                self.assertIn('could not run', result.stderr)

    def test_scan_writes_the_bots_report_and_a_failed_scan_leaves_none_without_failing(self):
        report = self.root / 'report.json'
        result = self.run_script('scan', '--report', str(report))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        data = json.loads(report.read_text())
        self.assertEqual(data, {'schema': 1, 'adapters': {
            'claude': {'package': CLAUDE, 'version': '0.119.2',
                       'kinds': ['agent_message_chunk', 'agent_thought_chunk', 'notice', 'plan', 'user_message_chunk']},
            'codex': {'package': CODEX, 'version': '2.16.1', 'kinds': ['plan']}}})
        for broken in (tarball({'package/dist/index.js': 'nothing'}), corrupted_gzip(40)):
            report.unlink(missing_ok=True)
            self.write_manifest(codex=broken)
            result = self.run_script('scan', '--report', str(report))
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertFalse(report.exists())
            self.assertIn('::warning title=ACP update kinds scan failed::', result.stdout)
            self.assertNotIn('Traceback', result.stderr)

    def test_scan_of_one_package_lists_its_kinds(self):
        path = self.packages / 'codex-acp-2.16.1.tgz'
        result = self.run_script('scan', '--package', str(path))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, 'plan 2\n')
        self.assertIn('# 1 kinds, 1 source files, 2 schema sites skipped, 1 computed sites unresolved', result.stderr)

    def notice(self, report):
        output = self.root / 'notice.md'
        path = self.root / 'validated.json'
        if report is not None:
            path.write_text(report if isinstance(report, str) else json.dumps(report))
        result = self.run_script('pr-notice', '--report', str(path), '--output', str(output))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout.strip(), output.read_text()

    def pinned_report(self, claude=('plan', 'notice'), codex=('plan',)):
        return {'schema': 1, 'adapters': {
            'claude': {'package': CLAUDE, 'version': '0.119.2', 'kinds': list(claude)},
            'codex': {'package': CODEX, 'version': '2.16.1', 'kinds': list(codex)}}}

    def test_pr_notice_is_empty_and_ready_when_every_kind_is_known(self):
        draft, text = self.notice(self.pinned_report())
        self.assertEqual((draft, text), ('draft=false', ''))

    def test_pr_notice_drafts_on_unknown_kinds_of_either_adapter_and_names_them(self):
        draft, text = self.notice(self.pinned_report(('plan', 'token_usage'), ('plan', 'token_usage', 'brand_new')))
        self.assertEqual(draft, 'draft=true')
        self.assertTrue(text.startswith('> **Draft: the pinned adapters send ACP updates Hennery does not know.**\n'), text)
        self.assertIn('claude 0.119.2: `token_usage`; codex 2.16.1: `brand_new`, `token_usage`.', text)
        self.assertIn('"Unsupported update (acp_update/brand_new)", "Unsupported update (acp_update/token_usage)"', text)
        self.assertIn('1. teach the fold the kind, or list it in `crates/hennery-view/update-kinds.json`', text)
        self.assertIn('2. run `python3 -I packaging/update_kinds.py check` on this branch', text)
        self.assertTrue(text.endswith('3. mark the PR ready for review.\n'), text)

    def test_pr_notice_drafts_when_the_report_is_missing_or_unusable(self):
        def report(**changes):
            data = self.pinned_report()
            for name, change in changes.items():
                if change is None:
                    del data['adapters'][name]
                else:
                    data['adapters'][name].update(change)
            return json.dumps(data)
        other = report()
        unusable = {
            'missing': None, 'not json': '{', 'a list': '[]', 'no adapters': json.dumps({'schema': 1}),
            'adapters a list': json.dumps({'adapters': []}),
            'hostile kind': report(claude={'kinds': ['token_usage\n::error ::x', 'plan']}),
            'hostile version': report(claude={'version': '`1`'}),
            'hostile adapter name': other.replace('"codex"', '"Codex [x](y)"'),
            # `$` alone would let a trailing newline through: every name is matched whole.
            'kind with a newline': report(claude={'kinds': ['plan\n']}),
            'version with a newline': report(claude={'version': '0.119.2\n'}),
            'package with a newline': report(claude={'package': CLAUDE + '\n'}),
            # The report must describe this bump: the copied manifest's adapters, packages and versions.
            'missing adapter': report(codex=None),
            'extra adapter': other.replace('"codex"', '"codex", "grok": {"package": "x", "version": "1", "kinds": ["plan"]}, "codex2"'),
            'other version': report(codex={'version': '2.18.0'}),
            'other package': report(claude={'package': CLAUDE + '-fork'}),
            'no package': report(claude={'package': None}),
        }
        for name, report in unusable.items():
            with self.subTest(name=name):
                draft, text = self.notice(report)
                self.assertEqual(draft, 'draft=true')
                self.assertTrue(text.startswith('> **Draft: the ACP update kinds of the pinned adapters could not be checked.**'), text)
                self.assertIn('3. mark the PR ready for review.', text)
                self.assertNotIn('::error', text)
                self.assertNotIn('[x](y)', text)
                self.assertNotIn('grok', text)

    def test_pr_notice_needs_a_readable_list_and_manifest(self):
        self.write_known(None, text='{')
        path = self.root / 'validated.json'
        path.write_text(json.dumps(self.pinned_report()))
        result = self.run_script('pr-notice', '--report', str(path), '--output', str(self.root / 'out'))
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, '')
        self.assertFalse((self.root / 'out').exists())
        self.write_known(['plan', 'notice'])
        self.write_manifest(text='{')
        result = self.run_script('pr-notice', '--report', str(path), '--output', str(self.root / 'out'))
        self.assertEqual(result.returncode, 2)
        self.assertFalse((self.root / 'out').exists())


class Repository(unittest.TestCase):
    def test_the_list_the_fold_tests_is_the_list_the_check_reads(self):
        known = kinds.known_kinds(ROOT / kinds.KNOWN)
        self.assertGreater(len(known), 20)
        for name in ('tool_call', 'agent_message_chunk', 'plan_update'):
            self.assertEqual(known[name], 'handled')
        for name in ('cursor_update', 'usage_update', 'state_update'):
            self.assertEqual(known[name], 'silent')
        self.assertIn('include_str!("../update-kinds.json")', (ROOT / 'crates/hennery-view/tests/update_kinds.rs').read_text())
        pins = kinds.pinned_packages(kinds.load(ROOT / kinds.MANIFEST, 'manifest'))
        self.assertEqual(set(pins), {'claude', 'codex'})
        for pin in pins.values():
            self.assertTrue(pin['url'].startswith('https://registry.npmjs.org/@agentclientprotocol/'), pin['url'])
            self.assertTrue(pin['integrity'].startswith('sha512-'))


if __name__ == '__main__':
    unittest.main()
