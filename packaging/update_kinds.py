#!/usr/bin/env python3
"""Which ACP `sessionUpdate` kinds can the pinned adapters send, and does Hennery know them all?

A pin bump can bring an update kind the fold has never seen; it shows up at the
user's as "Unsupported update". This reads the pinned adapter packages (the
adapter only, never the bundled CLI) as text and lists every kind they can send,
then compares the list with `crates/hennery-view/update-kinds.json`, the one list
of kinds Hennery handles, silences on purpose, or knows and leaves unhandled.

The adapters send a kind as an object property, `sessionUpdate: "tool_call"`; a
conditional expression counts every literal in its result branches. Codex is one bundled file
that also carries the protocol's schema (`sessionUpdate: literal("...")`) and
comparisons (`=== "..."`, `case "...":`): schema and comparisons are not sending
and do not count. A property whose value is computed (`sessionUpdate: kind`) is
reported as an unresolved site; nothing from a package is ever executed.

`check` runs in the pins workflow before any toolchain, on the packages the
manifest pins, each downloaded and checked against its pinned size and digest,
kept in memory only. `scan` writes the kinds for the pin-bump bot's untrusted
job; `copy_pin_update.py` bounds that report and `pr-notice`, in the trusted job,
holds it to the copied manifest's adapters and versions and turns it into the
draft decision. Zero kinds in a package is an error, never a
pass. The check sees new kinds, not fields that vanished or changed meaning.
"""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import sys
import tarfile
import urllib.request
import zlib

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = Path('crates/hennery-host/manifest.json')
KNOWN = Path('crates/hennery-view/update-kinds.json')
STATUSES = ('handled', 'silent', 'unhandled')
KIND_NAME = re.compile(r'^[A-Za-z_][A-Za-z0-9_]{0,63}$')
SOURCE_SUFFIXES = ('.js', '.mjs', '.cjs')
# Bounds on what is read from a package: the manifest's `unpacked_size` plus
# slack for the tar's own accounting; one file; the number of members.
SIZE_ALLOWANCE = 8 * 1024 * 1024
MAX_FILE_BYTES = 32 * 1024 * 1024
MAX_MEMBERS = 50_000
TIMEOUT_SECONDS = 120

# A `sessionUpdate` property being defined (plain or quoted key), not a member
# read (`update.sessionUpdate`) and not a TypeScript-like `::`.
PROPERTY = re.compile(r'''(?<![\w$.])(?:sessionUpdate|"sessionUpdate"|'sessionUpdate')\s*:(?!:)\s*''')
DESTRUCTURING = re.compile(r'\b(?:const|let|var)\s*\{[^{}]*$')
STRING = re.compile(r'''"((?:\\.|[^"\\\n])*)"|'((?:\\.|[^'\\\n])*)'|`((?:\\.|[^`\\$])*)`''')
SCHEMA = re.compile(r'\bliteral\s*\(')
CONTINUES = ('?', ':', '||', '&&', '??', '.')


class Scan:
    """What one package's text says about the kinds it sends."""

    def __init__(self):
        self.kinds = {}
        self.unresolved = []
        self.schema_sites = 0
        self.files = 0

    def add(self, other):
        for kind, count in other.kinds.items():
            self.kinds[kind] = self.kinds.get(kind, 0) + count
        self.unresolved.extend(other.unresolved)
        self.schema_sites += other.schema_sites
        self.files += other.files


def expression_end(text, start):
    """Where the value expression starting at `start` ends: a `,`, `}`, `)`, `]`
    or `;` at depth zero, or a line end the next line does not continue."""
    depth = 0
    at = start
    while at < len(text):
        char = text[at]
        if char in '"\'`':
            match = STRING.match(text, at)
            if not match:
                return at
            at = match.end()
            continue
        if char in '([{':
            depth += 1
        elif char in ')]}':
            if depth == 0:
                return at
            depth -= 1
        elif depth == 0 and char in ',;':
            return at
        elif depth == 0 and char == '\n':
            rest = text[at:].lstrip()
            if not rest.startswith(CONTINUES):
                return at
        at += 1
    return at


