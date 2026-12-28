"""Verify the real native ASGI/WSGI bridge in a frozen Linux image.

Python is only this host-side driver. These protocol fixtures are not FastAPI
or Django, and their execution never establishes original framework support.
"""
from __future__ import annotations
import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
import socket
import subprocess
import time
import uuid


def docker(*args):
    result = subprocess.run(['docker', *map(str, args)], capture_output=True, timeout=60)
    if result.returncode:
        raise RuntimeError(f'docker {args[0]} failed: {result.stderr.decode("utf8", "replace")}')
    return result.stdout


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def connect(container, port):
    deadline = time.monotonic() + 20
    while True:
        try:
            return socket.create_connection(('127.0.0.1', port), timeout=5)
        except OSError:
            state = json.loads(docker('inspect', container))[0]['State']
            if not state['Running']:
                raise RuntimeError(f'native server exited before admission: {docker("logs", container)!r}')
            if time.monotonic() >= deadline:
                raise TimeoutError('native HTTP admission timeout')
            time.sleep(0.05)


def request(container, port, method, path, expected):
    with connect(container, port) as stream:
        stream.sendall((f'{method} {path} HTTP/1.1\r\nHost: local\r\nConnection: close\r\nContent-Length: 3\r\nX-Dup: a\r\nX-Dup: b\r\n\r\n').encode() + b'\x00\xff\x80')
        chunks = []
        while part := stream.recv(65536):
            chunks.append(part)
    head, body = b''.join(chunks).split(b'\r\n\r\n', 1)
    lower = head.lower()
    assert lower.startswith(b'http/1.1 201 '), head
    assert lower.count(b'set-cookie: a=1') == 1 and lower.count(b'set-cookie: b=2') == 1, head
    assert body == expected, (head, body)
    return {'Method': method, 'Path': path, 'Status': 201, 'BodyHex': body.hex(), 'DuplicateResponseHeadersPreserved': True}


def wait_exit(container):
    deadline = time.monotonic() + 20
    while True:
        state = json.loads(docker('inspect', container))[0]['State']
        if not state['Running']:
            assert state['ExitCode'] == 0 and not state.get('OOMKilled'), state
            return state['ExitCode']
        if time.monotonic() >= deadline:
            raise TimeoutError('native HTTP shutdown timeout')
        time.sleep(0.05)


def port_of(container):
    return int(docker('port', container, '8000/tcp').decode().strip().rsplit(':', 1)[1])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--image', required=True)
    parser.add_argument('--interface', choices=['asgi', 'wsgi'], required=True)
    parser.add_argument('--checkpoint', type=Path, required=True)
    parser.add_argument('--build-log', type=Path, required=True)
    args = parser.parse_args()
    checkpoint = args.checkpoint.resolve()
    context = checkpoint / 'context'
    ledger = json.loads((checkpoint / 'source-inputs.json').read_text())
    for item in ledger['Files']:
        assert sha(context / item['Path']) == item['Sha256'], item['Path']
    run_id = f'pyrustc-native-{args.interface}-' + uuid.uuid4().hex[:12]
    output = checkpoint / run_id
    output.mkdir()
    image = json.loads(docker('image', 'inspect', args.image))[0]
    assert image['Os'] == 'linux' and image['Architecture'] == 'amd64'
    assert image['Config']['User'] == '65532:65532'
    assert image['Config']['StopSignal'] == 'SIGTERM'
    assert 'PATH=/nonexistent' in image['Config']['Env']
    containers = [run_id + '-normal', run_id + '-signal']
    created = []
    observations = []
    try:
        for number, container in enumerate(containers):
            command = ['create', '--name', container, '--publish', '127.0.0.1::8000', image['Id']]
            if number:
                command += ['8000', '0.0.0.0', '0']
            docker(*command)
            created.append(container)
            if number == 0:
                docker('cp', container + ':/app/app', output / 'app')
                docker('cp', container + ':/app/evidence', output / 'evidence')
                docker('cp', container + ':/app/licenses', output / 'licenses')
            docker('start', container)
            port = port_of(container)
            if number == 0:
                observations.append(request(container, port, 'POST', '/echo?q=%FF', b'\x00\xff\x80'))
                observations.append(request(container, port, 'HEAD', '/head' if args.interface == 'asgi' else '/echo?q=%FF', b''))
                if args.interface == 'asgi':
                    observations.append(request(container, port, 'GET', '/zero', b''))
                    observations.append(request(container, port, 'GET', '/after', b'\x00\xff\x80'))
                    stream = connect(container, port)
                    stream.sendall(b'GET /disconnect HTTP/1.1\r\nHost: local\r\n\r\n')
                    time.sleep(0.1)
                    stream.close()
                wait_exit(container)
            else:
                observations.append(request(container, port, 'POST', '/echo?q=%FF', b'\x00\xff\x80'))
                docker('stop', '--time', '10', container)
                wait_exit(container)
            logged = subprocess.run(['docker', 'logs', container], capture_output=True, timeout=30, check=True)
            (output / f'{number}-stderr.txt').write_bytes(logged.stderr)
            assert not logged.stderr, logged.stderr
            logs = logged.stdout.decode('utf8').replace('\r\n', '\n')
            (output / f'{number}-stdout.txt').write_text(logs, encoding='utf8')
            expected = ('startup\nhttp /echo POST\nhttp /head HEAD\nhttp /zero GET\nextra-send-rejected\nhttp /after GET\ndisconnected http.disconnect\nshutdown 5\nserved 5\n' if args.interface == 'asgi' else 'wsgi POST\niterable-closed\nwsgi HEAD\niterable-closed\nserved 2\n') if number == 0 else ('startup\nhttp /echo POST\nshutdown 1\nserved 1\n' if args.interface == 'asgi' else 'wsgi POST\niterable-closed\nserved 1\n')
            assert logs == expected, logs
        validate_artifacts(args, checkpoint, output, image, ledger, observations)
    finally:
        for container in reversed(created):
            docker('rm', '--force', container)


