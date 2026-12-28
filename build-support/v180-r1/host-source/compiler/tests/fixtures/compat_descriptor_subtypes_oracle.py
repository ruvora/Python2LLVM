"""Developer CPython oracle; no generated native application imports this."""
from pathlib import Path
import hashlib,json,subprocess,sys
root=Path(__file__).resolve().parent/'compat_descriptor_subtypes';cases=[]
for directory in sorted(root.iterdir()):
    if not directory.is_dir():continue
    sources={p.relative_to(directory).as_posix():hashlib.sha256(p.read_text(encoding='utf8').replace('\r\n','\n').encode()).hexdigest() for p in sorted(directory.rglob('*.py'))}
    result=subprocess.run([sys.executable,'-B',str(directory/'main.py')],capture_output=True)
    if result.returncode:raise RuntimeError(directory.name+': '+result.stderr.decode())
    cases.append({'name':directory.name,'sources_sha256':sources,'stdout':result.stdout.decode().replace('\r\n','\n')})
(root.parent/'compat_descriptor_subtypes-python314.json').write_text(json.dumps({'oracle':sys.version,'cases':cases},indent=2)+'\n',encoding='utf8')
