"""Seal the three successor archives after the S16/S17 gate receipts are final."""
from hashlib import file_digest
import json
from pathlib import Path
import shutil
import sys
import tarfile


REPO = Path('/repo')
V175 = REPO / 'target/native-v175'
STAGE = REPO / 'target/native-v177'
V174 = Path('/approved/pyrustc-v174')
OUT = Path('/release')
NATIVE_IMAGE = 'sha256:f15be38b43bc6447f171509a8112fd50b144519f5e9334f29a48e2fceab1930c'
WEB_IMAGE = 'sha256:63b307a757cc08db70b12727f51ba4f8d94e524a0831737664d158dfd4cad75'
ORACLE_IMAGE = 'sha256:7060e808ec991446a60697d981bba537b5a59070afd5b1af65fd258902f5cf98'
JSON_CASES = ('scalar-roundtrip', 'order-roundtrip', 'large-order')
CASES = (*JSON_CASES, 'json-syntax', 'bytearray-growth', 'owned-bytes')
WORKLOADS = {
    'owned-bytes': 'owned-bytes-concat-probe.py', 'scalar-roundtrip': 'scalar-json-roundtrip.py',
    'order-roundtrip': 'a4-order-roundtrip-paired.py', 'large-order': 'a4-large-order-paired.py',
    'json-syntax': 'json-syntax-paired.py', 'bytearray-growth': 'bytearray-growth-paired.py',
}


def sha(path):
    with path.open('rb') as stream:
        return file_digest(stream, 'sha256').hexdigest()


def read(path):
    return json.loads(path.read_bytes())


def write(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')


def copy(source, dest, executable=False):
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, dest)
    dest.chmod(0o755 if executable else 0o644)


def inventory(folder):
    return {path.relative_to(folder).as_posix(): sha(path) for path in sorted(folder.rglob('*'))
            if path.is_file() and path != folder / 'SHA256SUMS'}


def add_all(files, source, target):
    for name in files:
        copy(source / name, target / name)


def v175_payload(root):
    changed = V175 / 'r175-s16-bytes-confirmed'
    results = read(changed / 'gate/results.json')
    assert all(metric['verdict'] == 'PASS' for kind in ('cpu', 'rss') for metric in results[kind].values())
    exceptions = []
    for case, source in WORKLOADS.items():
        target = root / 'workloads' / case
        copy(V175 / source, target / source)
        copy(V175 / source.replace('.py', '.rs'), target / source.replace('.py', '.rs'))
        elf = changed / 'native' if case == 'owned-bytes' else changed / 'rebuilt' / case
        copy(elf, target / 'approved', executable=True)
        evidence = V175 / f'a4-{case}-confirmation'
        shutil.copytree(evidence, root / 'evidence/v175-initial' / case)
        if case in JSON_CASES:
            prior = read(evidence / 'results.json')['cpu']['practical']
            assert prior['verdict'] == 'PERFORMANCE_FAIL'
            exceptions.append(dict(workload=case, metric='cpu', control='practical',
                                   approval='INDIVIDUAL_EXCEPTION_APPROVED', eligible_for_equivalent=False,
                                   approved_by='user in the release review conversation', original=prior,
                                   elf_sha256=sha(elf), original_receipt_sha256=sha(evidence / 'results.json')))
    shutil.copytree(changed / 'gate', root / 'evidence/v175-bytes-confirmation')
    add_all(['preserved-workloads.json', 'sanitizer.log'], changed, root / 'evidence/v175-bytes')
    add_all(['r177-s17-v175-gate-binding.log', 'r177-s17-v175-tests.log'], STAGE, root / 'evidence')
    copy(V175 / 'r175-s04-fixed-exploration/results.json', root / 'evidence/v175-json-exploration.json')
    copy(V175 / 'a4-order-roundtrip-storage.c', root / 'workloads/a4-order-roundtrip-storage.c')
    return exceptions


def v176_payload(root):
    receipt = STAGE / 'r176-independent-linux-confirm-01'
    results = read(receipt / 'results.json')
    assert all(metric['verdict'] == 'PASS' for case in results.values()
               for kind in ('cpu', 'rss') for metric in case[kind].values())
    for path in receipt.rglob('*.json'):
        copy(path, root / 'evidence/v176-independent' / path.relative_to(receipt))
    build = STAGE / 'r176-independent-build'
    add_all(['file.py', 'nested.py', 'nested.receive.ll', 'payload.bin', 'nested-asan.log'], build, root / 'workloads')
    for name in ('native-file', 'native-nested', 'practical', 'same-c-storage'):
        copy(build / name, root / 'workloads' / name, executable=True)
    for name in ('write-backpressure.log', 'nested-O0.sanitizer.log', 'nested-O2.sanitizer.log'):
        copy(REPO / 'target/native-v176/r176-nested-validation' / name, root / 'evidence' / name)
    add_all(['v176-nested-io-qualification.c', 'v176-io-qualification.rs', 'measure-v176-independent.py'],
            REPO / 'scripts', root / 'verify')
    add_all(['r177-s17-json-gate-binding.log', 'r177-s17-json-v176-tests.log'], STAGE, root / 'evidence')