def branches(expression):
    """A conditional's result branches: its condition is a comparison, not a kind sent."""
    depth = 0
    at = 0
    while at < len(expression):
        char = expression[at]
        if char in '"\'`':
            match = STRING.match(expression, at)
            if not match:
                break
            at = match.end()
            continue
        if char in '([{':
            depth += 1
        elif char in ')]}':
            depth -= 1
        elif char == '?' and depth == 0 and expression[at + 1:at + 2] not in ('?', '.'):
            return expression[at + 1:]
        at += 1
    return expression


def scan_text(text, name='<text>'):
    """The kinds one source file can send, by the property sites it defines."""
    scan = Scan()
    scan.files = 1
    for match in PROPERTY.finditer(text):
        start = match.end()
        expression = text[start:expression_end(text, start)].strip()
        line = text.count('\n', 0, match.start()) + 1
        if '=>' in expression or expression.startswith(('function', 'async ')):
            continue  # a `sessionUpdate(...)` method of a client object, not a kind
        if DESTRUCTURING.search(text[max(0, match.start() - 120):match.start()]):
            continue  # `const { sessionUpdate: _tag, ...rest } = update`
        if SCHEMA.search(expression):
            scan.schema_sites += 1
            continue
        literals = [next(group for group in found.groups() if group is not None)
                    for found in STRING.finditer(branches(expression))]
        kinds = [literal for literal in literals if KIND_NAME.fullmatch(literal)]
        if not kinds:
            scan.unresolved.append(f'{name}:{line}: sessionUpdate: {expression[:60]}')
            continue
        for kind in kinds:
            scan.kinds[kind] = scan.kinds.get(kind, 0) + 1
    return scan


def is_source(name):
    return name.endswith(SOURCE_SUFFIXES) and not name.endswith('.d.ts')


def scan_tarball(data, unpacked_size):
    """Every source file of an npm tarball held in memory; nothing is written or run."""
    scan = Scan()
    budget = unpacked_size + SIZE_ALLOWANCE
    members = 0
    try:
        with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz') as tar:
            for member in tar:
                members += 1
                if members > MAX_MEMBERS:
                    raise ValueError(f'more than {MAX_MEMBERS} members')
                if not member.isfile():
                    continue
                if member.size > MAX_FILE_BYTES:
                    raise ValueError(f'{member.name} is larger than {MAX_FILE_BYTES} bytes')
                budget -= member.size
                if budget < 0:
                    raise ValueError('the package is larger than its pinned unpacked size')
                if not is_source(member.name):
                    continue
                stream = tar.extractfile(member)
                if stream is None:
                    continue
                scan.add(scan_text(stream.read(member.size).decode('utf-8', errors='replace'), member.name))
    except (tarfile.TarError, EOFError, OSError, zlib.error) as error:
        raise ValueError(f'not a readable npm tarball: {error}') from None
    return scan


def scan_directory(root):
    """An unpacked package on disk, for a local look; symlinks are not followed."""
    scan = Scan()
    for path in sorted(root.rglob('*')):
        if path.is_symlink() or not path.is_file() or not is_source(path.name):
            continue
        if path.stat().st_size > MAX_FILE_BYTES:
            raise ValueError(f'{path} is larger than {MAX_FILE_BYTES} bytes')
        scan.add(scan_text(path.read_text(encoding='utf-8', errors='replace'), str(path.relative_to(root))))
    return scan


def finish(scan, description):
    if scan.files == 0:
        raise ValueError(f'{description}: no source files')
    if not scan.kinds:
        raise ValueError(f'{description}: no sessionUpdate kinds found; the scanner no longer matches this package')
    return scan


def load(path, description):
    try:
        data = json.loads(Path(path).read_bytes())
    except (OSError, ValueError) as error:
        raise ValueError(f'{description} is unreadable ({path}): {error}') from None
    if not isinstance(data, dict):
        raise ValueError(f'{description} is not a JSON object ({path})')
    return data


