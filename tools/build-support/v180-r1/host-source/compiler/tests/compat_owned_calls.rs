#![feature(rustc_private)]

use std::{fs, process::Command};

#[test]
fn guarded_text_call_graph_preserves_dynamic_fallbacks() {
    let root = std::env::temp_dir().join(format!("pyrustc-owned-calls-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let source = root.join("app.py");
    let executable = root.join(if cfg!(windows) { "app.exe" } else { "app" });
    fs::write(
        &source,
        r#"
def trim(text):
    return text.strip()

def check(text):
    result = trim(text)
    if not result:
        raise ValueError('empty')
    return result

def clean(text: str) -> str:
    return check(text).rstrip()

class Text(str):
    def strip(self):
        print('override')
        return 'subclass'

print(clean('\x1c hi\u2003'))
try:
    clean(' ')
except ValueError as error:
    print(str(error))
print(clean(Text('original')))
globals()['trim'] = lambda value: 'changed ' + value
print(clean('result'))
"#,
    )
    .unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_pyrustc"))
        .arg("build")
        .arg(&source)
        .arg("--compat-native")
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let result = Command::new(&executable)
        .env("PYRUSTC_TRACE_NATIVE_FUNCTIONS", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        ["hi", "empty", "override", "subclass", "changed result"]
    );
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert_eq!(
        stderr.lines().collect::<Vec<_>>(),
        ["pyrustc_native_function clean"]
    );
    fs::remove_file(executable).unwrap();
    fs::remove_file(source).unwrap();
    fs::remove_dir(root).unwrap();
}
