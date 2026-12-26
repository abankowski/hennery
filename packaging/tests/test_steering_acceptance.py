import importlib.util
import io
import json
from pathlib import Path
import queue
import tempfile
import unittest

spec = importlib.util.spec_from_file_location('steering', Path(__file__).parents[1] / 'steering_acceptance.py')
s = importlib.util.module_from_spec(spec)
spec.loader.exec_module(s)


def state(reason='end_turn'):
    return {'params': {'update': {'sessionUpdate': 'state_update', 'state': 'idle', 'stopReason': reason}}}


def chunk(text):
    return {'params': {'update': {'sessionUpdate': 'agent_message_chunk', 'content': {'text': text}}}}


class Process:
    def __init__(self, messages):
        self.stdout = [json.dumps(x) + '\n' for x in messages]
        self.stdin = io.StringIO()


class Contract(unittest.TestCase):
    def test_ack_requires_message_id(self):
        s.acknowledgement({'result': {'messageId': 'm'}})
        for value in ({}, {'result': {}}, {'error': {}}, {'result': {'outcome': 'injected'}}):
            with self.assertRaises(ValueError):
                s.acknowledgement(value)

    def test_mode_requires_runtime_confirmation(self):
        s.mode_confirmed({'configOptions': [{'id': 'mode', 'currentValue': 'bypassPermissions'}]}, 'bypassPermissions')
        for value in ({}, {'configOptions': [{'id': 'mode', 'currentValue': 'default'}]}):
            with self.assertRaises(ValueError):
                s.mode_confirmed(value, 'bypassPermissions')

    def test_idle_cannot_qualify_active_steering(self):
        w = s.Wire(Process([state(), {'id': 1, 'result': {'messageId': 'm'}}]))
        with self.assertRaisesRegex(ValueError, 'generation ended'):
            w.reply(1, forbid_idle=True)

    def test_marker_after_idle_is_rejected(self):
        w = s.Wire(Process([state(), chunk('marker')]))
        with self.assertRaises(ValueError):
            w.wait(lambda m: s.update(m).get('content', {}).get('text') == 'marker', forbid_idle=True)

    def test_unexpected_permission_fails_closed(self):
        w = s.Wire(Process([{'id': 8, 'method': 'session/request_permission'}]))
        with self.assertRaisesRegex(ValueError, 'unexpected adapter request'):
            w.reply(1)

    def test_eof_does_not_pass(self):
        with self.assertRaises(ValueError):
            s.Wire(Process([])).reply(1)

    def test_request_has_native_method_and_stable_key(self):
        process = Process([])
        w = s.Wire(process)
        w.request('session/prompt', {'idempotencyKey': 'same'})
        message = json.loads(process.stdin.getvalue())
        self.assertEqual(message['method'], 'session/prompt')
        self.assertEqual(message['params']['idempotencyKey'], 'same')

    def test_complete_plan_and_cancel_semantics(self):
        self.assertEqual(len(s.PLAN), 7)
        self.assertTrue(s.idle(state('cancelled')))
        self.assertFalse(s.idle(chunk('idle')))

    def test_qualify_full_flow_and_failure_probes(self):
        class Fixture:
            def __init__(self, fault=None):
                self.seq, self.prompts, self.events = 0, 0, []
                self.fault = fault
            def call(self, method, params):
                if method == 'initialize':
                    return {'protocolVersion': 1 if self.fault == 'v1' else 2,
                            'info': {'name': '@agentclientprotocol/claude-agent-acp',
                                     'version': '0.0.0' if self.fault == 'identity' else '0.115.1'}}
                if method == 'session/new':
                    return {'sessionId': 's'}
                if method == 'session/set_config_option':
                    return {'configOptions': [{'id': 'mode', 'currentValue': params['value']}]}
                return {}
            def request(self, method, params):
                self.seq += 1
                self.prompts += 1
                return self.seq
            def reply(self, ident, **kw):
                return {'result': {} if self.fault == 'ack' else {'messageId': str(ident)}}
            def send(self, message):
                pass
            def receive(self, timeout):
                raise queue.Empty()
            def wait(self, predicate, **kw):
                candidates = [chunk('STEERING_ACCEPTED_731 IDLE_ACCEPTED_932 DEFERRED_ACCEPTED_843'),
                              state('end_turn' if self.fault == 'cancel' else 'cancelled'),
                              {'id': 90, 'method': 'session/request_permission'}]
                return next(m for m in candidates if predicate(m))
        identity = {'name': '@agentclientprotocol/claude-agent-acp', 'version': '0.115.1'}
        s.qualify(Fixture(), identity)
        for fault in ('v1', 'ack', 'cancel', 'identity'):
            with self.subTest(fault=fault), self.assertRaises(ValueError):
                s.qualify(Fixture(fault), identity)

    def test_qualified_identity_is_the_manifest_pin_not_a_constant(self):
        pinned = json.loads((Path(s.__file__).resolve().parents[1] / 'crates/hennery-host/manifest.json').read_bytes())
        claude = pinned['adapters']['claude']
        self.assertEqual(s.managed_identity(), {'name': claude['package'], 'version': claude['version']})
        with tempfile.TemporaryDirectory() as tmp:
            manifest = Path(tmp) / 'manifest.json'
            manifest.write_text(json.dumps({'adapters': {'claude': {
                'package': '@agentclientprotocol/claude-agent-acp', 'version': '0.120.1'}}}))
            self.assertEqual(s.managed_identity(manifest)['version'], '0.120.1')
            manifest.write_text(json.dumps({'adapters': {'claude': {'package': 'x'}}}))
            with self.assertRaisesRegex(ValueError, 'pins no Claude adapter'):
                s.managed_identity(manifest)
        self.assertNotIn("'0.115.1'", Path(s.__file__).read_text())

    def test_cli_plan_and_real_execution_gate(self):
        import os
        import subprocess
        import sys
        script = str(Path(s.__file__).resolve())
        plan = subprocess.run([sys.executable, script, 'plan'], capture_output=True, text=True)
        self.assertEqual(plan.returncode, 0)
        self.assertEqual(json.loads(plan.stdout)['cases'], s.PLAN)
        denied = subprocess.run([sys.executable, script, 'run', '--allow-real-agents'],
                                env=dict(os.environ, CI='true'), capture_output=True, text=True)
        self.assertNotEqual(denied.returncode, 0)
        self.assertIn('CI forbidden', denied.stderr)