def known_kinds(path):
    """The list's kinds by status; the list itself is checked by the fold's test."""
    data = load(path, 'known update kinds list')
    kinds = data.get('kinds')
    if data.get('schema') != 1 or not isinstance(kinds, dict) or not kinds:
        raise ValueError(f'known update kinds list needs schema 1 and a non-empty `kinds` object ({path})')
    result = {}
    for kind, entry in kinds.items():
        status = entry.get('status') if isinstance(entry, dict) else None
        if not KIND_NAME.fullmatch(kind) or status not in STATUSES:
            raise ValueError(f'known update kinds list: {kind!r} needs a status in {STATUSES}')
        result[kind] = status
    return result


def pinned_packages(manifest):
    """Each adapter's own package: name, version and the manifest's file entry for its tarball."""
    adapters = manifest.get('adapters')
    if not isinstance(adapters, dict) or not adapters:
        raise ValueError('manifest has no adapters')
    result = {}
    for name, adapter in adapters.items():
        package, version = adapter.get('package'), adapter.get('version')
        if not (isinstance(package, str) and package and isinstance(version, str) and version):
            raise ValueError(f'manifest adapter {name!r} has no package and version')
        files = [file for files in adapter.get('platforms', {}).values() if isinstance(files, list)
                 for file in files if isinstance(file, dict) and file.get('path') == f'node_modules/{package}']
        if not files:
            raise ValueError(f'manifest pins no tarball for {package} {version}')
        file = files[0]
        for other in files[1:]:
            if other != file:
                raise ValueError(f'{package} is pinned differently per platform')
        if not (isinstance(file.get('url'), str) and isinstance(file.get('integrity'), str)
                and isinstance(file.get('archive_size'), int) and isinstance(file.get('unpacked_size'), int)):
            raise ValueError(f'manifest entry for {package} lacks url, integrity or sizes')
        result[name] = {'package': package, 'version': version, 'url': file['url'], 'integrity': file['integrity'],
                        'archive_size': file['archive_size'], 'unpacked_size': file['unpacked_size']}
    return result


def verified(data, pin):
    if len(data) != pin['archive_size']:
        raise ValueError(f'{pin["url"]}: {len(data)} bytes, the manifest says {pin["archive_size"]}')
    algorithm, _, digest = pin['integrity'].partition('-')
    if algorithm != 'sha512':
        raise ValueError(f'{pin["url"]}: integrity is not sha512')
    import base64
    if base64.b64encode(hashlib.sha512(data).digest()).decode() != digest:
        raise ValueError(f'{pin["url"]} does not match its pinned integrity')
    return data


def download(url, limit):
    request = urllib.request.Request(url, headers={'User-Agent': 'hennery-pins-update-kinds'})
    try:
        with urllib.request.urlopen(request, timeout=TIMEOUT_SECONDS) as response:
            return response.read(limit + 1)
    except OSError as error:
        raise ValueError(f'{url}: download failed: {error}') from None


def local_fetcher(directory):
    """Tarballs already on disk, named as their URL's last path segment (tests, offline use)."""
    def fetch(url, limit):
        path = directory / url.rsplit('/', 1)[-1]
        try:
            with path.open('rb') as stream:
                return stream.read(limit + 1)
        except OSError as error:
            raise ValueError(f'{url}: no local copy ({error})') from None
    return fetch


def scan_pins(pins, fetch):
    """Each adapter's scan, from its pinned tarball."""
    result = {}
    for name, pin in pins.items():
        data = verified(fetch(pin['url'], pin['archive_size']), pin)
        result[name] = finish(scan_tarball(data, pin['unpacked_size']), f'{pin["package"]} {pin["version"]}')
    return result


def assess(scans, pins, known):
    """Per adapter: the kinds it can send and those the list does not name."""
    return {name: {'package': pins[name]['package'], 'version': pins[name]['version'],
                   'kinds': sorted(scan.kinds), 'unknown': sorted(k for k in scan.kinds if k not in known),
                   'unresolved': len(scan.unresolved), 'schema_sites': scan.schema_sites, 'files': scan.files}
            for name, scan in scans.items()}


