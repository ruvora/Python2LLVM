"""Compare actual native constructor/evaluator observations with CPython 3.14.
The native executable is supplied, runs with empty PATH and no Python settings,
and never invokes the reference process. Framework import success is separate.
"""
import argparse,hashlib,json,os,subprocess,sys
from datetime import datetime,timezone
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
def sha(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def run(command,env=None):
    r=subprocess.run([str(x)for x in command],capture_output=True,text=True,encoding='utf8',errors='replace',timeout=120,env=env,cwd=ROOT)
    return {'Command':[str(x)for x in command],'ExitCode':r.returncode,'Stdout':r.stdout,'Stderr':r.stderr}
def current_abi(rustc):
    result=subprocess.run([str(rustc),'-vV'],capture_output=True,timeout=30);assert result.returncode==0,result.stderr
    value=0x6c62272e07bb014262b821756295c58d
    def feed(data):
        nonlocal value
        for byte in data:value=((value^byte)*0x1000000000000000000013b)&((1<<128)-1)
        value=((value^255)*0x1000000000000000000013b)&((1<<128)-1)
    feed(result.stdout);runtime=ROOT/'web-compat-runtime'
    # Rust PathBuf::Ord is case sensitive; WindowsPath's default Python ordering
    # is case insensitive and would put build.rs before Cargo.toml.
    for file in sorted([runtime/'Cargo.toml',runtime/'build.rs',*(runtime/'src').rglob('*.rs')],key=lambda p:p.parts):
        feed(file.relative_to(runtime).as_posix().encode());feed(file.read_bytes().replace(b'\r\n',b'\n'))
    feed(b'workspace/Cargo.lock');feed((ROOT/'Cargo.lock').read_bytes().replace(b'\r\n',b'\n'))
    return f'{value:032x}'
def main():
    p=argparse.ArgumentParser();p.add_argument('--native',type=Path,required=True);p.add_argument('--rustc',type=Path,default=Path.home()/'.rustup/toolchains/nightly-2026-12-03-x86_64-pc-windows-gnu/bin/rustc.exe');p.add_argument('--output',type=Path,default=ROOT/'target/web-compat/type-parameters-interim.json');a=p.parse_args()
    assert sys.implementation.name=='cpython' and sys.version_info[:2]==(3,14)
    oracle=ROOT/'web-compat-runtime/tests/type_parameters_oracle.py';reference=run([sys.executable,'-I','-S',oracle]);assert reference['ExitCode']==0,reference
    env=dict(os.environ,PATH='');env.pop('PYTHONHOME',None);env.pop('PYTHONPATH',None)
    abi_before=current_abi(a.rustc);native=a.native.resolve();actual=run([native],env);assert actual['ExitCode']==0,actual
    expected=json.loads(reference['Stdout'])['Observed'];observed=json.loads(actual['Stdout']);rows=observed['Observed']
    keys=sorted(expected.keys()|rows.keys());diffs=[{'Case':k,'Expected':expected.get(k),'Actual':rows.get(k)}for k in keys if expected.get(k)!=rows.get(k)]
    abi_after=current_abi(a.rustc);assert observed['Abi']==abi_before==abi_after,{'Native':observed['Abi'],'SourceBefore':abi_before,'SourceAfter':abi_after,'Meaning':'Source changed or native executable needs rebuilding'}
    sources=sorted((ROOT/'web-compat-runtime/src').rglob('*.rs'))+[ROOT/'web-compat-runtime/Cargo.toml',ROOT/'web-compat-runtime/build.rs',ROOT/'Cargo.lock',oracle,ROOT/'web-compat-runtime/examples/type_parameters_corpus.rs',Path(__file__).resolve()]
    result={'SchemaVersion':1,'GeneratedAtUtc':datetime.now(timezone.utc).isoformat(),'Python':sys.version,'Platform':sys.platform,'AbiFingerprint':observed['Abi'],'NativeSha256':sha(native),'SourceSha256':{str(f.relative_to(ROOT)).replace('\\','/'):sha(f)for f in sources},'Reference':reference,'Native':actual,'EmptyPath':True,'Cases':len(keys),'Passed':len(keys)-len(diffs),'Failed':len(diffs),'Differences':diffs,'NativeFrameworkExecutionDemonstrated':False}
    a.output.parent.mkdir(parents=True,exist_ok=True);a.output.write_text(json.dumps(result,indent=2)+'\n',encoding='utf8')
    print(f"Type parameter native differential: {result['Passed']}/{result['Cases']} passed")
    for diff in diffs:print(json.dumps(diff))
    raise SystemExit(bool(diffs))
if __name__=='__main__':main()
