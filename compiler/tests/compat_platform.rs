#![feature(rustc_private)]
use pyrustc::compat_imports::{NativeProvider, SourceOrigin, load_project};
#[test]
fn native_platform_is_target_specific_and_a_project_provider_keeps_precedence() {
    let root = std::env::temp_dir().join(format!("pyrustc-platform-graph-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let name = pyrustc_web_compat_runtime::native_os_backend();
    let main = root.join("main.py");
    std::fs::write(&main, format!("import {name}\n")).unwrap();
    let graph = load_project(&main, None).unwrap();
    let platform = graph.modules.iter().find(|m| m.name == name).unwrap();
    assert_eq!(platform.native_provider, Some(NativeProvider::Platform));
    assert_eq!(platform.origin, SourceOrigin::Native);
    std::fs::write(root.join(format!("{name}.py")), "answer=42\n").unwrap();
    let graph = load_project(&main, None).unwrap();
    let platform = graph.modules.iter().find(|m| m.name == name).unwrap();
    assert!(platform.native_provider.is_none());
    assert_eq!(platform.origin, SourceOrigin::Project);
    assert!(platform.source.contains("answer=42"));
    std::fs::remove_dir_all(root).unwrap();
}
