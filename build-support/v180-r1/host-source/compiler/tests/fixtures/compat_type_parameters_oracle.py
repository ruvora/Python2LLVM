"""Developer CPython oracle; never imported by a generated native program."""
from pathlib import Path
import hashlib,json,subprocess,sys
root=Path(__file__).resolve().parent/'compat_type_parameters'
cases=[]
for directory in sorted(root.iterdir()):
    if not directory.is_dir():continue
    sources={p.relative_to(directory).as_posix():hashlib.sha256(p.read_text(encoding='utf8').replace('\r\n','\n').encode()).hexdigest() for p in sorted(directory.rglob('*.py'))}
    result=subprocess.run([sys.executable,'-B',str(directory/'main.py')],capture_output=True)
    if result.returncode:raise RuntimeError(directory.name+': '+result.stderr.decode())
    scope='instrumented_typing_hook; not original typing support' if directory.name in ('instrumented_typing_hook','intrinsic_import_hook') else 'actual Python syntax and native runtime'
    cases.append({'name':directory.name,'sources_sha256':sources,'stdout':result.stdout.decode().replace('\r\n','\n'),'scope':scope})
(root.parent/'compat_type_parameters-python314.json').write_text(json.dumps({'oracle':sys.version,'cases':cases},indent=2)+'\n',encoding='utf8')
