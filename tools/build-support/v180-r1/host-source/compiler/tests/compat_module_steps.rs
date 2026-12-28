#![feature(rustc_private)]
mod support_compat_reference;
use std::{fs, path::PathBuf, process::{Command, Output, Stdio}, sync::atomic::{AtomicU64, Ordering}, time::{Duration, Instant}};

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        if !std::thread::panicking() { fs::remove_dir_all(&self.0).unwrap(); }
    }
}
fn run(command: &mut Command) -> Output {
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        if child.try_wait().unwrap().is_some() { return child.wait_with_output().unwrap(); }
        if Instant::now() >= deadline { let _ = child.kill(); panic!("module step test exceeded deadline"); }
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn large_debug_initializers_keep_source_frames_order_and_exception_handlers() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let project = Project(std::env::temp_dir().join(format!("pyrustc-module-steps-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))));
    let source = project.0.join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("main.py"), "import level0\nprint('done',level0.counter)\n").unwrap();
    let mut expected = String::new();
    for level in 0..4 {
        let mut code = String::from("import sys\ncounter=0\n");
        for _ in 0..400 { code.push_str("counter=counter+1\n"); }
        code.push_str("frame=sys._getframe()\nprint(frame.f_code.co_name,frame.f_globals['__name__'],counter)\n");
        if level < 3 { code.push_str(&format!("import level{}\n",level+1)); }
        code.push_str("try:\n raise ValueError('step')\nexcept ValueError as error:\n print(str(error),sys._getframe().f_code.co_name)\ndef read(value=counter):\n return value\nprint(read())\n");
        fs::write(source.join(format!("level{level}.py")), code).unwrap();
        expected.push_str(&format!("<module> level{level} 400\n"));
    }
    for _ in 0..4 { expected.push_str("step <module>\n400\n"); }
    expected.push_str("done 400\n");
    let explicit = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
    let reference = || {
        let mut command = Command::new(explicit.as_deref().unwrap_or_else(||std::ffi::OsStr::new(if cfg!(windows){"py"}else{"python3"})));
        if cfg!(windows) && explicit.is_none() { command.arg("-3.14"); }
        command
    };
    if support_compat_reference::available(&mut reference()) {
        let result = run(reference().arg("-B").arg(source.join("main.py")));
        assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
        assert_eq!(String::from_utf8(result.stdout).unwrap().replace("\r\n","\n"),expected);
    } else { assert!(explicit.is_none(),"explicit reference Python unavailable"); }
    let mut binaries=Vec::new();
    for optimize in [false,true] {
        let binary=project.0.join(format!("app-{}{}",optimize,if cfg!(windows){".exe"}else{""}));
        let mut command=Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command.arg("build").arg(source.join("main.py")).args(["--compat-native","-o"]).arg(&binary)
            .env("PYRUSTC_COMPAT_MODULE_STEPS","1").env("PYRUSTC_COMPAT_BATCH_SIZE","2");
        if optimize {command.arg("-O");}
        let result=run(&mut command);
        assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
        binaries.push(binary);
    }
    fs::rename(&source,project.0.join("hidden-source")).unwrap();
    for binary in binaries {
        let result=run(Command::new(binary).env("PATH","").env_remove("PYTHONHOME").env_remove("PYTHONPATH"));
        assert!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
        assert!(result.stderr.is_empty(),"{}",String::from_utf8_lossy(&result.stderr));
        assert_eq!(String::from_utf8(result.stdout).unwrap().replace("\r\n","\n"),expected);
    }
}
