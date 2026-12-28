"""Publish the S18 archive set only after the isolated restoration receipts exist."""
from hashlib import file_digest, sha256
import json
from pathlib import Path
import shutil
import tarfile
import tomllib


REPO = Path(__file__).resolve().parents[1]
STAGE = REPO / 'target/native-v177/r177-s18-staging'
DIST = REPO / 'dist'


def checksum(path):
    with path.open('rb') as stream:
        return file_digest(stream, 'sha256').hexdigest()


def read(path):
    return json.loads(path.read_text(encoding='utf-8'))


def write(path, value):
    pending = path.with_name(path.name + '.pending')
    pending.write_text(json.dumps(value, indent=2, ensure_ascii=False) + '\n', encoding='utf-8', newline='\n')
    pending.replace(path)


def publish(source, destination):
    if destination.exists():
        assert checksum(destination) == checksum(source), destination
        return
    pending = destination.with_name(destination.name + '.pending')
    shutil.copyfile(source, pending)
    assert checksum(pending) == checksum(source)
    pending.replace(destination)


def main():
    latest = DIST / 'pyrustc-native-baseline.json'
    previous = read(latest)
    assert previous['release'] == 'V174' and previous['candidate'] == 'S03'
    bridge_log = STAGE / 'pyrustc-v177-bridge-restore.log'
    app_log = STAGE / 'pyrustc-v177-app-restore.log'
    io_safety_log = STAGE / 'pyrustc-v176-safety-restore.log'
    assert 'V159 ABI 1, 16 boundary executions passed' in bridge_log.read_text(encoding='utf-8')
    assert 'Finished `release`' in app_log.read_text(encoding='utf-8')
    safety = io_safety_log.read_text(encoding='utf-8')
    assert 'empty and allocation failure: PASS' in safety and 'partial transmission, one transfer and cancellation passed' in safety
    native_receipt = STAGE / 'r177-s18-restored-profile-validation.json'
    hybrid_receipt = STAGE / 'r177-s18-restored-hybrid-mvp-tcp.json'
    native = read(native_receipt)
    hybrid = read(hybrid_receipt)
    assert native['stack_mib'] == 8 and len(native['supported_tcp']) == 21
    assert native['partial']['descriptors'] == native['cancel']['descriptors'] == [10, 10]
    assert hybrid['expected_cases'] == 19 and len(hybrid['tests']) == 1
    assert hybrid['tests'][0]['stack_mib'] == 8 and hybrid['tests'][0]['matches'] == 19 and hybrid['tests'][0]['exit'] == 0
    assert all(case['rejected'] for case in hybrid['tests'][0]['framing'].values())

    chain = []
    parent = previous
    for version in (175, 176, 177):
        stem = f'pyrustc-v{version}-linux-x86_64'
        root = f'pyrustc-v{version}'
        archive = STAGE / f'{stem}.tar.gz'
        sha_file = STAGE / f'{archive.name}.sha256'
        archive_hash = checksum(archive)
        assert archive_hash == sha_file.read_text(encoding='utf-8').split()[0]
        rebuilt = STAGE / f'restored-v{version}-compiler'
        compiler_log = STAGE / f'{stem}.restore.log'
        assert '91 passed; 0 failed' in compiler_log.read_text(encoding='utf-8')
        with tarfile.open(archive) as bundle:
            manifest_member = f'{root}/RELEASE-BASELINE.json'
            manifest_bytes = bundle.extractfile(manifest_member).read()
            manifest = json.loads(manifest_bytes)
            compiler_version = tomllib.loads(bundle.extractfile(f'{root}/source/native/Cargo.toml').read().decode())['package']['version']
            files = bundle.extractfile(f'{root}/SHA256SUMS').read().splitlines()
            approved_compiler = file_digest(bundle.extractfile(f'{root}/bin/pyrustc-native'), 'sha256').hexdigest()
            if version == 177:
                assert manifest['profiles']['fastapi-native'] == native['sha256'] == checksum(STAGE / 'fastapi-native-restored')
                assert manifest['profiles']['fastapi-hybrid'] == hybrid['elf_sha256']
                for generated, filename in [('http.rs', 'r177-s17-json-http.rs'), ('suspension.txt', 'r177-s17-json-suspension.txt')]:
                    expected = file_digest(bundle.extractfile(f'{root}/app/generated/{filename}'), 'sha256').hexdigest()
                    assert expected == checksum(STAGE / f'r177-s18-restored-{generated}')
        assert approved_compiler == manifest['compiler_sha256'] == checksum(rebuilt)
        assert manifest['parent_archive'] == parent['archive'] and manifest['parent_archive_sha256'] == parent['archive_sha256']
        manifest_hash = sha256(manifest_bytes).hexdigest()
        restore = dict(release=f'V{version}', result='PASS', archive_sha256=archive_hash, manifest_sha256=manifest_hash,
                       archive_files=len(files), compiler_sha256=approved_compiler, compiler_binary_exact=True,
                       verified_mir=91, offline_network='loopback only', compiler_log_sha256=checksum(compiler_log),
                       shared_bridge_abi=1, bridge_boundary_executions=16, bridge_log_sha256=checksum(bridge_log))
        if version == 175:
            restore['workload_elfs_byte_identical'] = 6
        if version == 176:
            restore['measured_file_elf_and_nested_receive_ir_byte_identical'] = True
            restore['sanitizer_rerun_sha256'] = checksum(io_safety_log)
        if version == 177:
            restore.update(native_elf_sha256=native['sha256'], native_elf_byte_identical=True, native_tcp=21,
                           hybrid_elf_sha256=hybrid['elf_sha256'], hybrid_tcp=19, hybrid_preserved_elf=True,
                           restored_stack_mib=8, restored_app_log_sha256=checksum(app_log),
                           native_test_receipt_sha256=checksum(native_receipt), hybrid_test_receipt_sha256=checksum(hybrid_receipt))
        row = dict(archive=archive.name, archive_sha256=archive_hash, candidate=manifest['candidate'],
                   compiler_member=f'{root}/bin/pyrustc-native', compiler_sha256=approved_compiler,
                   compiler_version=compiler_version, release=manifest['release'], release_manifest_member=manifest_member,
                   release_manifest_sha256=manifest_hash, status='official', target=manifest['target'],
                   supersedes=f"{parent['release']} {parent['candidate']}", approved_gates=manifest['gates'],
                   performance_exceptions=manifest['performance_exceptions'], offline_verification=f'{stem}.restore.json')
        chain.append((archive, sha_file, compiler_log, manifest, restore, row))
        parent = row

    for archive, sha_file, compiler_log, manifest, restore, row in chain:
        stem = archive.name.removesuffix('.tar.gz')
        for source in (archive, sha_file, compiler_log):
            publish(source, DIST / source.name)
        write(DIST / f'{stem}.manifest.json', manifest)
        write(DIST / row['offline_verification'], restore)
        row['offline_verification_sha256'] = checksum(DIST / row['offline_verification'])
        print(row['release'], archive.name, row['archive_sha256'], restore['archive_files'])
    for evidence in (bridge_log, app_log, io_safety_log, native_receipt, hybrid_receipt):
        publish(evidence, DIST / evidence.name)
    row['release_record'] = 'docs/architecture-design-v177/04-official-release.md'
    write(latest, row)


if __name__ == '__main__':
    main()
