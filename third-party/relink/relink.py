#!/usr/bin/env python3
"""Build V180-r1 compilers with local copies of the linked Malachite crates."""

import argparse
from hashlib import file_digest
import json
import os
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import sys
import tarfile
import tomllib


TARGET = 'x86_64-unknown-linux-gnu'
TOOLCHAINS = {
    'native': ('1.100.1', '20ddd01716a87c0fcf06ae4752d85a4abc15bcdf'),
    'hybrid': ('nightly-2026-12-03', '064405c5f7fbc7d41aa30b45da1e45a85777bd58'),
}
CRATES = {
    'malachite': '0.4.22',
    'malachite-base': '0.4.22',
    'malachite-bigint': '0.2.3',
    'malachite-nz': '0.4.22',
    'malachite-q': '0.4.22',
}
LIBRARY_NOTICE = 'This build uses the Malachite libraries under LGPL-3.0-only.\n'


def checksum(path):
    with path.open('rb') as stream:
        return file_digest(stream, 'sha256').hexdigest()


def unpack(archive_path, target):
    target = target.resolve()
    with tarfile.open(archive_path, 'r:gz') as archive:
        for item in archive:
            relative = PurePosixPath(item.name)
            destination = target.joinpath(*relative.parts)
            if (relative.is_absolute() or '..' in relative.parts or '\\' in item.name
                    or not destination.resolve().is_relative_to(target)):
                raise ValueError(f'Unsafe input archive path: {item.name}')
            if item.isdir():
                destination.mkdir(parents=True, exist_ok=True)
                continue
            if not item.isfile():
                raise ValueError(f'Unexpected input archive member: {item.name}')
            destination.parent.mkdir(parents=True, exist_ok=True)
            with archive.extractfile(item) as source, destination.open('xb') as result:
                shutil.copyfileobj(source, result)
            destination.chmod(item.mode & 0o777)


def prepare(kit, work):
    work.mkdir(parents=True, exist_ok=False)
    unpack(kit / 'source-inputs.tar.gz', work)
    sources = kit.parent / 'corresponding-library-sources'
    lock = tomllib.loads((work / 'repo/Cargo.lock').read_text())
    locked = {(item['name'], item['version']): item.get('checksum') for item in lock['package']}
    for name, version in CRATES.items():
        archive = sources / f'{name}-{version}.crate'
        if checksum(archive) != locked[name, version]:
            raise ValueError(f'{archive.name} does not match the frozen Cargo.lock')
        unpack(archive, work / 'libraries')


def make_patch_config(work):
    lines = ['[patch.crates-io]']
    for name, version in CRATES.items():
        directory = work / 'libraries' / f'{name}-{version}'
        manifest = tomllib.loads((directory / 'Cargo.toml').read_text())['package']
        if (manifest['name'], manifest['version']) != (name, version):
            raise ValueError(f'Keep the locked name and version in {directory}')
        lines.append(f'{name} = {{ path = {json.dumps(str(directory))} }}')
    path = work / 'local-malachite.toml'
    path.write_text('\n'.join(lines) + '\n')
    return path


def locked_identities(path):
    # A path patch changes how only the selected library packages are sourced.
    # Cargo may also normalize edges in the lockfile when that occurs.
    return sorted((row['name'], row['version'], row.get('source', ''), row.get('checksum', ''))
                  for row in tomllib.loads(path.read_text())['package'] if row['name'] not in CRATES)


