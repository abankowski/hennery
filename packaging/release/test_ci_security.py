"""Keep release qualification and fresh dependency checks runnable before tagging."""
from pathlib import Path
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[2]


class CiSecurity(unittest.TestCase):
    def test_pins_ci_does_not_start_real_agent_sessions(self):
        jobs = self.workflow('pins.yml')['jobs']
        commands = '\n'.join(step.get('run', '') for job in jobs.values() for step in job['steps'])
        self.assertNotIn('test-mcp-source-policy.mjs', commands)
        self.assertNotIn('runtime_acceptance.py run', commands)
        self.assertNotIn('--ignored', commands)

    def workflow(self, name):
        return yaml.safe_load((ROOT / '.github/workflows' / name).read_bytes())

    def test_pin_generation_has_no_persisted_or_exported_write_token(self):
        workflow = self.workflow('pins-watch.yml')
        job = workflow['jobs']['generate']
        self.assertEqual(job['permissions'], {'contents': 'read'})
        self.assertNotIn('GH_TOKEN', job.get('env', {}))
        self.assertNotIn('GITHUB_TOKEN', job.get('env', {}))
        for step in job['steps']:
            if step.get('uses', '').startswith('actions/checkout@'):
                self.assertIs(step.get('with', {}).get('persist-credentials'), False)
            if step.get('uses', '').startswith('cachix/install-nix-action@'):
                self.assertNotIn('github_access_token', step.get('with', {}))
            if 'hennery-pins' in step.get('run', ''):
                self.assertNotIn('GH_TOKEN', step.get('env', {}))
                self.assertNotIn('GITHUB_TOKEN', step.get('env', {}))
        publisher = workflow['jobs']['bump']
        self.assertEqual(set(publisher['needs']), {'check', 'generate'})
        self.assertEqual(publisher['strategy']['matrix'], job['strategy']['matrix'])
        upload, = [s for s in job['steps'] if s.get('uses', '').startswith('actions/upload-artifact@')]
        download, = [s for s in publisher['steps'] if s.get('uses', '').startswith('actions/download-artifact@')]
        self.assertEqual(upload['with']['name'], download['with']['name'])
        self.assertEqual(download['with']['path'], '${{ runner.temp }}/pin-update')
        self.assertEqual(set(upload['with']['path'].splitlines()), {
            'adapters/pins.toml', 'adapters/claude/package.json', 'adapters/claude/package-lock.json',
            'adapters/codex/package.json', 'adapters/codex/package-lock.json', 'crates/hennery-host/manifest.json',
            'update-kinds.json'})
        # The generator scans the packages it just pinned; the report is data for the publisher.
        scan, = [s for s in job['steps'] if 'update_kinds.py' in s.get('run', '')]
        self.assertEqual(scan['run'], 'python3 -I packaging/update_kinds.py scan --report update-kinds.json')
        self.assertLess(job['steps'].index(scan), job['steps'].index(upload))
        for step in publisher['steps']:
            if step.get('uses', '').startswith('actions/checkout@'):
                self.assertIs(step['with']['persist-credentials'], False)
            run = step.get('run', '')
            for executable in ['nix ', 'cargo ', 'npm ', 'node ']:
                self.assertNotIn(executable, run)
            if 'python' in run:
                # Only the checkout's own scripts, isolated, over the bounded copied data. The
                # publisher never downloads, unpacks or scans a package: it reads the bounded report.
                self.assertIn(run, {
                    'python3 -I packaging/copy_pin_update.py "$RUNNER_TEMP/pin-update" "$GITHUB_WORKSPACE" "$RUNNER_TEMP/update-kinds.json"',
                    'python3 -I packaging/update_kinds.py pr-notice --report "$RUNNER_TEMP/update-kinds.json" --output "$RUNNER_TEMP/kinds-notice" >> "$GITHUB_OUTPUT"',
                    'python3 -I packaging/steering_pin.py pr-body --output "$RUNNER_TEMP/pr-body" --notice "$RUNNER_TEMP/kinds-notice" >> "$GITHUB_OUTPUT"'})
                self.assertNotIn('GH_TOKEN', step.get('env', {}))
                self.assertNotIn(' scan', run)
                self.assertNotIn(' check', run)
            if 'git push ' in run or 'gh workflow run ' in run:
                self.assertEqual(step['env']['GH_TOKEN'], '${{ github.token }}')
        copy, kinds, decide, publish = [i for i, s in enumerate(publisher['steps'])
                                        if 'copy_pin_update' in s.get('run', '') or 'update_kinds' in s.get('run', '')
                                        or 'steering_pin' in s.get('run', '') or 'gh pr create' in s.get('run', '')]
        self.assertLess(copy, kinds)
        self.assertLess(kinds, decide)
        self.assertLess(decide, publish)
        self.assertEqual(publisher['steps'][kinds]['id'], 'kinds')
        self.assertEqual(publisher['steps'][decide]['id'], 'steering')
        self.assertEqual(publisher['steps'][publish]['env']['DRAFT'],
                         "${{ steps.steering.outputs.draft == 'true' || steps.kinds.outputs.draft == 'true' }}")
        self.assertIn('"${draft[@]}"', publisher['steps'][publish]['run'])

    def test_pins_ci_checks_the_claude_steering_list_before_any_toolchain(self):
        steps = self.workflow('pins.yml')['jobs']['pins']['steps']
        runs = [s.get('run', '') for s in steps]
        check, = [i for i, run in enumerate(runs) if 'steering_pin.py check' in run]
        self.assertEqual(runs[check], 'python3 -I packaging/steering_pin.py check')
        self.assertTrue(all(not s.get('uses') or s['uses'].startswith('actions/checkout@') for s in steps[:check]))
        self.assertTrue(all(not s.get('run') for s in steps[:check]))

    def test_pins_ci_checks_the_adapters_update_kinds_before_any_toolchain(self):
        steps = self.workflow('pins.yml')['jobs']['pins']['steps']
        runs = [s.get('run', '') for s in steps]
        check, = [i for i, run in enumerate(runs) if 'update_kinds.py' in run]
        self.assertEqual(runs[check], 'python3 -I packaging/update_kinds.py check')
        # Only the checkout and the steering check come before it: no toolchain, no npm.
        self.assertTrue(all(not s.get('uses') or s['uses'].startswith('actions/checkout@') for s in steps[:check]))
        self.assertEqual([run for run in runs[:check] if run], ['python3 -I packaging/steering_pin.py check'])

    def test_scheduled_audit_checks_both_managed_adapter_locks(self):
        workflow = self.workflow('nix.yml')
        steps = workflow['jobs']['audit']['steps']
        audits = [step for step in steps
                  if 'packaging/audit-adapters.sh' in step.get('run', '')]
        self.assertEqual(len(audits), 1)
        self.assertEqual(audits[0]['run'],
                         'nix develop -c sh packaging/audit-adapters.sh')
        self.assertNotIn('if', audits[0])
        self.assertFalse(audits[0].get('continue-on-error', False))
        self.assertEqual(workflow['permissions'], {'contents': 'read'})

    def test_audits_run_on_lock_changes_and_schedule_without_publication_authority(self):
        data = self.workflow('nix.yml')
        trigger = data.get('on', data.get(True))
        self.assertTrue(trigger['schedule'][0]['cron'])
        self.assertEqual(data['permissions'], {'contents': 'read'})
        ci = self.workflow('ci.yml')['jobs']['checks']
        audit_steps = [s for s in ci['steps'] if 'Fresh ' in s.get('name', '')]
        self.assertEqual({s['if'] for s in audit_steps}, {
            "steps.paths.outputs.audit_rust == 'true'", "steps.paths.outputs.audit_web == 'true'"})
        jobs = {'audit': data['jobs']['audit'], 'checks': ci}
        commands = '\n'.join(s.get('run', '') for j in jobs.values() for s in j['steps'])
        self.assertIn('mktemp -d', commands)
        self.assertIn('cargo-audit audit --file Cargo.lock --db "$audit_db"', commands)
        self.assertNotIn('--no-fetch', commands)
        self.assertNotIn('--stale', commands)
        self.assertNotIn('--ignore', commands)
        self.assertIn('python3 packaging/audit_web.py', commands)
        self.assertNotIn('--offline', commands)
        self.assertNotIn('continue-on-error', str(data))
        for job in jobs.values():
            self.assertGreater(job['timeout-minutes'], 0)
            self.assertNotIn('environment', job)
            for step in job['steps']:
                if step.get('uses', '').startswith('actions/checkout@'):
                    self.assertIs(step['with']['persist-credentials'], False)