def consequence(kinds):
    shown = ', '.join(f'"Unsupported update (acp_update/{kind})"' for kind in kinds)
    return f'A user of this pin sees {shown} in the transcript.'


def fix():
    return (f'teach the fold (crates/hennery-view/src/fold.rs) the kind, or list it in {KNOWN.as_posix()} with a status'
            f' and reason; then run python3 -I packaging/update_kinds.py check')


def annotation(verdict):
    kinds = ', '.join(verdict['unknown'])
    return (f'::error file={KNOWN.as_posix()},title=ACP update kind Hennery does not know::'
            f'{verdict["package"]} {verdict["version"]} can send sessionUpdate {kinds}, which neither the fold nor'
            f' {KNOWN.as_posix()} knows. {consequence(verdict["unknown"])} To fix: {fix()}.')


def summary(name, verdict):
    return (f'{name}: {verdict["package"]} {verdict["version"]} can send {len(verdict["kinds"])} kinds'
            f' ({verdict["files"]} source files, {verdict["schema_sites"]} schema sites skipped,'
            f' {verdict["unresolved"]} computed sites unresolved)')


def report(verdicts):
    """What the pin-bump bot's untrusted job hands over: the kinds, nothing else."""
    return {'schema': 1, 'adapters': {name: {'package': v['package'], 'version': v['version'], 'kinds': v['kinds']}
                                      for name, v in verdicts.items()}}


def usable_report(data, pins):
    """The bounded report `copy_pin_update.py` wrote, or None. It must describe exactly
    the adapters, packages and versions the copied manifest pins: a report of another
    set says nothing about this bump. Names outside the closed character set make the
    whole report unusable: nothing from it is quoted."""
    adapters = data.get('adapters') if isinstance(data, dict) else None
    if not isinstance(adapters, dict) or set(adapters) != set(pins):
        return None
    for name, adapter in adapters.items():
        if not (re.fullmatch(r'[a-z][a-z0-9_-]{0,31}', name) and isinstance(adapter, dict)):
            return None
        kinds, version, package = adapter.get('kinds'), adapter.get('version'), adapter.get('package')
        if not (isinstance(version, str) and re.fullmatch(r'[0-9A-Za-z.+-]{1,64}', version)):
            return None
        if (package, version) != (pins[name]['package'], pins[name]['version']):
            return None
        if not (isinstance(kinds, list) and kinds and all(isinstance(k, str) and KIND_NAME.fullmatch(k) for k in kinds)):
            return None
    return data


