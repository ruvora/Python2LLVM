"""Regenerate the independent CPython 3.14 native starmap API oracle."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys

assert sys.implementation.name == 'cpython' and sys.version_info[:2] == (3, 14)
path = Path(__file__).with_name('compat_starmap.py')
source = path.read_bytes().replace(b'\r\n', b'\n')
result = subprocess.run([sys.executable, '-B', str(path)], capture_output=True)
assert result.returncode == 0, result.stderr
assert not result.stderr, result.stderr
print(json.dumps({'reference_version': sys.version, 'cases': [{'name': 'native_api', 'source_sha256': hashlib.sha256(source).hexdigest(), 'stdout': result.stdout.decode('utf8').replace('\r\n', '\n')}]}, indent=2))