def v177_payload(root):
    for name, reference in [('fastapi-native', 'r177-s17-json-native-profile'),
                            ('fastapi-hybrid', 'r177-s10-native'), ('fastapi-rust-reference', 'r177-s10-rust-reference')]:
        copy(STAGE / reference, root / 'bin' / name, executable=True)
    contract = read(STAGE / 'r177-s13-paired-contract.json')
    functional = read(STAGE / 'r177-s17-json-profile-validation.json')
    assert sha(root / 'bin/fastapi-native') == contract['native_sha256'] == functional['sha256']
    assert sha(root / 'bin/fastapi-rust-reference') == contract['rust_sha256']
    assert sha(root / 'bin/fastapi-hybrid') == read(STAGE / 'r177-s13-hybrid-regression-mvp-tcp.json')['elf_sha256']
    assert functional['stack_mib'] == 8 and len(functional['supported_tcp']) == 21
    binding = read(STAGE / 'r177-s17-service-binding.json')['original_decision']
    assert binding['cpu'] == binding['rss'] == 'PASS'
    add_all(['r177-s13-paired-contract.json', 'r177-s13-paired-performance.json', 'r177-s13-profile-contract.json',
             'r177-s13-hybrid-regression-mvp-tcp.json', 'r177-s13-sanitized-profile-validation.json',
             'r177-s13-sanitized-allocation-failure.json', 'r177-s17-json-profile-validation.json',
             'r177-s17-json-v177-tests.log', 'r177-s17-json-service.log', 'r177-s17-json-gate-binding.log'],
            STAGE, root / 'evidence')
    app = root / 'app'
    add_all(['Cargo.toml', 'Cargo.lock'], REPO, app)
    for directory in ('compiler', 'runtime', 'sdk-example', 'web-runtime', 'web-db', 'web-compat-core',
                      'web-compat-runtime', 'web-compat-server', 'compat/web/apps/fastapi_reference', 'benchmarks/web'):
        shutil.copytree(REPO / directory, app / directory, ignore=shutil.ignore_patterns('__pycache__', '*.pyc', 'target'))
    add_all(['r177-s13-http.py', 'r177-s13-leaf.rs', 'r177-s13-init.rs', 'r177-s17-json-http.rs',
             'r177-s17-json-suspension.txt', 'r177-s13-entry.py', 'r177-s13-native-plan.json',
             'r177-s04-request-plan.json', 'r177-s10-exploration.json', 'r177-s13-profile-contract.json',
             'r177-s13-short-write.so', 'native-item-tcp-comparison.json', 'native-item-inputs.jsonl',
             'cpython-3.14.8-model-oracle.json', 'cpython-3.14.8-transport-preparation.json'], STAGE, app / 'generated')
    copy(STAGE / 'verify-compiled-mvp.py', app / 'scripts/verify-compiled-mvp.py')
    copy_reference_json(app)
    add_all(['compile-v177-native-profile.py', 'verify-v177-native-profile.py', 'v177-short-write-probe.c'],
            REPO / 'scripts', app / 'scripts')
    add_all(['00-fastapi-mvp-preparation.md', '01-mvp-build-manifest.json', '02-native-hybrid-profile.md',
             '03-predecessor-release-review.md'], REPO / 'docs/architecture-design-v177', root / 'docs')


def copy_reference_json(app):
    backend = V175 / 'r175-s02-worktree/native/src/backend'
    for path in [backend / 'json_syntax_support.c', *sorted(backend.glob('*.h'))]:
        copy(path, app / 'reference-json' / path.name)


def seal(root):
    files = inventory(root)
    (root / 'SHA256SUMS').write_text(''.join(f'{digest}  {filename}\n' for filename, digest in files.items()))
    archive = OUT / f'{root.name}-linux-x86_64.tar.gz'
    with tarfile.open(archive, 'x:gz', compresslevel=3) as output:
        output.add(root, arcname=root.name)
    archive_hash = sha(archive)
    (OUT / f'{archive.name}.sha256').write_text(f'{archive_hash}  {archive.name}\n')
    print(root.name, len(files), archive_hash, flush=True)
    return dict(archive=archive.name, archive_sha256=archive_hash)


