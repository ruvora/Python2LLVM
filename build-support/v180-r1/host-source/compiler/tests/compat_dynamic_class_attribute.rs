#![feature(rustc_private)]
mod support_compat_reference;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
struct Project {
    root: PathBuf,
    source: PathBuf,
    expected: String,
}
impl Project {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pyrustc-native-dynamic-class-attribute-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let project = root.join("project");
        fs::create_dir_all(&project).unwrap();
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "fixtures/compat_dynamic_class_attribute-python314.json"
        ))
        .unwrap();
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == name)
            .unwrap();
        for (relative, digest) in case["sources_sha256"].as_object().unwrap() {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/compat_dynamic_class_attribute")
                .join(name)
                .join(relative);
            let source = fs::read_to_string(path).unwrap().replace("\r\n", "\n");
            assert_eq!(
                pyrustc::package_sources::sha256(source.as_bytes()),
                digest.as_str().unwrap()
            );
            let path = project.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }
        Self {
            source: project.join("main.py"),
            root,
            expected: case["stdout"].as_str().unwrap().replace("\r\n", "\n"),
        }
    }
    fn build(&self, optimize: bool) -> PathBuf {
        let executable = self.root.join(if cfg!(windows) {
            if optimize {
                "optimized.exe"
            } else {
                "debug.exe"
            }
        } else if optimize {
            "optimized"
        } else {
            "debug"
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_pyrustc"));
        command
            .arg("build")
            .arg(&self.source)
            .arg("--compat-native")
            .arg("-o")
            .arg(&executable);
        if optimize {
            command.arg("-O");
        }
        let output = deadline(&mut command);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        executable
    }
    fn compare(&self) {
        let explicit = std::env::var_os("PYRUSTC_REFERENCE_PYTHON");
        let reference = || {
            let mut command = Command::new(explicit.as_deref().unwrap_or_else(|| {
                std::ffi::OsStr::new(if cfg!(windows) { "py" } else { "python3" })
            }));
            if cfg!(windows) && explicit.is_none() {
                command.arg("-3.14");
            }
            command
        };
        let available = support_compat_reference::available(&mut reference());
        if explicit.is_some() {
            assert!(available, "explicit reference Python is unavailable");
        }
        if available {
            let output = deadline(
                reference()
                    .arg("-B")
                    .arg(&self.source)
                    .env("PYTHONIOENCODING", "utf-8"),
            );
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                self.expected
            );
        }
        let executables = [self.build(false), self.build(true)];
        fs::rename(self.root.join("project"), self.root.join("hidden-sources")).unwrap();
        for executable in executables {
            let output = deadline(
                Command::new(executable)
                    .env("PATH", "")
                    .env_remove("PYTHONHOME")
                    .env_remove("PYTHONPATH"),
            );
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(output.stderr.is_empty());
            assert_eq!(
                String::from_utf8(output.stdout)
                    .unwrap()
                    .replace("\r\n", "\n"),
                self.expected
            );
        }
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let Ok(path) = self.root.canonicalize() else {
            return;
        };
        let Ok(parent) = std::env::temp_dir().canonicalize() else {
            return;
        };
        if path.parent() == Some(parent.as_path())
            && path.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("pyrustc-native-dynamic-class-attribute-")
            })
        {
            let _ = fs::remove_dir_all(path);
        }
    }
}
fn deadline(command: &mut Command) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(90);
    loop {
        if child.try_wait().unwrap().is_some() {
            return child.wait_with_output().unwrap();
        }
        if Instant::now() >= until {
            let _ = child.kill();
            panic!("native native-iterator regression exceeded deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn actual_original_dynamic_class_attribute_matches_python_and_preserves_module_metadata() {
    Project::new("basic").compare();
}
#[test]
fn original_dynamic_class_attribute_subclasses_clones_callbacks_and_errors_match_python() {
    Project::new("subclasses").compare();
}

#[test]
fn source_graph_keeps_exact_class_offsets_and_preserves_project_types_precedence() {
    use pyrustc::compat_imports::{self,NativeProvider,SourceOrigin};
    use rustpython_parser::ast::{self,Ranged};
    let project=Project::new("basic");
    let graph=compat_imports::load_project(&project.source,None).unwrap();
    let types=graph.module("types").unwrap();
    assert_eq!(types.native_provider,Some(NativeProvider::Types));
    assert_eq!(types.origin,SourceOrigin::Native);
    assert_eq!(types.source,include_str!("../src/compat_stdlib/types_3_14_8.py"));
    assert_eq!(types.source_sha256,pyrustc::package_sources::sha256(types.source.as_bytes()));
    assert_eq!(types.path,Path::new("<pyrustc-stdlib/CPython-3.14.8/types.py>"));
    assert_eq!(types.body.len(),6);
    let class=types.body.iter().find_map(|statement|match statement{ast::Stmt::ClassDef(class)=>Some(class),_=>None}).unwrap();
    assert_eq!(types.body.iter().filter_map(|statement|match statement{ast::Stmt::FunctionDef(function)=>Some(function.name.as_str()),_=>None}).collect::<Vec<_>>(),vec!["new_class","resolve_bases","prepare_class","_calculate_meta"]);
    assert_eq!(class.name.as_str(),"DynamicClassAttribute");
    assert_eq!(types.source[..u32::from(class.start()) as usize].bytes().filter(|b|*b==b'\n').count()+1,189);
    pyrustc::compat_codegen::parse_graph(graph).unwrap();
    let custom="class DynamicClassAttribute: pass\n";
    fs::write(project.root.join("project/types.py"),custom).unwrap();
    let graph=compat_imports::load_project(&project.source,None).unwrap();
    let types=graph.module("types").unwrap();
    assert_eq!(types.native_provider,None);assert_eq!(types.source,custom);
    assert_eq!(types.origin,SourceOrigin::Project);
}
