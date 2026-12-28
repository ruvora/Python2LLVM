"""Compile original platform fixture, hide its source, and compare native debug/O.

CPython is only the build-time reference process. Native apps run with empty
PATH and without PYTHONHOME/PYTHONPATH. This is not a framework support gate.
"""
import argparse,hashlib,json,os,subprocess,sys
from pathlib import Path
from datetime import datetime,timezone
ROOT=Path(__file__).resolve().parents[1]
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
def invoke(args,**kwargs):
    completed=subprocess.run([str(a)for a in args],capture_output=True,text=True,encoding='utf8',errors='replace',timeout=180,**kwargs)
    return dict(Command=[str(a)for a in args],ExitCode=completed.returncode,Stdout=completed.stdout.replace('\r\n','\n'),Stderr=completed.stderr.replace('\r\n','\n'))
def main():
    p=argparse.ArgumentParser();p.add_argument('--compiler',type=Path,required=True);p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/platform-source');p.add_argument('--inventory',type=Path);a=p.parse_args();assert sys.implementation.name=='cpython'and sys.version_info[:2]==(3,14)
    out=a.output.resolve();out.mkdir(parents=True,exist_ok=True);project=out/'project';project.mkdir(exist_ok=True);cwd=out/'empty-cwd';cwd.mkdir(exist_ok=True)
    source=ROOT/'compiler/tests/fixtures/compat_formatting/platform.py';stage=project/'main.py';stage.write_bytes(source.read_bytes());compiler=a.compiler.resolve();builds=[]
    reference=invoke([sys.executable,'-I','-S',stage],cwd=cwd,env=dict(os.environ,PYTHONIOENCODING='utf-8'));assert reference['ExitCode']==0,reference
    for optimize in(False,True):
        exe=out/('app-opt.exe'if optimize else'app-debug.exe')
        build=invoke([compiler,'build',stage,'--compat-native','-o',exe]+(['-O']if optimize else[]));build['Binary']=str(exe);builds.append(build);assert build['ExitCode']==0,build
    hidden=project/'main.hidden';stage.replace(hidden)
    env=dict(os.environ,PATH='');env.pop('PYTHONHOME',None);env.pop('PYTHONPATH',None);runs=[]
    for build in builds:
        exe=Path(build['Binary']);run=invoke([exe],cwd=cwd,env=env);run.update(BinarySha256=sha(exe),SourceHidden=not stage.exists(),EmptyPath=True,MatchedReference=run['ExitCode']==0 and run['Stdout']==reference['Stdout'] and run['Stderr']=='');runs.append(run)
    probe=None
    if a.inventory:
        os_source=project/'os_main.py';os_source.write_text('import os\nprint(os.name)\n',encoding='utf8');probe=invoke([compiler,'check',os_source,'--compat-native','--package-sources',a.inventory.resolve()]);probe['Meaning']='Compile-check of original pinned os.py and dependencies; successful app initialization is a separate gate';probe['ApplicationExecuted']=False
    result=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),Python=sys.version,Platform=sys.platform,CompilerSha256=sha(compiler),SourceSha256=sha(source),CargoLockSha256=sha(ROOT/'Cargo.lock'),Reference=reference,Builds=builds,Runs=runs,Passed=sum(r['MatchedReference']for r in runs),Failed=sum(not r['MatchedReference']for r in runs),OriginalOsProbe=probe,NativeFrameworkExecutionDemonstrated=False)
    (out/'result.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf8');print(f"Native platform source: {result['Passed']} passed, {result['Failed']} failed")
    for run in runs:
        if not run['MatchedReference']:print(json.dumps(run))
    if probe:print('Original os.py check:',probe['ExitCode'],probe['Stderr'][:1500])
    raise SystemExit(bool(result['Failed']))
if __name__=='__main__':main()
