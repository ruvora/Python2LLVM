#![feature(rustc_private)]
mod support_compat_reference;
use std::{fs,path::PathBuf,process::{Command,Output,Stdio},sync::atomic::{AtomicU64,Ordering},time::{Duration,Instant}};
fn deadline(command:&mut Command)->Output {
    let mut child=command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();let until=Instant::now()+Duration::from_secs(180);
    loop {if child.try_wait().unwrap().is_some(){return child.wait_with_output().unwrap();}if Instant::now()>=until{let _=child.kill();panic!("native literal test exceeded deadline");}std::thread::sleep(Duration::from_millis(10));}
}
#[test]
fn large_pure_data_matches_python_and_preserves_mutation_without_source_files() {
    static NEXT:AtomicU64=AtomicU64::new(0);
    let root:PathBuf=std::env::temp_dir().join(format!("pyrustc-literal-data-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));
    fs::create_dir_all(&root).unwrap();let source=root.join("main.py");
    let rows=(0..256).map(|i|format!("[{i},1267650600228229401496703205376,-0.0,b'\\x00\\xff','row-{i}',None]")).collect::<Vec<_>>().join(",");
    let program=format!("def build():\n return [{rows}]\na=build()\nb=build()\na[0][0]=99\nprint(len(a),a[255][0],a[0][0],b[0][0],a is b,a[0] is b[0],format(a[3][2],'.1f'),b[6][3],b[4][4],a[5][1]==(1<<100))\n");
    fs::write(&source,&program).unwrap();
    let expected="256 255 99 0 False False -0.0 b'\\x00\\xff' row-4 True\n";
    let explicit=std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
    let reference=||{let mut c=Command::new(explicit.as_deref().unwrap_or_else(||std::ffi::OsStr::new(if cfg!(windows){"py"}else{"python3"})));if cfg!(windows)&&explicit.is_none(){c.arg("-3.14");}c};
    if support_compat_reference::available(&mut reference()) {let out=deadline(reference().arg("-B").arg(&source));assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));assert_eq!(String::from_utf8(out.stdout).unwrap().replace("\r\n","\n"),expected);}else{assert!(explicit.is_none());}
    let mut paths=Vec::new();
    for (name,optimized,data) in [("baseline",true,"0"),("data",false,"1"),("optimized",true,"1")] {
        let path=root.join(if cfg!(windows){format!("{name}.exe")}else{name.into()});
        let mut command=Command::new(env!("CARGO_BIN_EXE_pyrustc"));command.arg("build").arg(&source).arg("--compat-native").arg("-o").arg(&path).env("PYRUSTC_COMPAT_LITERAL_DATA",data).env_remove("PYRUSTC_TRACE_PHASES");if optimized{command.arg("-O");}
        let out=deadline(&mut command);assert!(out.status.success(),"{}",String::from_utf8_lossy(&out.stderr));paths.push(path);
    }
    fs::rename(&source,root.join("hidden-source.py")).unwrap();
    for path in paths {let out=deadline(Command::new(&path).env("PATH","").env_remove("PYTHONHOME").env_remove("PYTHONPATH"));assert!(out.status.success(),"{}: {}",path.display(),String::from_utf8_lossy(&out.stderr));assert!(out.stderr.is_empty());assert_eq!(String::from_utf8(out.stdout).unwrap().replace("\r\n","\n"),expected);}
    fs::remove_dir_all(root).unwrap();
}
