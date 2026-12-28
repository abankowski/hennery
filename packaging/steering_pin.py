#!/usr/bin/env python3
"""Is the pinned Claude adapter on the verified native ACP v2 steering list?

The Claude adapter does not advertise `_meta.steering` under ACP v2, so the
host recognises its native steering by exact package name and version
(`native_claude` in `crates/hennery-host/src/acp_driver.rs`), read from
`crates/hennery-host/native-steering.json`. A pin outside that list drops
managed Claude sessions to ACP v1 (strict v2 fails with `acp_v2_feature_gap`).

`check` runs first in the pins workflow and locally. `pr-body` runs in the
pin-bump bot's trusted checkout, after `copy_pin_update.py`, and decides
between a draft and a ready PR. Nothing here edits the list: an operator adds
a version after running `packaging/steering_acceptance.py`.
"""
import argparse
import json
import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = Path('crates/hennery-host/manifest.json')
VERIFIED = Path('crates/hennery-host/native-steering.json')
ACCEPTANCE = 'docs/runtime-acceptance.md'
ADAPTER = 'claude'


def load(path, description):
    try:
        data = json.loads(Path(path).read_bytes())
    except (OSError, ValueError) as error:
        raise ValueError(f'{description} is unreadable ({path}): {error}') from None
    if not isinstance(data, dict):
        raise ValueError(f'{description} is not a JSON object ({path})')
    return data


def pinned(manifest):
    adapter = manifest.get('adapters', {}).get(ADAPTER) if isinstance(manifest.get('adapters'), dict) else None
    package, version = (adapter or {}).get('package'), (adapter or {}).get('version')
    if not (isinstance(package, str) and package and isinstance(version, str) and version):
        raise ValueError(f'manifest has no {ADAPTER} adapter package and version')
    return package, version


def verified(data):
    package, versions = data.get('package'), data.get('versions')
    if not (isinstance(package, str) and package and isinstance(versions, list) and versions
            and all(isinstance(v, str) and v for v in versions)):
        raise ValueError('verified steering list needs a package and a non-empty list of version strings')
    return package, versions


def assess(manifest_path, verified_path):
    """The pinned identity and whether the verified list names it exactly."""
    package, version = pinned(load(manifest_path, 'manifest'))
    known_package, versions = verified(load(verified_path, 'verified steering list'))
    return {'package': package, 'version': version, 'known_package': known_package,
            'versions': versions, 'verified': package == known_package and version in versions}


def consequence(verdict):
    identity = f'{verdict["package"]} {verdict["version"]}'
    if verdict['package'] != verdict['known_package']:
        cause = f'{identity} is not the package the verified native steering list names ({verdict["known_package"]})'
    else:
        cause = f'{identity} is not on the verified native ACP v2 steering list ({", ".join(verdict["versions"])})'
    return (f'{cause}. Managed Claude sessions would fall back to ACP v1 and strict v2 would fail with'
            f' acp_v2_feature_gap.')


def steps(verdict):
    return [f'run the steering check from `{ACCEPTANCE}` (`packaging/steering_acceptance.py run`) against this release',
            f'add `{verdict["version"]}` to `{VERIFIED.as_posix()}` in this PR',
            'mark the PR ready for review']


def annotation(verdict):
    todo = '; '.join(steps(verdict)[:2]).replace('`', '')
    return (f'::error file={MANIFEST.as_posix()},title=Claude adapter without verified ACP v2 steering::'
            f'{consequence(verdict)} To fix: {todo}.')


def pr_body(update, verdict, notice=''):
    """The pin-bump PR description. Draft notices first: `notice` (the update kinds,
    from `update_kinds.py pr-notice`), then steering when it is unverified."""
    parts = []
    if notice.strip():
        parts.append(notice.rstrip('\n') + '\n')
    if not verdict['verified']:
        parts.append(f'> **Draft: Claude adapter {verdict["version"]} is untested under ACP v2.**\n'
                     f'> {consequence(verdict)} Before marking this PR ready:\n'
                     + ''.join(f'> {i}. {step};\n' for i, step in enumerate(steps(verdict), 1)).rstrip(';\n') + '.\n')
    parts.append('Update the managed runtime pins and regenerate the adapter locks and manifest.\n')
    parts.append(json.dumps(update['pins'], indent=2) + '\n' + json.dumps({'npm_before': update['npm_before']}, indent=2) + '\n')
    parts.append("CLI/SDK versions are pinned explicitly, so this may override the adapter's declared dependency range."
                 ' These are compatibility candidates, pending live acceptance.\n')
    parts.append('Before merging, run the `packaging/README.md` “Pin bumps” checklist, including all delegation matrix'
                 ' rows and lifecycle scenarios, and re-read the bundled Codex source and deletion contract. The'
                 ' generated `codex_app_server.codex_version` is a candidate version, not evidence that its contract'
                 ' has been verified.\n')
    return '\n'.join(parts)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--manifest', type=Path, default=ROOT / MANIFEST)
    parser.add_argument('--verified', type=Path, default=ROOT / VERIFIED)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('check', help='exit 1 with a GitHub annotation when the pin is not on the list')
    pr = commands.add_parser('pr-body', help='write the pin-bump PR description; print draft=true|false')
    pr.add_argument('--output', type=Path, required=True)
    pr.add_argument('--pin-update', default=None, help='the pins-watch update JSON (default: $PIN_UPDATE)')
    pr.add_argument('--notice', type=Path, default=None,
                    help='a notice to put first (update_kinds.py pr-notice); an empty or missing file adds nothing')
    args = parser.parse_args(argv)
    try:
        verdict = assess(args.manifest, args.verified)
        if args.command == 'check':
            if not verdict['verified']:
                print(annotation(verdict))
                return 1
            print(f'{verdict["package"]} {verdict["version"]} has a verified native ACP v2 steering strategy')
            return 0
        raw = os.environ['PIN_UPDATE'] if args.pin_update is None else args.pin_update
        update = json.loads(raw)
        if not isinstance(update, dict) or 'pins' not in update or not isinstance(update.get('npm_before'), str):
            raise ValueError('pin update needs pins and npm_before')
        notice = args.notice.read_text() if args.notice is not None and args.notice.is_file() else ''
        args.output.write_text(pr_body(update, verdict, notice))
        print(f'draft={str(not verdict["verified"]).lower()}')
        return 0
    except (KeyError, ValueError) as error:
        # stderr: `pr-body`'s stdout is appended to $GITHUB_OUTPUT.
        print(f'::error title=Claude steering check could not run::{error}', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
