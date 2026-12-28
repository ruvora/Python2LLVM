"""Send reference-app requests over TCP to a local native Linux image."""
from __future__ import annotations

import argparse
import csv
from datetime import datetime, timezone
import hashlib
import http.client
import io
import json
from pathlib import Path
import subprocess
import time
import uuid

DJANGO_PROJECT = Path('compat/web/apps/django_reference')

def docker(*args):
    completed = subprocess.run(['docker', *map(str, args)], capture_output=True, timeout=60)
    if completed.returncode:
        raise RuntimeError(completed.stderr.decode('utf-8', 'replace'))
    return completed.stdout


def readonly_mount(source, destination):
    specification = io.StringIO(newline='')
    csv.writer(specification, lineterminator='').writerow([
        'type=bind', f'source={source.resolve(strict=True)}', f'target={destination}', 'readonly'])
    return ('--mount', specification.getvalue())


def check_http(port, framework, observations, cases):
    def request(method, path, status, data=None):
        connection = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
        payload = None if data is None else json.dumps(data, ensure_ascii=False).encode('utf-8')
        headers = {} if payload is None else {'Content-Type': 'application/json'}
        try:
            connection.request(method, path, body=payload, headers=headers)
            response = connection.getresponse()
            observation = dict(Method=method, Path=path, Status=response.status)
            observations.append(observation)
            body = response.read()
            observation.update(Bytes=len(body), Sha256=hashlib.sha256(body).hexdigest())
            if response.status != status:
                raise AssertionError(f'{method} {path} returned {response.status}, expected {status}: {body[:1500]!r}')
            return response.headers, body
        finally:
            connection.close()

    health = '/health' if framework == 'fastapi' else '/health/'
    headers, body = request('GET', health, 200)
    assert json.loads(body) == {'ok': True, 'framework': framework}
    if framework == 'fastapi':
        assert headers['x-reference-framework'] == 'fastapi'
    else:
        assert headers['x-reference-trace'] == 'outer-before,inner-before,view,inner-after,outer-after'
    cases.append('routing-and-middleware')
    request('GET', '/not-found', 404)
    cases.append('missing-route')

    if framework == 'fastapi':
        headers, _ = request('POST', health, 405)
        assert 'GET' in headers['allow']
        _, body = request('POST', '/v1/items/7?q=example', 200,
                          {'title': '  Example  ', 'price': '12.50', 'details': {'labels': ['한글', 'rust']}})
        assert json.loads(body) == {'name': 'Example', 'price': '12.50', 'quantity': 1, 'labels': ['한글', 'rust']}
        _, body = request('POST', '/v1/items/7', 422, {'title': ' ', 'price': '-1', 'unexpected': True})
        assert {tuple(error['loc']) for error in json.loads(body)['detail']} == {
            ('body', 'title'), ('body', 'price'), ('body', 'unexpected')}
        cases.append('pydantic-model-and-errors')
        _, body = request('GET', '/openapi.json', 200)
        schema = json.loads(body)
        assert 'Item' in schema['components']['schemas'] and '/v1/items/{item_id}' in schema['paths']
        cases.append('openapi')
        _, body = request('GET', '/stream', 200)
        assert body == b'first\nsecond\nthird\n'
        headers, body = request('GET', '/headers', 200)
        assert body == b'\x00\xff' and len(headers.get_all('set-cookie') or []) == 2
        cases.append('stream-and-binary-response')
    else:
        _, body = request('GET', '/api/articles/', 200)
        assert any(item['slug'] == 'historical-seed' for item in json.loads(body)['articles'])
        cases.append('sqlite-orm-existing-database')
        _, body = request('GET', '/articles/', 200)
        assert b'Historical migration' in body
        cases.append('django-template')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--image', required=True)
    parser.add_argument('--framework', choices=['fastapi', 'django'], required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--django-database', type=Path, help='read-only SQLite fixture for the Django HTTP checks')
    parser.add_argument('--stack-bytes', type=int, help='Linux stack limit for this container test, in bytes')
    parser.add_argument('--trace-unsupported', action='store_true', help='record source lines for unsupported native operations')
    args = parser.parse_args()
    if args.django_database and args.framework != 'django':
        parser.error('--django-database requires --framework django')
    if args.stack_bytes is not None and args.stack_bytes <= 0:
        parser.error('--stack-bytes must be positive')
    args.output.mkdir(parents=True, exist_ok=False)
    name = f'pyrustc-original-{args.framework}-{uuid.uuid4().hex[:10]}'
    result = dict(Framework=args.framework, Image=args.image,
                  TestedAtUtc=datetime.now(timezone.utc).isoformat(),
                  RequestObservations=[], PassedCases=[], Passed=False)
    created = False
    try:
        image = json.loads(docker('image', 'inspect', args.image))[0]
        result['ImageId'] = image['Id']
        config = image['Config']
        assert image['Os'] == 'linux' and config['Entrypoint'] == ['/app/app']
        assert config['User'] == '65532:65532' and 'PATH=/nonexistent' in config['Env']
        audit = docker('run', '--rm', '--network', 'none', '--read-only',
                       '--entrypoint', '/bin/sh', image['Id'], '-ec',
                       'test "$PATH" = /nonexistent\n'
                       'test "$(/usr/bin/id -u)" = 65532\n'
                       'for executable in /usr/bin/python /usr/bin/python3 /usr/bin/pypy3 '
                       '/usr/local/bin/python /usr/local/bin/python3; do test ! -e "$executable"; done\n'
                       'set -- $(/usr/bin/od -An -t x1 -N 4 /app/app)\n'
                       'test "$*" = "7f 45 4c 46"\n'
                       '/usr/bin/sha256sum /app/app\n'
                       '/usr/bin/ldd /app/app').decode('utf-8').splitlines()
        result['ElfSha256'], elf_path = audit[0].split(maxsplit=1)
        assert elf_path == '/app/app'
        (args.output / 'runtime-dependencies.txt').write_text('\n'.join(audit[1:]) + '\n', encoding='utf-8')
        blocked_dependencies = ('libpython', 'rustc_driver', 'not found')
        assert not any(term in line for term in blocked_dependencies for line in audit[1:])
        resources = []
        if args.trace_unsupported:
            resources.extend(('--env', 'PYRUSTC_TRACE_UNSUPPORTED=1'))
        if args.stack_bytes is not None:
            resources.extend(('--ulimit', f'stack={args.stack_bytes}:{args.stack_bytes}'))
            result['StackLimitBytes'] = args.stack_bytes
        database = None
        if args.framework == 'django':
            resources.extend(('--env', 'DJANGO_SETTINGS_MODULE=reference_project.settings'))
            templates = Path(__file__).resolve().parents[1] / DJANGO_PROJECT / 'templates'
            resources.extend(readonly_mount(templates, f'/src/{DJANGO_PROJECT.as_posix()}/templates'))
            if args.django_database:
                database = args.django_database.resolve(strict=True)
                with database.open('rb') as fixture:
                    result['DjangoDatabaseSha256'] = hashlib.file_digest(fixture, 'sha256').hexdigest()
                resources.extend(readonly_mount(database, '/app/reference.sqlite3'))
                resources.extend(('--env', 'PYRUSTC_DJANGO_DATABASE=file:/app/reference.sqlite3?mode=ro'))
        docker('create', '--name', name, '--publish', '127.0.0.1::8000', *resources,
               image['Id'], '8000', '0.0.0.0')
        created = True
        docker('cp', name + ':/app/evidence', args.output / 'evidence')
        evidence = args.output / 'evidence'
        inputs = (evidence / 'compat-server-build-inputs.sha256').read_text().splitlines()
        bundled = {line.split(maxsplit=1)[1]: line.split(maxsplit=1)[0] for line in inputs}
        assert bundled['/out/compat-server-app'] == result['ElfSha256']
        allowed_entries = {'native_fastapi_reference.py'} if args.framework == 'fastapi' else {
            (DJANGO_PROJECT / 'native_wsgi.py').as_posix(), (DJANGO_PROJECT / 'native_asgi.py').as_posix()}
        entries = allowed_entries.intersection(bundled)
        assert len(entries) == 1, 'unexpected app entry in the compiler receipt'
        result['AppEntry'] = entries.pop()
        included_record = '/out/compat-server-included-modules.txt'
        if included_record in bundled:
            included_path = evidence / Path(included_record).name
            assert hashlib.sha256(included_path.read_bytes()).hexdigest() == bundled[included_record]
            result['IncludedModules'] = included_path.read_text().split()
        dependencies = (evidence / 'compat-server-dependencies.txt').read_text()
        assert not any(term in dependencies for term in blocked_dependencies)
        result['NativeEnvironmentVerified'] = True
        docker('start', name)
        started = time.monotonic()
        while True:
            container = json.loads(docker('inspect', name))[0]
            state = container['State']
            if not state['Running']:
                result['StartupState'] = state
                raise RuntimeError(f"native app exited before serving (exit {state['ExitCode']})")
            ports = (container['NetworkSettings']['Ports'] or {}).get('8000/tcp')
            if not ports:
                if time.monotonic() - started > 30:
                    raise TimeoutError('Docker did not publish the app port within 30 seconds')
                time.sleep(0.1)
                continue
            port = int(ports[0]['HostPort'])
            try:
                check_http(port, args.framework, result['RequestObservations'], result['PassedCases'])
                break
            except (OSError, http.client.HTTPException) as error:
                if result['RequestObservations']:
                    raise
                if time.monotonic() - started > 30:
                    raise TimeoutError('native app did not return an HTTP response within 30 seconds') from error
                time.sleep(0.1)
        docker('stop', '--timeout', '10', name)
        state = json.loads(docker('inspect', name))[0]['State']
        assert state['ExitCode'] == 0 and not state['OOMKilled'], state
        if database is not None:
            with database.open('rb') as fixture:
                result['DjangoDatabaseSha256After'] = hashlib.file_digest(fixture, 'sha256').hexdigest()
            assert result['DjangoDatabaseSha256After'] == result['DjangoDatabaseSha256']
        result.update(Passed=True, ExitCode=0)
    except Exception as error:
        result['Error'] = str(error)
        raise
    finally:
        if created:
            logs = subprocess.run(['docker', 'logs', name], capture_output=True, timeout=20)
            (args.output / 'stdout.log').write_bytes(logs.stdout)
            (args.output / 'stderr.log').write_bytes(logs.stderr)
            subprocess.run(['docker', 'rm', '-f', name], capture_output=True, timeout=20)
        (args.output / 'result.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')


if __name__ == '__main__':
    main()
