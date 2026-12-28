"""Developer-only CPython 3.14 oracle; never used by native applications."""
import hashlib
import json
import pathlib
import subprocess
import sys

root = pathlib.Path(__file__).resolve().parent
cases = []
for name in ('basic', 'errors', 'conversions'):
    source = root / name / 'main.py'
    result = subprocess.run([sys.executable, '-I', '-B', str(source)], capture_output=True, text=True, encoding='utf-8')
    if result.returncode or result.stderr:
        raise RuntimeError((name, result.returncode, result.stderr))
    content = source.read_text(encoding='utf-8').replace('\r\n', '\n')
    cases.append({'name': name, 'sources_sha256': {'main.py': hashlib.sha256(content.encode()).hexdigest()}, 'stdout': result.stdout.replace('\r\n', '\n')})
(root.parent / 'compat_thread_locks-python314.json').write_text(json.dumps({'oracle': sys.version, 'cases': cases}, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