def notice(report_data, known):
    """The draft notice for a pin-bump PR, or '' when every kind is known; `None` report means unavailable."""
    steps = [f'teach the fold the kind, or list it in `{KNOWN.as_posix()}` with a status and reason',
             'run `python3 -I packaging/update_kinds.py check` on this branch',
             'mark the PR ready for review']
    if report_data is None:
        head = ('> **Draft: the ACP update kinds of the pinned adapters could not be checked.**\n'
                '> The scan of the pinned packages produced no usable report, so a new `sessionUpdate` kind would'
                ' reach users as "Unsupported update". Before marking this PR ready:\n')
    else:
        unknown = {name: sorted(k for k in adapter['kinds'] if k not in known)
                   for name, adapter in report_data['adapters'].items()}
        unknown = {name: kinds for name, kinds in unknown.items() if kinds}
        if not unknown:
            return ''
        listed = '; '.join(f'{name} {report_data["adapters"][name]["version"]}: '
                           + ', '.join(f'`{kind}`' for kind in kinds) for name, kinds in unknown.items())
        shown = ', '.join(f'"Unsupported update (acp_update/{kind})"'
                          for kind in sorted({kind for kinds in unknown.values() for kind in kinds}))
        head = (f'> **Draft: the pinned adapters send ACP updates Hennery does not know.**\n'
                f'> {listed}. Users would see {shown} in the transcript. Before marking this PR ready:\n')
    return head + ''.join(f'> {i}. {step};\n' for i, step in enumerate(steps, 1)).rstrip(';\n') + '.\n'


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--manifest', type=Path, default=ROOT / MANIFEST)
    parser.add_argument('--known', type=Path, default=ROOT / KNOWN)
    parser.add_argument('--packages', type=Path, default=None,
                        help='a directory holding the pinned tarballs by file name, instead of downloading them')
    parser.add_argument('--verbose', action='store_true', help='list every kind and unresolved site')
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('check', help='exit 1 with a GitHub annotation when a pinned adapter can send an unknown kind')
    scan = commands.add_parser('scan', help='list the kinds a package or the pinned packages can send')
    scan.add_argument('--package', type=Path, default=None, help='a .tgz or an unpacked package directory')
    scan.add_argument('--report', type=Path, default=None,
                      help='write the pinned adapters\' kinds as JSON for the pin-bump bot; never fails the job')
    pr = commands.add_parser('pr-notice', help='the pin-bump draft notice from a bounded report; print draft=true|false')
    pr.add_argument('--report', type=Path, required=True, help='the report copy_pin_update.py validated (may be missing)')
    pr.add_argument('--output', type=Path, required=True)
    args = parser.parse_args(argv)
    fetch = local_fetcher(args.packages) if args.packages else download
    try:
        if args.command == 'pr-notice':
            known = known_kinds(args.known)
            pins = pinned_packages(load(args.manifest, 'manifest'))
            data = None
            if args.report.is_file():
                try:
                    data = json.loads(args.report.read_bytes())
                except ValueError:
                    data = None
            text = notice(usable_report(data, pins), known)
            args.output.write_text(text)
            print(f'draft={str(bool(text)).lower()}')
            return 0
        if args.command == 'scan' and args.package is not None:
            path = args.package
            if path.is_dir():
                result = finish(scan_directory(path), str(path))
            else:
                result = finish(scan_tarball(path.read_bytes(), MAX_FILE_BYTES * 4), str(path))
            for kind in sorted(result.kinds):
                print(f'{kind} {result.kinds[kind]}')
            print(f'# {len(result.kinds)} kinds, {result.files} source files, {result.schema_sites} schema sites skipped,'
                  f' {len(result.unresolved)} computed sites unresolved', file=sys.stderr)
            for site in result.unresolved:
                print(f'# unresolved {site}', file=sys.stderr)
            return 0
        pins = pinned_packages(load(args.manifest, 'manifest'))
        known = known_kinds(args.known)
        if args.command == 'scan':
            try:
                verdicts = assess(scan_pins(pins, fetch), pins, known)
            except ValueError as error:
                if args.report is None:
                    raise
                # The bot's untrusted job: no report means a draft, decided downstream.
                print(f'::warning title=ACP update kinds scan failed::{error}')
                return 0
            if args.report is not None:
                args.report.write_text(json.dumps(report(verdicts), indent=1) + '\n')
            for name, verdict in verdicts.items():
                print(summary(name, verdict))
                if args.verbose:
                    print('  ' + ', '.join(verdict['kinds']))
            return 0
        scans = scan_pins(pins, fetch)
        verdicts = assess(scans, pins, known)
        failed = False
        for name, verdict in verdicts.items():
            if verdict['unknown']:
                print(annotation(verdict))
                failed = True
            print(summary(name, verdict))
            if args.verbose:
                print('  kinds: ' + ', '.join(verdict['kinds']))
                for site in scans[name].unresolved:
                    print(f'  unresolved {site}')
        sent = {kind for verdict in verdicts.values() for kind in verdict['kinds']}
        idle = sorted(kind for kind in known if kind not in sent)
        if idle:
            print(f'listed but sent by no pinned adapter: {", ".join(idle)}')
        return 1 if failed else 0
    except (KeyError, ValueError, OSError) as error:
        # stderr: `pr-notice`'s stdout is appended to $GITHUB_OUTPUT.
        print(f'::error title=ACP update kinds check could not run::{error}', file=sys.stderr)
        return 2


if __name__ == '__main__':
    sys.exit(main())
