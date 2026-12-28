//! Bound rustc's live AST/HIR to native module batches. All original functions
//! are compiled; the final executable registers the same native initializers.
use super::*;
use crate::compat_codegen::{CompatProgram, ProjectEmission};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Prepared {
    pub arguments: Vec<String>,
    pub emission: ProjectEmission,
    pub receipt: PathBuf,
}
fn source_ids(program:&CompatProgram)->Vec<usize> {
    program.graph.as_ref().map(|graph|graph.modules.iter().filter(|m|
        m.native_provider.is_none() && m.kind != crate::package_sources::SourceKind::Namespace
    ).map(|m|m.id).collect()).unwrap_or_default()
}
pub(super) fn batch_size(program:&CompatProgram)->Result<Option<usize>,String> {
    let count=source_ids(program).len();
    if let Some(value)=std::env::var_os("PYRUSTC_COMPAT_BATCH_SIZE") {
        let value=value.to_str().ok_or("PYRUSTC_COMPAT_BATCH_SIZE must be an integer")?
            .parse::<usize>().map_err(|_|"PYRUSTC_COMPAT_BATCH_SIZE must be an integer")?;
        return Ok((value!=0 && count!=0).then_some(value));
    }
    Ok((count>64).then_some(16))
}
fn library_arguments(root:&[String], name:&str, output:&Path, metadata_only:bool)->Vec<String> {
    let mut result=Vec::new();
    let mut index=0;
    while index<root.len() {
        let argument=&root[index];
        if argument=="-o" {index+=2;continue;}
        if argument.starts_with("--crate-name=") || argument.starts_with("--crate-type=") || argument.starts_with("--emit=") {
            index+=1;continue;
        }
        result.push(argument.clone());index+=1;
    }
    result.extend([
        format!("--crate-name={name}"), "--crate-type=rlib".into(),
        format!("--emit={}",if metadata_only{"metadata"}else{"link"}),
        "-o".into(),output.display().to_string(),
    ]);
    if !metadata_only {
        // The entrypoint links these private archives without cross-crate LTO.
        result.push("-Cembed-bitcode=no".into());
    }
    result
}