def validate_artifacts(args, checkpoint, output, image, ledger, observations):
    image_id = image['Id']
    absent = 'for p in /usr/bin/python /usr/bin/python3 /usr/local/bin/python /usr/local/bin/python3 /usr/bin/pypy /usr/bin/pypy3; do test ! -e "$p" || exit 1; done; test "$PATH" = /nonexistent; printf "absent\\n"'
    assert docker('run', '--rm', '--entrypoint', '/bin/sh', image_id, '-c', absent) == b'absent\n'
    assert docker('run', '--rm', '--entrypoint', '/usr/bin/id', image_id, '-u') == b'65532\n'
    assert (output / 'app').read_bytes()[:4] == b'\x7fELF'
    dependencies = docker('run', '--rm', '--entrypoint', '/usr/bin/ldd', image_id, '/app/app').decode()
    assert not any(word in dependencies for word in ['libpython', 'rustc_driver', 'not found'])
    (output / 'dependencies.txt').write_text(dependencies, encoding='utf8')
    context = checkpoint / 'context'
    expected = {row['Path']: row['Sha256'] for row in ledger['Files']}
    sources = {}
    for line in (output / 'evidence/source-inputs.sha256').read_text().splitlines():
        digest, path = line.split('  ', 1)
        assert digest == expected[path], path
        assert path not in sources
        sources[path] = digest
    roots = ('compiler/', 'runtime/', 'sdk-example/', 'web-runtime/', 'web-db/', 'web-compat-core/', 'web-compat-runtime/', 'web-compat-server/')
    assert sources.keys() == {path for path in expected if path.startswith(roots)}
    artifacts = {}
    for line in (output / 'evidence/compat-server-build-inputs.sha256').read_text().splitlines():
        digest, path = line.split('  ', 1)
        artifacts[path] = digest
        if path in expected:
            assert digest == expected[path], path
    fixture = f'compiler/tests/fixtures/compat_server/{args.interface}.py'
    assert artifacts[fixture] == sha(context / fixture)
    assert artifacts['/out/compat-server-app'] == sha(output / 'app')
    assert artifacts['Cargo.lock'] == sha(context / 'Cargo.lock')
    assert artifacts['Dockerfile'] == sha(context / 'Dockerfile')
    licenses = output / 'licenses'
    manifest = json.loads((licenses / 'manifest.json').read_text())
    assert 'pyrustc-web-compat-server' in manifest['root_packages']
    notices = [notice for package in manifest['packages'] for notice in package['notices']]
    notices += [notice for data in manifest.get('generated_data', []) for notice in data['notices']]
    notices += [manifest['rust_distribution_notice']]
    if manifest['ca_certificates_notice']:
        notices.append(manifest['ca_certificates_notice'])
    for notice in notices:
        path = (licenses / notice['path']).resolve()
        assert path.is_relative_to(licenses.resolve())
        assert path.stat().st_size == notice['bytes'] and sha(path) == notice['sha256']
    python_notices = verify_python_notices(checkpoint, output, ledger)
    build_log = args.build_log.resolve()
    counts = re.findall(r'test result: ok\. (\d+) passed', build_log.read_text(encoding='utf-8-sig'))
    assert sum(map(int, counts)) > 0, 'image verification test evidence is missing'
    result = {
        'CreatedUtc': datetime.now(timezone.utc).isoformat(),
        'Scope': 'actual native ASGI/WSGI protocol bridge over HTTP/1 in Linux containers',
        'NativeFrameworkSupportDemonstrated': False, 'OriginalFrameworksExecuted': False,
        'Interface': args.interface, 'ImageId': image_id, 'ImageSizeBytes': image['Size'],
        'NativeProtocolAppExecuted': True, 'NonRootUid': 65532, 'Path': '/nonexistent',
        'CommonPythonInterpreterPathsAbsent': True, 'NormalExitCode': 0, 'IdleSigtermExitCode': 0,
        'OutputMatchesProtocolFixture': True, 'BinarySha256': sha(output / 'app'),
        'SourceSha256': artifacts[fixture], 'CompilerSha256': artifacts['target/release/pyrustc'],
        'SourceManifestSha256': sha(checkpoint / 'source-inputs.json'),
        'BuildLogSha256': sha(build_log), 'RustTestsPassed': sum(map(int, counts)), 'RustTestSuites': len(counts),
        'LicensePackages': len(manifest['packages']), 'LicenseNoticesVerified': len(notices),
        'SourcesVerified': len(sources), 'Requests': observations, 'Dependencies': dependencies,
        'VerifierSha256': sha(Path(__file__).resolve()),
        'PythonNotices': python_notices,
    }
    (output / 'result.json').write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n', encoding='utf8')
    print(json.dumps({'Evidence': str(output / 'result.json'), 'Interface': args.interface, 'ImageId': image_id}))


