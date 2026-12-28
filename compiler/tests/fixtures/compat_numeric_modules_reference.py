from pathlib import Path
import hashlib,json,os,subprocess,sys,tempfile
root=Path('compiler/tests/fixtures')
modules={'articles/__init__.py':"print('articles-init')\n",'articles/migrations/__init__.py':"print('migrations-init')\nmarker = 42\n",'articles/migrations/0001_initial.py':"print('first-init')\nvalue = 41\ndef label():\n    return __name__\n",'articles/migrations/0002_seed_article.py':"from . import marker\nprint('second-init')\nvalue = marker\n",'123.py':"print('top-init')\nvalue = 43\n"}
source=(root/'compat_numeric_modules.py').read_text(encoding='utf-8').replace('\r\n','\n')
with tempfile.TemporaryDirectory(prefix='pyrustc-numeric-reference-') as temporary:
 base=Path(temporary)
 (base/'main.py').write_text(source,encoding='utf-8')
 for name,text in modules.items():
  path=base/name;path.parent.mkdir(parents=True,exist_ok=True);path.write_text(text,encoding='utf-8')
 output=subprocess.run([sys.executable,'-S',str(base/'main.py')],capture_output=True,encoding='utf-8',env=dict(os.environ,PYTHONIOENCODING='utf-8'),check=True)
 assert not output.stderr
record=dict(reference_version=sys.version,source_sha256=hashlib.sha256(source.encode()).hexdigest(),modules={name:dict(source=text,sha256=hashlib.sha256(text.encode()).hexdigest()) for name,text in modules.items()},stdout=output.stdout.replace('\r\n','\n'))
(root/'compat_numeric_modules-python314.json').write_text(json.dumps(record,indent=2)+'\n',encoding='utf-8')