fn hash_artifact(path: &Path, trace: bool) -> Result<(String, u64), String> {
    let started = std::time::Instant::now();
    let (digest, bytes) = crate::package_sources::sha256_file_size(path)?;
    if trace {
        eprintln!(
            "pyrustc-phase artifact-sha256 {:.3}s bytes={bytes} path={}",
            started.elapsed().as_secs_f64(),
            path.display()
        );
    }
    Ok((digest, bytes))
}
pub(super) fn prepare(
    program:&CompatProgram, size:usize, root_arguments:&[String], target:&str,
    optimize:bool, metadata_only:bool, trace:bool,
)->Result<Prepared,String> {
    static NEXT:AtomicU64=AtomicU64::new(0);
    let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
    let directory=std::env::temp_dir().join(format!("pyrustc-native-modules-{}-{stamp}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
    std::fs::create_dir(&directory).map_err(|e|format!("cannot prepare native module directory {}: {e}",directory.display()))?;
    let ids=source_ids(program);
    let total=ids.len().div_ceil(size);
    let graph=program.graph.as_ref().expect("module partition requires a source graph");
    let mut records=Vec::new();
    let mut initializer_crates=BTreeMap::new();
    let mut arguments=vec!["-L".into(),format!("dependency={}",directory.display())];
    let mut ledger=serde_json::json!({
        "SchemaVersion":1,"Scope":"Rust AOT module compilation receipts; no application execution",
        "OriginalFrameworksExecuted":false,"Target":target,"Optimize":optimize,
        "MetadataOnly":metadata_only,"BatchSize":size,"ModuleCount":ids.len(),
        "BatchesComplete":false,"EntrypointCompiled":false,"Batches":[],
    });
    let manifest=directory.join("manifest.json");
    let save=|ledger:&serde_json::Value|->Result<(),String>{
        std::fs::write(&manifest,serde_json::to_vec_pretty(ledger).map_err(|e|e.to_string())?).map_err(|e|e.to_string())
    };
    save(&ledger)?;
    for (index,chunk) in ids.chunks(size).enumerate() {
        let name=format!("pyrustc_native_modules_{}_{}",std::process::id(),index);
        let output=directory.join(format!("lib{name}.{}",if metadata_only{"rmeta"}else{"rlib"}));
        let mut options=library_arguments(root_arguments,&name,&output,metadata_only);
        if trace {options.push("-Ztime-passes".into());eprintln!("pyrustc-phase module-batch {}/{total} modules={}",index+1,chunk.len());}
        let started=std::time::Instant::now();
        let callback=PythonCompiler {
            program:crate::frontend::analyze("pass\n",&program.filename).map_err(|e|format!("cannot prepare native module batch: {e:?}"))?,
            compat:Some(program.clone()),lowering_error:None,trace_phases:trace,started,
            emission:ProjectEmission::Modules(chunk.iter().copied().collect()),
        };
        run_compiler(&options,callback).map_err(|error|format!("native module batch {}/{total} failed: {error}; receipts {}",index+1,manifest.display()))?;
        let (digest, bytes) = hash_artifact(&output, trace)?;
        records.push(serde_json::json!({
            "Crate":name,"Artifact":output,"Sha256":digest,
            "Bytes":bytes,"Seconds":started.elapsed().as_secs_f64(),
            "Modules":chunk.iter().map(|id| {let m=graph.modules.iter().find(|m|m.id==*id).expect("selected source module exists");serde_json::json!({"Id":id,"Name":m.name,"Filename":m.path,"SourceSha256":m.source_sha256})}).collect::<Vec<_>>(),
        }));
        for id in chunk {initializer_crates.insert(*id,name.clone());}
        arguments.extend(["--extern".into(),format!("{name}={}",output.display())]);
        ledger["Batches"]=serde_json::json!(records);save(&ledger)?;
    }
    ledger["BatchesComplete"]=true.into();save(&ledger)?;
    if trace {eprintln!("pyrustc-phase module-batches-done receipts={}",manifest.display());}
    Ok(Prepared{arguments,emission:ProjectEmission::Entrypoint(initializer_crates),receipt:manifest})
}

pub(super) fn finish(receipt:&Path,output:&Path,result:&Result<(),String>,trace:bool)->Result<(),String> {
    let bytes=std::fs::read(receipt).map_err(|e|e.to_string())?;
    let mut ledger:serde_json::Value=serde_json::from_slice(&bytes).map_err(|e|e.to_string())?;
    ledger["EntrypointCompiled"]=result.is_ok().into();
    ledger["Output"]=output.display().to_string().into();
    if result.is_ok() {
        if output.is_file() {
            let (digest, bytes) = hash_artifact(output, trace)?;
            ledger["OutputSha256"]=digest.into();
            ledger["OutputBytes"]=bytes.into();
            ledger["OutputArtifactEmitted"]=true.into();
        }else if ledger["MetadataOnly"]==true {
            // rustc may check a binary crate without serializing metadata.
            ledger["OutputArtifactEmitted"]=false.into();
        }else {return Err("native compilation completed without its program artifact".into());}
    }else if let Err(error)=result {ledger["Diagnostic"]=error.clone().into();}
    std::fs::write(receipt,serde_json::to_vec_pretty(&ledger).map_err(|e|e.to_string())?).map_err(|e|e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_flags_preserve_target_dependencies_and_optimization() {
        let original=vec!["pyrustc","pyrustc-input.py","--crate-name=pyrustc_app","--extern","rt=runtime.rlib","--target=test-target","-O","--emit=metadata","-o","original.rmeta"].into_iter().map(str::to_owned).collect::<Vec<_>>();
        let args=library_arguments(&original,"native_batch",Path::new("batch.rmeta"),true);
        assert!(!args.iter().any(|a|a=="original.rmeta"||a=="--crate-name=pyrustc_app"));
        for expected in ["--crate-name=native_batch","--crate-type=rlib","--emit=metadata","--target=test-target","-O","rt=runtime.rlib"] {assert!(args.iter().any(|a|a==expected));}
        assert_eq!(args.iter().filter(|a|a.as_str()=="-o").count(),1);
        assert!(!args.iter().any(|arg| arg == "-Cembed-bitcode=no"));
        let link = library_arguments(&original, "native_batch", Path::new("libnative_batch.rlib"), false);
        assert!(link.iter().any(|arg| arg == "--emit=link"));
        assert!(link.iter().any(|arg| arg == "-Cembed-bitcode=no"));
    }
}
