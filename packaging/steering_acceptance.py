#!/usr/bin/env python3
"""Operator-only, isolated Claude v2 wire qualification; never a deployment gate alone."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / 'crates/hennery-host/manifest.json'
PLAN = ['strict protocol 2 and exact managed identity', 'runtime-confirmed bypassPermissions',
        'streaming steering acknowledged before any idle; marker before idle',
        'cancel active generation and observe cancelled idle', 'idle prompt starts new generation',
        'manual permission defers acknowledgement until denied', 'explicit session close']


def require(value, message):
    if not value:
        raise ValueError(message)


def acknowledgement(message):
    require(isinstance(message.get('result', {}).get('messageId'), str), 'missing messageId acknowledgement')


def update(message):
    return message.get('params', {}).get('update', {})


def idle(message):
    return update(message).get('sessionUpdate') == 'state_update' and update(message).get('state') == 'idle'


def mode_confirmed(result, mode):
    require(any(x.get('id') == 'mode' and x.get('currentValue') == mode
                for x in result.get('configOptions', [])), 'selected mode was not confirmed')


class Wire:
    def __init__(self, process):
        self.process, self.queue, self.events, self.seq = process, queue.Queue(), [], 0
        def read():
            for line in process.stdout:
                try:
                    self.queue.put(json.loads(line))
                except ValueError:
                    self.queue.put({'invalid_json': True})
            self.queue.put({'eof': True})
        self.thread = threading.Thread(target=read, daemon=True)
        self.thread.start()

    def send(self, message):
        self.process.stdin.write(json.dumps(dict(jsonrpc='2.0', **message)) + '\n')
        self.process.stdin.flush()

    def request(self, method, params):
        self.seq += 1
        self.send(dict(id=self.seq, method=method, params=params))
        return self.seq

    def receive(self, timeout=120):
        m = self.queue.get(timeout=timeout)
        require(not m.get('eof') and not m.get('invalid_json'), 'adapter terminated or emitted invalid JSON')
        self.events.append(m)
        return m

    def wait(self, predicate, *, forbid_idle=False, timeout=120):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            m = self.receive(max(.01, deadline - time.monotonic()))
            require(not (forbid_idle and idle(m)), 'generation ended before steering proof')
            if predicate(m):
                return m
            require(not ('id' in m and 'method' in m), 'unexpected adapter request')
        raise ValueError('deadline exceeded')

    def reply(self, ident, **kw):
        return self.wait(lambda m: m.get('id') == ident and 'method' not in m, **kw)

    def call(self, method, params):
        m = self.reply(self.request(method, params))
        require('result' in m, 'adapter rejected ' + method)
        return m['result']


def managed_identity(manifest=MANIFEST):
    """The exact adapter the manifest pins: the identity this run qualifies."""
    claude = json.loads(Path(manifest).read_bytes())['adapters']['claude']
    require(isinstance(claude.get('package'), str) and isinstance(claude.get('version'), str), 'manifest pins no Claude adapter')
    return {'name': claude['package'], 'version': claude['version']}


def qualify(w, identity=None):
    identity = managed_identity() if identity is None else identity
    initialized = w.call('initialize', {'protocolVersion': 2,
        'info': {'name': 'hennery-steering-acceptance', 'version': '1'}, 'capabilities': {}})
    require(initialized.get('protocolVersion') == 2, 'strict v2 negotiation failed')
    require(all(initialized.get('info', {}).get(k) == v for k, v in identity.items()), 'unexpected adapter identity')
    require(not initialized.get('_meta', {}).get('steering', {}).get('supported'), 'expected native strategy')
    for mode in ('bypassPermissions', 'default'):
        sid = w.call('session/new', {'cwd': os.getcwd(), 'mcpServers': []})['sessionId']
        mode_confirmed(w.call('session/set_config_option', {'sessionId': sid, 'configId': 'mode', 'type': 'id', 'value': mode}), mode)
        def prompt(text):
            return w.request('session/prompt', {'sessionId': sid, 'prompt': [{'type': 'text', 'text': text}],
                             'idempotencyKey': 'acceptance-' + str(w.seq + 1)})
        def marker(text):
            accumulated = ''
            def seen(m):
                nonlocal accumulated
                u = update(m)
                if u.get('sessionUpdate') == 'agent_message_chunk':
                    accumulated += u.get('content', {}).get('text', '')
                return text in accumulated
            w.wait(seen, forbid_idle=True)
        if mode == 'bypassPermissions':
            acknowledgement(w.reply(prompt('Print integers 1 through 2000, one per line. No tools or abbreviation.')))
            w.wait(lambda m: update(m).get('sessionUpdate') == 'agent_message_chunk', forbid_idle=True)
            acknowledgement(w.reply(prompt('Immediately stop counting and reply exactly STEERING_ACCEPTED_731. No tools.'), forbid_idle=True))
            marker('STEERING_ACCEPTED_731')
            w.wait(idle)
            acknowledgement(w.reply(prompt('Print integers 1 through 2000, one per line. No tools or abbreviation.')))
            w.wait(lambda m: update(m).get('sessionUpdate') == 'agent_message_chunk', forbid_idle=True)
            w.send(dict(method='session/cancel', params={'sessionId': sid}))
            require(update(w.wait(idle)).get('stopReason') == 'cancelled', 'cancel did not produce cancelled idle')
            acknowledgement(w.reply(prompt('Reply exactly IDLE_ACCEPTED_932. No tools.')))
            marker('IDLE_ACCEPTED_932')
            w.wait(idle)
        else:
            acknowledgement(w.reply(prompt('Use Write to create permission-probe.txt containing probe. Do not use any other tool.')))
            permission = w.wait(lambda m: 'id' in m and m.get('method') == 'session/request_permission')
            ident = prompt('Reply exactly DEFERRED_ACCEPTED_843. No tools.')
            deadline = time.monotonic() + 2
            while time.monotonic() < deadline:
                try:
                    m = w.receive(max(.01, deadline - time.monotonic()))
                except queue.Empty:
                    break
                require(m.get('id') != ident or 'method' in m, 'steering acknowledged during open permission')
                require(not idle(m), 'unexpected idle during permission')
            w.send(dict(id=permission['id'], result={'outcome': {'outcome': 'cancelled'}}))
            acknowledgement(w.reply(ident))
            marker('DEFERRED_ACCEPTED_843')
            w.wait(idle)
            require(not Path('permission-probe.txt').exists(), 'denied write executed')
        w.call('session/close', {'sessionId': sid})
    return initialized


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('command', choices=['plan', 'run'])
    p.add_argument('--allow-real-agents', action='store_true')
    p.add_argument('--node', type=Path)
    p.add_argument('--adapter', type=Path)
    p.add_argument('--claude-auth', type=Path)
    p.add_argument('--output', type=Path)
    a = p.parse_args()
    if a.command == 'plan':
        print(json.dumps({'cases': PLAN, 'scope': 'adapter wire only; host actor tests and deployed canary still required'}, indent=2))
        return
    require(a.allow_real_agents and not os.environ.get('CI'), 'operator opt-in required; CI forbidden')
    require(all((a.node, a.adapter, a.claude_auth, a.output)), 'explicit node, adapter, auth and new output required')
    require(not subprocess.check_output(['git', 'status', '--porcelain'], cwd=ROOT).strip(), 'clean source required')
    source = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
    node, adapter, auth, output = (x.resolve() for x in (a.node, a.adapter, a.claude_auth, a.output))
    output.mkdir(mode=0o700)
    inputs = {name: hashlib.sha256((ROOT / name).read_bytes()).hexdigest() for name in
              ('crates/hennery-host/manifest.json', 'adapters/claude/package-lock.json', 'Cargo.lock', 'flake.lock')}
    identity = managed_identity()
    report = {'source': source, 'inputs': inputs, 'node_version': subprocess.check_output([str(node), '--version'], text=True).strip(),
              'outcome': 'running', 'cases': PLAN, 'adapter': identity,
              'adapter_sha256': hashlib.sha256(adapter.read_bytes()).hexdigest()}
    def save():
        (output / 'report.json').write_text(json.dumps(report, indent=2) + '\n')
        (output / 'report.json').chmod(0o600)
    save()
    try:
        with tempfile.TemporaryDirectory(prefix='hennery-steering-') as scratch:
            home = Path(scratch)
            (home / 'claude').mkdir(mode=0o700)
            shutil.copyfile(auth, home / 'claude/.credentials.json')
            (home / 'claude/.credentials.json').chmod(0o600)
            env = {'PATH': str(node.parent), 'HOME': scratch, 'CLAUDE_CONFIG_DIR': str(home / 'claude'),
                   'XDG_CONFIG_HOME': str(home / 'config'), 'XDG_DATA_HOME': str(home / 'data'),
                   'XDG_STATE_HOME': str(home / 'state'), 'XDG_CACHE_HOME': str(home / 'cache')}
            # Never retain raw provider output or wire payloads in the report.
            with tempfile.TemporaryFile() as err:
                process = subprocess.Popen([str(node), str(adapter)], env=env, cwd=scratch,
                    stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err, text=True, start_new_session=True)
                previous = Path.cwd()
                try:
                    os.chdir(scratch)
                    qualify(Wire(process), identity)
                finally:
                    os.chdir(previous)
                    from runtime_acceptance import terminate_owned_tree
                    terminate_owned_tree(process)
        require(subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip() == source, 'source changed')
        require(not subprocess.check_output(['git', 'status', '--porcelain'], cwd=ROOT).strip(), 'source became dirty')
        require(all(hashlib.sha256((ROOT / name).read_bytes()).hexdigest() == digest for name, digest in inputs.items()), 'inputs changed')
        report['outcome'] = 'success'
    except Exception:
        report['outcome'] = 'failed'
        raise
    finally:
        save()


if __name__ == '__main__':
    main()