def verify_python_notices(checkpoint, output, ledger):
    evidence = output / 'evidence/compat-server-package-inputs.sha256'
    if not evidence.is_file() or not evidence.read_text().strip():
        assert not (output / 'licenses/python').exists()
        return {'PackageSourcesSupplied': False, 'LicenseFilesVerified': 0}
    info = ledger['PackageSources']
    context = checkpoint / 'context'
    inventory = context / info['Inventory']
    package_ledger = inventory.parent / 'package-inputs.json'
    original = json.loads(inventory.read_text(encoding='utf8'))
    directory = output / 'licenses/python'
    manifest = json.loads((directory / 'manifest.json').read_text(encoding='utf8'))
    assert manifest['OriginalInventorySha256'] == sha(inventory) == info['OriginalInventorySha256']
    assert manifest['PackageInputsSha256'] == sha(package_ledger)
    expected = {(package['name'], license['path']): license['sha256']
                for package in original['packages']
                for license in package['provenance']['license_files']}
    checksums = {}
    for line in (directory / 'SHA256SUMS').read_text().splitlines():
        digest, name = line.split('  ', 1)
        assert name not in checksums
        checksums[name] = digest
    seen = set()
    psf = False
    for record in manifest['Files']:
        key = (record['Package'], record['OriginalPath'])
        assert key in expected and key not in seen
        seen.add(key)
        path = (directory / record['Path']).resolve()
        assert path.is_relative_to(directory.resolve()) and path.is_file()
        assert sha(path) == record['Sha256'] == expected[key] == checksums.pop(record['Path'])
        assert path.stat().st_size == record['Bytes']
        assert path.read_bytes() == (inventory.parent / record['OriginalPath']).read_bytes()
        psf |= record['Package'] == 'cpython-stdlib'
    assert checksums.pop('manifest.json') == sha(directory / 'manifest.json')
    assert seen == expected.keys() and not checksums and psf
    package_records = dict(line.split('  ', 1)[::-1] for line in evidence.read_text().splitlines())
    assert package_records[info['Inventory']] == sha(inventory)
    assert package_records[str(Path(info['Inventory']).parent / 'package-inputs.json').replace('\\', '/')] == sha(package_ledger)
    assert package_records['/out/licenses/python/SHA256SUMS'] == sha(directory / 'SHA256SUMS')
    return {'PackageSourcesSupplied': True, 'LicenseFilesVerified': len(seen),
            'CpythonPsfLicenseVerified': psf, 'InventorySha256': sha(inventory),
            'ManifestSha256': sha(directory / 'manifest.json')}


if __name__ == '__main__':
    main()

