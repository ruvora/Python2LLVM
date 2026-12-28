"""Developer reference only; generated native programs never invoke Python."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
assert sys.implementation.name == 'cpython' and sys.version_info[:2] == (3,14)
root=Path(__file__).resolve().parent/'compat_function_type'
cases=[]
for source in sorted(root.glob('*.py')):
    result=subprocess.run([sys.executable,'-I','-S',source],capture_output=True)
    assert result.returncode==0 and not result.stderr,(source,result.stderr)
    cases.append({'name':source.stem,'file':source.name,'source_sha256':hashlib.sha256(source.read_text(encoding='utf8').replace('\r\n','\n').encode()).hexdigest(),'stdout':result.stdout.decode('utf8').replace('\r\n','\n')})
(root.parent/'compat_function_type-python314.json').write_text(json.dumps({'oracle':sys.version,'cases':cases},indent=2)+'\n',encoding='utf8')
print(f'FunctionType golden: {len(cases)} cases')
