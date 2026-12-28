"""Developer CPython oracle; never imported by a generated native program."""
from pathlib import Path
import hashlib
import json
import subprocess
import sys

root = Path(__file__).resolve().parent / 'compat_getset_descriptors'
cases = []
for directory in sorted(root.iterdir()):
    if not directory.is_dir():
        continue
    sources = {
        path.relative_to(directory).as_posix(): hashlib.sha256(
            path.read_text(encoding='utf8').replace('\r\n', '\n').encode()
        ).hexdigest()
        for path in sorted(directory.rglob('*.py'))
    }
    result = subprocess.run(
        [sys.executable, '-B', str(directory / 'main.py')], capture_output=True
    )
    if result.returncode or result.stderr:
        raise RuntimeError(directory.name + ': ' + result.stderr.decode())
    cases.append({
        'name': directory.name,
        'sources_sha256': sources,
        'stdout': result.stdout.decode().replace('\r\n', '\n'),
    })
(root.parent / 'compat_getset_descriptors-python314.json').write_text(
    json.dumps({'oracle': sys.version, 'cases': cases}, indent=2) + '\n',
    encoding='utf8',
)