def stage(approved_gate_dir, only_v177=False):
    e06 = STAGE / 'r177-s17-e06-relative-grouped'
    result = read(e06 / 'results.json')
    assert result['relative_verdict'] == 'PASS' and result['results']['AB']['ci95'][1] <= 1.05
    assert result['protocol_sha256'] == sha(e06 / 'protocol.json')
    assert all(result['samples'][p] == sha(e06 / f'{p}.json') for p in ('AA', 'AB'))
    prior = read(REPO / 'dist/pyrustc-native-baseline.json')
    assert prior['release'] == 'V174' and prior['archive_sha256'] == sha(REPO / 'dist' / prior['archive'])
    bridge = V174 / 'lib/libpyrustc_native_bridge.a'
    releases = [(175, v175_payload), (176, v176_payload), (177, v177_payload)]
    if only_v177:
        releases = releases[-1:]
        parent = OUT / 'pyrustc-v176-linux-x86_64.tar.gz'
        prior = dict(archive=parent.name, archive_sha256=sha(parent))
        assert prior['archive_sha256'] == (OUT / (parent.name + '.sha256')).read_text().split()[0]
    for version, payload in releases:
        v = f'v{version}'
        root = approved_gate_dir / f'pyrustc-{v}'
        root.mkdir()
        candidate = 'S16' if version == 175 else 'S17-integrated'
        prefix = 'r177-s17-' if version == 175 else 'r177-s17-json-'
        directory = 'r177-s17-forward' if version == 175 else 'r177-s17-json-forward'
        shutil.copytree(STAGE / directory / v, root / 'source')
        copy(STAGE / f'{prefix}{v}-compiler', root / 'bin/pyrustc-native', executable=True)
        copy(bridge, root / 'lib/libpyrustc_native_bridge.a')
        source_bridge = root / 'source/native/bridge'
        assert inventory(source_bridge) == inventory(V174 / 'source/native/bridge')
        audit_path = STAGE / f'r177-s17-{v}-final-regression.json'
        audit = read(audit_path)
        assert audit['compiler_sha256'] == sha(root / 'bin/pyrustc-native')
        assert audit['primary_elfs_equal'] == 197 and audit['runtime_environment_match'] and audit['common_harness_match']
        copy(audit_path, root / 'evidence/inherited-regression.json')
        for name in ('protocol.json', 'AA.json', 'AB.json', 'results.json'):
            copy(e06 / name, root / 'evidence/e06-relative' / name)
        add_all(['protocol.json', 'AA.json', 'results.json'], STAGE / 'r177-s17-e06-relative',
                root / 'evidence/e06-initial-precision')
        exceptions = payload(root) or []
        write(root / 'source-sha256.json', inventory(root / 'source'))
        manifest = dict(release=f'V{version}', candidate=candidate, target='x86_64-unknown-linux-gnu',
                        compiler_sha256=audit['compiler_sha256'], bridge_sha256=sha(bridge),
                        parent_archive=prior['archive'], parent_archive_sha256=prior['archive_sha256'],
                        source_manifest_sha256=sha(root / 'source-sha256.json'),
                        toolchains=dict(native=NATIVE_IMAGE, web=WEB_IMAGE, cpython_oracle=ORACLE_IMAGE),
                        performance_exceptions=exceptions, inherited_absolute_exceptions_eligible_for_equivalent=False,
                        gates=dict(v174_cpu={'EQUIVALENT': 188, 'PASS': 1}, v174_rss={'EQUIVALENT': 190}, v174_elf=197,
                                   new={'PASS': {175: 21, 176: 8, 177: 2}[version], 'approved_exceptions': len(exceptions)}))
        if version == 177:
            manifest['profiles'] = {name: sha(root / 'bin' / name) for name in ('fastapi-native', 'fastapi-hybrid')}
            manifest['service_samples_sha256'] = sha(root / 'evidence/r177-s13-paired-performance.json')
            manifest['support_contract'] = 'docs/02-native-hybrid-profile.md'
        write(root / 'RELEASE-BASELINE.json', manifest)
        prior = seal(root)


def unpack(workspace, only_v177=False):
    for version in ((177,) if only_v177 else (175, 176, 177)):
        name = f'pyrustc-v{version}-linux-x86_64.tar.gz'
        archive = OUT / name
        assert sha(archive) == (OUT / (name + '.sha256')).read_text().split()[0]
        root = workspace / f'pyrustc-v{version}'
        with tarfile.open(archive) as bundle:
            members = bundle.getmembers()
            assert all((item.isdir() or item.isfile()) and Path(item.name).parts[0] == root.name
                       and '..' not in Path(item.name).parts for item in members)
            bundle.extractall(workspace, members=members)
        recorded = dict(line.split('  ', 1)[::-1] for line in (root / 'SHA256SUMS').read_text().splitlines())
        assert recorded == inventory(root)
        assert read(root / 'source-sha256.json') == inventory(root / 'source')
        manifest = read(root / 'RELEASE-BASELINE.json')
        parent = (OUT if version != 175 else REPO / 'dist') / manifest['parent_archive']
        assert sha(parent) == manifest['parent_archive_sha256']
        assert sha(root / 'bin/pyrustc-native') == manifest['compiler_sha256']
        assert sha(root / 'lib/libpyrustc_native_bridge.a') == manifest['bridge_sha256']
        print(version, len(recorded), 'archive and source checksums match', flush=True)


if __name__ == '__main__':
    {'stage': stage, 'unpack': unpack}[sys.argv[1]](Path(sys.argv[2]), '--only-v177' in sys.argv[3:])
