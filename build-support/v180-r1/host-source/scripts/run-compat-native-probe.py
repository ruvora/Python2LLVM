"""Execute a compiled native probe with hidden entry source and empty PATH.

This records one program execution; it does not infer framework or container
support from a compiler success or from a smaller source case.
"""
from __future__ import annotations
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time

def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--artifact',type=Path,required=True)
    parser.add_argument('--source',type=Path,required=True)
    parser.add_argument('--out',type=Path,required=True)
    parser.add_argument('--build-result',type=Path)
    parser.add_argument('--timeout',type=float,default=60)
    args=parser.parse_args()
    artifact=args.artifact.resolve(strict=True)
    source=args.source.resolve(strict=True)
    output=args.out.resolve()
    if output.exists():
        raise FileExistsError(output)
    output.parent.mkdir(parents=True,exist_ok=True)
    hidden=source.with_name(source.name+'.native-probe-hidden')
    if hidden.exists():
        raise FileExistsError(hidden)
    source_digest=sha(source)
    env=dict(os.environ,PATH='')
    env.pop('PYTHONHOME',None);env.pop('PYTHONPATH',None)
    record=dict(SchemaVersion=1,GeneratedAtUtc=datetime.now(timezone.utc).isoformat(),
        Artifact=str(artifact),ArtifactSha256=sha(artifact),EntrySource=str(source),
        EntrySourceSha256=source_digest,EmptyPath=True,PythonHomeAbsent=True,
        PythonPathAbsent=True,PackageSourcesHidden=False,
        OriginalFrameworkExecutionDemonstrated=False)
    if args.build_result:
        build=args.build_result.resolve(strict=True)
        record.update(BuildResult=str(build),BuildResultSha256=sha(build))
    source.rename(hidden)
    started=time.perf_counter()
    try:
        record['EntrySourceHidden']=not source.exists()
        try:
            completed=subprocess.run([str(artifact)],cwd=artifact.parent,env=env,
                capture_output=True,timeout=args.timeout)
            record.update(ExitCode=completed.returncode,TimedOut=False,
                Stdout=completed.stdout.decode('utf-8','replace').replace('\r\n','\n'),
                Stderr=completed.stderr.decode('utf-8','replace').replace('\r\n','\n'))
        except subprocess.TimeoutExpired as error:
            record.update(ExitCode=None,TimedOut=True,
                Stdout=(error.stdout or b'').decode('utf-8','replace'),
                Stderr=(error.stderr or b'').decode('utf-8','replace'))
    finally:
        hidden.rename(source)
        record.update(ElapsedSeconds=time.perf_counter()-started,
            EntrySourceRestored=sha(source)==source_digest)
        output.write_text(json.dumps(record,ensure_ascii=False,indent=2)+'\n',encoding='utf-8')
    print(json.dumps(record,ensure_ascii=True))

if __name__=='__main__':
    main()
