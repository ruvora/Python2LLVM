"""Build the shipped examples through an installed Native or Hybrid CLI."""

import argparse
from http.client import HTTPConnection
import json
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parents[2]


def build(compiler, project, output):
    config = project / 'pyrustc.toml'
    subprocess.run([compiler, 'check', '--project', config], check=True)
    subprocess.run([compiler, 'build', '--project', config, '-o', output], check=True)


def check_service(binary, route, expected):
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    with subprocess.Popen([binary, '--listen', f'127.0.0.1:{port}']) as server:
        try:
            deadline = time.monotonic() + 5
            while server.poll() is None:
                connection = HTTPConnection('127.0.0.1', port, timeout=2)
                try:
                    connection.request('GET', route)
                    response = connection.getresponse()
                    assert response.status == 200, (route, response.status)
                    actual = json.loads(response.read())
                    assert actual == expected, (route, actual, expected)
                    return
                except ConnectionRefusedError:
                    if time.monotonic() >= deadline:
                        raise
                    time.sleep(0.02)
                finally:
                    connection.close()
            raise RuntimeError(f'{binary.name} stopped with exit code {server.returncode}')
        finally:
            if server.poll() is None:
                server.terminate()
                try:
                    server.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('compiler', type=Path, help='installed pyrustc CLI')
    parser.add_argument('--hybrid', action='store_true', help='compile hello in the Hybrid profile too')
    parser.add_argument('--services', action='store_true', help='compile and check both FastAPI services')
    args = parser.parse_args()
    compiler = args.compiler.resolve()
    with tempfile.TemporaryDirectory() as temporary:
        directory = Path(temporary)
        hello = ROOT / 'examples/hello'
        build(compiler, hello, directory / 'hello')
        assert subprocess.check_output([directory / 'hello'], text=True).strip() == '42'
        if args.hybrid:
            hybrid = directory / 'hybrid-input'
            shutil.copytree(hello, hybrid)
            config = hybrid / 'pyrustc.toml'
            config.write_text(config.read_text().replace('profile = "native"', 'profile = "hybrid"'))
            build(compiler, hybrid, directory / 'hybrid-hello')
            assert subprocess.check_output([directory / 'hybrid-hello'], text=True).strip() == '42'
        if args.services:
            service_cases = (
                ('order-service', '/health', {'ok': True, 'framework': 'fastapi'}),
                ('inventory-service', '/stock/notebook', {'sku': 'notebook', 'available': 5}),
            )
            for example, route, expected in service_cases:
                build(compiler, ROOT / 'examples' / example, directory / example)
                check_service(directory / example, route, expected)
    print('Example smoke checks passed.')


if __name__ == '__main__':
    main()
