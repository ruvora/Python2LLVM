"""Regenerate the independent CPython 3.14 native _operator API oracle."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

assert sys.implementation.name == 'cpython' and sys.version_info[:2] == (3, 14)
import tempfile
import shutil
root = Path(__file__).parent
cases = []
for name, filename, original in [('native_api','compat_list_subclasses.py',False),('original_module','compat_django_regex_lists.py',True)]:
    source = (root/filename).read_bytes().replace(b'\r\n', b'\n')
    with tempfile.TemporaryDirectory() as folder:
        main = Path(folder)/'main.py'
        main.write_bytes(source)
        record = {'name':name,'source_sha256':hashlib.sha256(source).hexdigest()}
        if original:
            module=(root/'original_django_regex_lists.py').read_bytes()
            (Path(folder)/'original_django_lists.py').write_bytes(module)
            record['module_sha256']=hashlib.sha256(module).hexdigest()
        result = subprocess.run([sys.executable, '-S', '-B', str(main)], capture_output=True, env={**os.environ, "PYTHONIOENCODING": "utf-8"})
        assert result.returncode == 0, result.stderr
        assert not result.stderr, result.stderr
        record['stdout']=result.stdout.decode('utf8').replace('\r\n', '\n')
        cases.append(record)
print(json.dumps({'reference_version':sys.version,'cases':cases},indent=2))
