"""Copy only bounded pin data from an untrusted artifact into a trusted checkout.

The pin files are copied whole, after every one of them has been read and
checked. The update-kinds report (`packaging/update_kinds.py scan --report`)
is data about the packages, re-serialised from the fields this module accepts:
adapter names, package names, versions and `sessionUpdate` kind names from a
closed character set, few and short, so nothing from the untrusted job can
carry markdown, a workflow command or a shell word into the trusted job. A
missing or unacceptable report is dropped, never an error: the pin-bump PR
then becomes a draft that says the kinds could not be checked.
"""
import json
from pathlib import Path
import re
import stat
import sys

FILES = (
    'adapters/pins.toml',
    'adapters/claude/package.json',
    'adapters/claude/package-lock.json',
    'adapters/codex/package.json',
    'adapters/codex/package-lock.json',
    'crates/hennery-host/manifest.json',
)
MAX_FILE_BYTES = 16 * 1024 * 1024

REPORT = 'update-kinds.json'
MAX_REPORT_BYTES = 64 * 1024
MAX_ADAPTERS = 8
MAX_KINDS = 128
ADAPTER_NAME = re.compile(r'^[a-z][a-z0-9_-]{0,31}$')
PACKAGE_NAME = re.compile(r'^(?:@[a-z0-9][a-z0-9._-]{0,99}/)?[a-z0-9][a-z0-9._-]{0,113}$')
VERSION = re.compile(r'^[0-9A-Za-z.+-]{1,64}$')
KIND_NAME = re.compile(r'^[A-Za-z_][A-Za-z0-9_]{0,63}$')


def regular_file(root, relative):
    path = root
    for part in Path(relative).parts:
        path = path / part
        if path.is_symlink():
            raise ValueError(f'symlink in pin data path: {relative}')
    if not path.resolve(strict=True).is_relative_to(root) or not stat.S_ISREG(path.stat().st_mode):
        raise ValueError(f'expected regular pin data: {relative}')
    return path


def copy_update(source, destination):
    if source.is_symlink() or destination.is_symlink():
        raise ValueError('pin data roots must not be symlinks')
    source, destination = source.resolve(strict=True), destination.resolve(strict=True)
    pending = []
    for relative in FILES:
        src, dst = regular_file(source, relative), regular_file(destination, relative)
        if src.stat().st_size > MAX_FILE_BYTES:
            raise ValueError(f'pin data too large: {relative}')
        with src.open('rb') as stream:
            data = stream.read(MAX_FILE_BYTES + 1)
        if len(data) > MAX_FILE_BYTES:
            raise ValueError(f'pin data too large: {relative}')
        pending.append((dst, data))
    # Validate and read every input before changing any tracked file. Extra
    # artifact paths, especially .git and executable files, are never copied.
    for dst, data in pending:
        dst.write_bytes(data)


def bounded_report(data):
    """The report's accepted fields, or a ValueError naming the first refusal."""
    if not isinstance(data, dict) or data.get('schema') != 1 or not isinstance(data.get('adapters'), dict):
        raise ValueError('a report is an object with schema 1 and an adapters object')
    adapters = data['adapters']
    if not 0 < len(adapters) <= MAX_ADAPTERS:
        raise ValueError(f'between 1 and {MAX_ADAPTERS} adapters')
    result = {}
    for name, adapter in adapters.items():
        if not (isinstance(name, str) and ADAPTER_NAME.fullmatch(name)) or not isinstance(adapter, dict):
            raise ValueError('an adapter name from the closed character set')
        package, version, kinds = adapter.get('package'), adapter.get('version'), adapter.get('kinds')
        if not (isinstance(package, str) and PACKAGE_NAME.fullmatch(package)):
            raise ValueError(f'{name}: a package name from the closed character set')
        if not (isinstance(version, str) and VERSION.fullmatch(version)):
            raise ValueError(f'{name}: a version from the closed character set')
        if not (isinstance(kinds, list) and 0 < len(kinds) <= MAX_KINDS):
            raise ValueError(f'{name}: between 1 and {MAX_KINDS} kinds')
        if not all(isinstance(kind, str) and KIND_NAME.fullmatch(kind) for kind in kinds):
            raise ValueError(f'{name}: a kind is a sessionUpdate name: letters, digits and underscores')
        result[name] = {'package': package, 'version': version, 'kinds': sorted(set(kinds))}
    return {'schema': 1, 'adapters': result}


def copy_report(source, destination):
    """Write the bounded report to `destination`; say why when there is none to write."""
    path = source / REPORT
    try:
        if path.is_symlink() or not path.is_file():
            raise ValueError('no regular report file in the artifact')
        if path.stat().st_size > MAX_REPORT_BYTES:
            raise ValueError(f'report larger than {MAX_REPORT_BYTES} bytes')
        with path.open('rb') as stream:
            data = stream.read(MAX_REPORT_BYTES + 1)
        if len(data) > MAX_REPORT_BYTES:
            raise ValueError(f'report larger than {MAX_REPORT_BYTES} bytes')
        try:
            report = bounded_report(json.loads(data))
        except (ValueError, UnicodeDecodeError, RecursionError) as error:
            raise ValueError(f'report refused: {error}') from None
    except (OSError, ValueError) as error:
        print(f'update-kinds report not copied ({error}); the PR will say the kinds could not be checked')
        return False
    destination.write_text(json.dumps(report, indent=1) + '\n')
    return True


if __name__ == '__main__':
    copy_update(Path(sys.argv[1]), Path(sys.argv[2]))
    if len(sys.argv) > 3:
        copy_report(Path(sys.argv[1]), Path(sys.argv[3]))
