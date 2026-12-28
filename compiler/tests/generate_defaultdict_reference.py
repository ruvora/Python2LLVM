"""Developer-only pinned source golden for native defaultdict (no runtime Python)."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

assert sys.version_info[:3] == (3, 14, 8), sys.version
root = Path(__file__).resolve().parent / 'fixtures/compat_defaultdict'
cases = []
for name in ['core', 'subclasses', 'errors']:
    project = root / name
    result = subprocess.run([sys.executable, '-B', str(project / 'main.py')], env={**os.environ, 'PYTHONIOENCODING': 'utf-8'}, capture_output=True, check=True)
    assert not result.stderr, result.stderr
    cases.append({'name': name, 'sources_sha256': {
        path.relative_to(project).as_posix(): hashlib.sha256(path.read_bytes().replace(b'\r\n', b'\n')).hexdigest()
        for path in sorted(project.rglob('*.py'))
    }, 'stdout': result.stdout.decode('utf-8').replace('\r\n', '\n')})
output = root.with_name('compat_defaultdict-python314.json')
output.write_text(json.dumps({'reference': sys.version, 'runtime_python_dependency': False, 'cases': cases}, ensure_ascii=False, indent=2) + '\n', encoding='utf-8', newline='\n')
print(hashlib.sha256(output.read_bytes()).hexdigest())
