#![feature(rustc_private)]
mod support_compat_reference;
use std::{fs,process::{Command,Output,Stdio},time::{Duration,Instant}};
fn execute(command:&mut Command)->Output{
    let mut child=command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let until=Instant::now()+Duration::from_secs(240);
    loop{if child.try_wait().unwrap().is_some(){return child.wait_with_output().unwrap();}if Instant::now()>=until{let _=child.kill();panic!("original datetime probe exceeded deadline");}std::thread::sleep(Duration::from_millis(10));}
}
fn normalized(output:Output)->String{
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));assert!(output.stderr.is_empty(),"{}",String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().replace("\r\n","\n")
}
#[test]
fn unchanged_original_datetime_initialization_and_date_timedelta_construction_match_cpython(){
    let root=std::env::temp_dir().join(format!("pyrustc-original-datetime-{}",std::process::id()));
    assert!(!root.exists(),"preserve earlier failed evidence: {}",root.display());
    let project=root.join("project");fs::create_dir_all(&project).unwrap();
    let reference:serde_json::Value=serde_json::from_str(include_str!("fixtures/original_datetime314/provenance.json")).unwrap();
    for (name,bytes)in[("original_datetime.py",include_bytes!("fixtures/original_datetime314/original_datetime.py").as_slice()),("operator.py",include_bytes!("fixtures/original_operator314/operator.py").as_slice()),("main.py",include_bytes!("fixtures/original_datetime314/main.py").as_slice())]{
        assert_eq!(reference["sources_sha256"][name],pyrustc::package_sources::sha256(bytes));fs::write(project.join(name),bytes).unwrap();
    }
    let expected=reference["stdout"].as_str().unwrap();
    let override_python=std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
    let python=||{let mut c=Command::new(override_python.as_deref().unwrap_or_else(||std::ffi::OsStr::new(if cfg!(windows){"py"}else{"python3"})));if cfg!(windows)&&override_python.is_none(){c.arg("-3.14");}c};
    let available=support_compat_reference::available(&mut python());if override_python.is_some(){assert!(available);}
    if available{assert_eq!(normalized(execute(python().arg("-S").arg(project.join("main.py")).env("PYTHONIOENCODING","utf-8"))),expected);}
    for optimize in [false,true]{
        let executable=root.join(if cfg!(windows){if optimize{"optimized.exe"}else{"debug.exe"}}else if optimize{"optimized"}else{"debug"});
        let mut command=Command::new(env!("CARGO_BIN_EXE_pyrustc"));command.arg("build").arg(project.join("main.py")).arg("--compat-native").arg("-o").arg(&executable);if optimize{command.arg("-O");}
        let built=execute(&mut command);assert!(built.status.success(),"{}",String::from_utf8_lossy(&built.stderr));
        let hidden=root.join("hidden-project");fs::rename(&project,&hidden).unwrap();
        let output=execute(Command::new(executable).current_dir(&root).env("PATH","").env_remove("PYTHONHOME").env_remove("PYTHONPATH"));
        fs::rename(&hidden,&project).unwrap();assert_eq!(normalized(output),expected);
    }
    fs::remove_dir_all(root).unwrap();
}
