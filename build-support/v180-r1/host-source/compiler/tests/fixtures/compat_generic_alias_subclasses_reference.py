from pathlib import Path
import hashlib,json,os,subprocess,sys
root=Path('compiler/tests/fixtures')
cases=[]
for name,filename in [('native_api','compat_generic_alias_subclasses.py'),('original_module','compat_original_callable_generic_alias.py')]:
 source=root/filename
 output=subprocess.run([sys.executable,'-S',str(source)],capture_output=True,encoding='utf-8',env=dict(os.environ,PYTHONIOENCODING='utf-8'),check=True)
 assert not output.stderr
 row=dict(name=name,source_sha256=hashlib.sha256(source.read_text(encoding='utf-8').replace('\r\n','\n').encode()).hexdigest(),stdout=output.stdout.replace('\r\n','\n'))
 if name=='original_module': row['module_sha256']=hashlib.sha256((root/'original_callable_generic_alias314.py').read_bytes()).hexdigest()
 cases.append(row)
(root/'compat_generic_alias_subclasses-python314.json').write_text(json.dumps(dict(reference_version=sys.version,cases=cases),ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
