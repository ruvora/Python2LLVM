"""Measure one native compiler process; does not execute its application."""
from __future__ import annotations
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import time

def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def windows_counters(process):
    if os.name != 'nt':
        return {}
    class Memory(ctypes.Structure):
        _fields_ = [('cb',ctypes.c_uint32),('faults',ctypes.c_uint32)] + [
            (name,ctypes.c_size_t) for name in ('peak','working','peak_paged','paged','peak_nonpaged','nonpaged','pagefile','peak_pagefile')]
    class FileTime(ctypes.Structure):
        _fields_ = [('low',ctypes.c_uint32),('high',ctypes.c_uint32)]
    memory = Memory(); memory.cb = ctypes.sizeof(memory)
    handle = ctypes.c_void_p(int(process._handle))
    psapi = ctypes.WinDLL('psapi',use_last_error=True)
    get_memory = psapi.GetProcessMemoryInfo
    get_memory.argtypes = [ctypes.c_void_p,ctypes.POINTER(Memory),ctypes.c_uint32]
    get_memory.restype = ctypes.c_int
    result = {}
    if get_memory(handle,ctypes.byref(memory),memory.cb):
        result['ObservedPeakWorkingSetBytes'] = memory.peak
    kernel = ctypes.WinDLL('kernel32',use_last_error=True)
    get_times = kernel.GetProcessTimes
    get_times.argtypes = [ctypes.c_void_p] + [ctypes.POINTER(FileTime)] * 4
    get_times.restype = ctypes.c_int
    values = [FileTime() for _ in range(4)]
    if get_times(handle,*(ctypes.byref(v) for v in values)):
        result['CpuSeconds'] = sum((v.high << 32) | v.low for v in values[2:]) / 10_000_000
    return result

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--compiler',type=Path,required=True)
    parser.add_argument('--lib-dir',type=Path,required=True)
    parser.add_argument('--source',type=Path,required=True)
    parser.add_argument('--package-sources',type=Path)
    parser.add_argument('--include-module', action='append', default=[])
    parser.add_argument('--out',type=Path,required=True)
    parser.add_argument('--timeout',type=float,default=900)
    parser.add_argument('--build',action='store_true')
    parser.add_argument('--optimize',action='store_true')
    parser.add_argument('--literal-data',choices=('0','1'),default='1')
    args = parser.parse_args()
    compiler = args.compiler.resolve(strict=True); source = args.source.resolve(strict=True)
    compiler_digest = sha(compiler); source_digest = sha(source)
    libraries = args.lib_dir.resolve(strict=True); destination = args.out.resolve()
    destination.mkdir(parents=True,exist_ok=False)
    artifact = destination / ('app.exe' if os.name == 'nt' else 'app')
    command = [str(compiler),'build' if args.build else 'check',str(source),'--compat-native']
    if args.build:
        command += ['-o',str(artifact)]
    if args.optimize:
        command += ['-O']
    if args.package_sources is not None:
        command += ['--package-sources',str(args.package_sources.resolve(strict=True))]
    for module in args.include_module:
        command += ['--include-module', module]
    env = dict(os.environ)
    env.pop('PYTHONHOME',None); env.pop('PYTHONPATH',None)
    env['PYRUSTC_LIB_DIR'] = str(libraries)
    env['PYRUSTC_COMPAT_LITERAL_DATA'] = args.literal_data
    env['PYRUSTC_TRACE_PHASES'] = '1'
    if os.name == 'nt':
        rustup = Path(env.get('RUSTUP_HOME',str(Path.home()/'.rustup')))
        pinned = rustup/'toolchains/nightly-2026-12-03-x86_64-pc-windows-gnu'
        env['PATH'] = os.pathsep.join([str(pinned/'bin'),str(pinned/'lib/rustlib/x86_64-pc-windows-gnu/bin'),env.get('PATH','')])
    metrics = {}; timed_out = False; started = time.perf_counter()
    with (destination/'compiler.log').open('wb') as log:
        process = subprocess.Popen(command,env=env,stdout=log,stderr=subprocess.STDOUT)
        while True:
            for key,value in windows_counters(process).items():
                metrics[key] = max(metrics.get(key,0),value)
            if process.poll() is not None:
                break
            if time.perf_counter()-started >= args.timeout:
                timed_out = True; process.kill(); process.wait(); break
            time.sleep(.1)
        after_exit = windows_counters(process)
        for key,value in after_exit.items():
            metrics[key] = max(metrics.get(key,0),value)
    elapsed = time.perf_counter()-started
    result = {
        'Scope':'single native compiler measurement; application not executed',
        'ApplicationExecuted':False,'Compiler':str(compiler),'CompilerSha256':compiler_digest,
        'Source':str(source),'SourceSha256':source_digest,'RuntimeLibraryDirectory':str(libraries),
        'Command':command,'LiteralData':args.literal_data,'Optimize':args.optimize,
        'ElapsedSeconds':elapsed,'ExitCode':process.returncode,'TimedOut':timed_out,
        'CompilePassed':process.returncode == 0 and not timed_out,
        'MemoryCounterAfterExitAvailable':'ObservedPeakWorkingSetBytes' in after_exit,
        **metrics,
        'LogSha256':sha(destination/'compiler.log'),
        'CompilerUnchanged':sha(compiler) == compiler_digest,
        'SourceUnchanged':source.is_file() and sha(source) == source_digest,
    }
    result['CompilePassed'] = result['CompilePassed'] and result['CompilerUnchanged'] and result['SourceUnchanged']
    if artifact.is_file():
        result['ArtifactSha256'] = sha(artifact)
    if args.package_sources is not None:
        result['PackageInventorySha256'] = sha(args.package_sources.resolve())
    (destination/'result.json').write_text(json.dumps(result,indent=2)+'\n',encoding='utf8')
    print(json.dumps(result,indent=2))

if __name__ == '__main__':
    main()