def build(work, profile, pristine):
    repository = work / 'repo'
    source = repository / 'native' if profile == 'native' else repository
    build_type = 'pristine' if pristine else 'modified'
    output = work / 'targets' / build_type / profile
    toolchain, commit = TOOLCHAINS[profile]
    rustc = subprocess.check_output(['rustc', '+' + toolchain, '-Vv'], text=True)
    if f'commit-hash: {commit}' not in rustc.splitlines() or f'host: {TARGET}' not in rustc.splitlines():
        raise ValueError(f'Expected the pinned Linux x86-64 Rust toolchain for {profile}')
    environment = os.environ.copy()
    for key in ('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER',
                'CARGO_BUILD_TARGET', 'RUSTC', 'RUSTDOC'):
        environment.pop(key, None)
    environment.update(CARGO_HOME=str(work / 'cargo' / ('native' if profile == 'native' else 'web')),
                       CARGO_TARGET_DIR=str(output), CARGO_NET_OFFLINE='true')
    options = ['--offline']
    lock = source / 'Cargo.lock'
    original_lock = lock.read_bytes()
    original_ids = locked_identities(lock)
    if pristine:
        options.append('--locked')
    else:
        options.extend(('--config', str(make_patch_config(work))))

    if profile == 'native':
        environment['LLVM_SYS_191_PREFIX'] = '/usr/lib/llvm-19'
        options.extend(('--release', '--bin', 'pyrustc-native'))
        binary = output / 'release/pyrustc-native'
    else:
        environment.update(CARGO_PROFILE_DEV_DEBUG='0', CARGO_INCREMENTAL='0')
        options.extend(('-p', 'pyrustc', '--bin', 'pyrustc'))
        binary = output / 'debug/pyrustc'
    try:
        subprocess.run(['cargo', '+' + toolchain, 'build', *options], cwd=source, env=environment, check=True)
        if locked_identities(lock) != original_ids:
            raise ValueError('The build changed a locked dependency outside the Malachite crates')
        if not pristine:
            library_rows = {row['name']: row for row in tomllib.loads(lock.read_text())['package']
                            if row['name'] in CRATES}
            if any(name not in library_rows or library_rows[name].get('source') for name in CRATES):
                raise ValueError('The build did not select all five local Malachite crates')
    finally:
        if lock.read_bytes() != original_lock:
            lock.write_bytes(original_lock)
    print(f'Built {profile} {build_type} compiler: {binary}', flush=True)


def installable_bundle(work, original, output, profile):
    if output.exists():
        raise FileExistsError(output)
    native = work / 'targets/modified/native/release/pyrustc-native'
    if not native.is_file():
        raise ValueError('Build the modified Native engine first. Both installers carry it.')
    hybrid = work / 'targets/modified/hybrid/debug'
    if profile == 'hybrid' and not (hybrid / 'pyrustc').is_file():
        raise ValueError('Build the modified Hybrid compiler first')

    from tempfile import TemporaryDirectory

    with TemporaryDirectory(prefix='python2llvm-relink-', dir=output.parent) as temp:
        stage = Path(temp) / 'bundle'
        shutil.copytree(original, stage)
        payload = stage / 'payload'
        manifest_path = payload / 'release.json'
        manifest = json.loads(manifest_path.read_text())
        files = manifest['files']
        for relative, digest in files.items():
            if checksum(payload / relative) != digest:
                raise ValueError(f'Input installer member failed verification: {relative}')
        shutil.copyfile(native, payload / 'bin/pyrustc-native')
        files['bin/pyrustc-native'] = checksum(native)
        if profile == 'hybrid':
            shutil.copyfile(hybrid / 'pyrustc', payload / 'hybrid/bin/pyrustc')
            files['hybrid/bin/pyrustc'] = checksum(hybrid / 'pyrustc')
            old_deps = payload / 'hybrid/deps'
            shutil.rmtree(old_deps)
            for name in list(files):
                if name.startswith('hybrid/deps/'):
                    del files[name]
            libraries = sorted(path for directory in ('deps', 'build') for path in (hybrid / directory).rglob('*')
                               if path.is_file() and path.suffix in {'.rlib', '.rmeta', '.so', '.a'})
            if not any(path.match('libpyrustc_web_compat_runtime-*.rlib') for path in libraries):
                raise ValueError('The modified Hybrid build did not produce its compatibility runtime')
            for library in libraries:
                relative = 'hybrid/deps/' + library.relative_to(hybrid).as_posix()
                target = payload / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(library, target)
                target.chmod(0o644)
                files[relative] = checksum(target)
        manifest['version'] += '-malachite-local'
        manifest_path.write_text(json.dumps(manifest, indent=2) + '\n')
        (stage / 'NOTICE-MALACHITE.txt').write_text(LIBRARY_NOTICE)
        stage.rename(output)
    print(f'Modified installer staged at {output}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('work', type=Path)
    commands = parser.add_subparsers(dest='command', required=True)
    commands.add_parser('prepare')
    builder = commands.add_parser('build')
    builder.add_argument('profile', choices=TOOLCHAINS)
    builder.add_argument('--pristine', action='store_true')
    bundler = commands.add_parser('bundle')
    bundler.add_argument('profile', choices=TOOLCHAINS)
    bundler.add_argument('output', type=Path)
    args = parser.parse_args()
    kit = Path(__file__).resolve().parent
    work = args.work.resolve()
    try:
        if args.command == 'prepare':
            prepare(kit, work)
        elif args.command == 'build':
            build(work, args.profile, args.pristine)
        else:
            original = kit.parents[1] / 'install' / args.profile
            installable_bundle(work, original, args.output.resolve(), args.profile)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))


if __name__ == '__main__':
    main()
