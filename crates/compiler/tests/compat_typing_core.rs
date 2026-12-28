#![feature(rustc_private)]
use pyrustc::compat_imports::{load_project, NativeProvider, SourceOrigin};
#[test]
fn actual_typing_core_precedes_project_source_like_other_core_builtins() {
    let root = std::env::temp_dir().join(format!("pyrustc-typing-core-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("main.py"), "import _typing\n").unwrap();
    std::fs::write(
        root.join("_typing.py"),
        "raise RuntimeError('must not execute')\n",
    )
    .unwrap();
    let graph = load_project(&root.join("main.py"), None).unwrap();
    let module = graph.modules.iter().find(|m| m.name == "_typing").unwrap();
    assert_eq!(module.native_provider, Some(NativeProvider::TypingCore));
    assert_eq!(module.origin, SourceOrigin::Native);
    assert!(module.source_sha256.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}
