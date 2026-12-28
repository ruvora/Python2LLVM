from pathlib import Path
import hashlib
import json
import os
import subprocess
import sys

root = Path(__file__).parent
source = root / 'compat_concrete_iterators.py'
data = source.read_text(encoding='utf-8').replace('\r\n', '\n')
result = subprocess.run([sys.executable, '-S', str(source)], capture_output=True, encoding='utf-8', env=dict(os.environ, PYTHONIOENCODING='utf-8'), check=True)
assert not result.stderr
record = dict(reference_version=sys.version,cases=[dict(name='native_api', source_sha256=hashlib.sha256(data.encode()).hexdigest(),stdout=result.stdout.replace('\r\n','\n'))])
(root / 'compat_concrete_iterators-python314.json').write_text(json.dumps(record,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
