#![feature(rustc_private)]
extern crate rustc_ast;
extern crate rustc_span;
use pyrustc::compat_codegen::{self, ProjectEmission};
use rustc_ast::ast::{Item, ItemKind, VisibilityKind};
use rustc_span::BytePos;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
struct Project(PathBuf);
impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "pyrustc-project-emission-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("ns")).unwrap();
        fs::write(root.join("main.py"),"import dep\nimport sys\nimport ns.child\nif False:\n import absent\ndef entry():\n return dep.answer()\nprint(entry())\n").unwrap();
        fs::write(root.join("dep.py"),"class Thing:\n def method(self):return 41\ndef answer(value:int=1):\n return Thing().method()+value\n").unwrap();
        fs::write(
            root.join("ns/child.py"),
            "values=[(lambda:i)for i in [1,2]]\ndef generate():\n yield values[0]()\n",
        )
        .unwrap();
        Self(root)
    }
    fn program(&self) -> compat_codegen::CompatProgram {
        compat_codegen::parse_project(&self.0.join("main.py"), None).unwrap()
    }
}
impl Drop for Project {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let Ok(path) = self.0.canonicalize() else {
            return;
        };
        let Ok(temp) = std::env::temp_dir().canonicalize() else {
            return;
        };
        if path.parent() == Some(temp.as_path())
            && path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("pyrustc-project-emission-")
        {
            fs::remove_dir_all(path).unwrap();
        }
    }
}
fn names(items: &[Box<Item>]) -> BTreeSet<String> {
    function_names(items).into_iter().collect()
}
fn function_names(items: &[Box<Item>]) -> Vec<String> {
    let mut result = Vec::new();
    for item in items {
        match &item.kind {
            ItemKind::Fn(function) => result.push(function.ident.as_str().to_string()),
            ItemKind::Mod(_, _, rustc_ast::ast::ModKind::Loaded(inner, _, _)) => {
                result.extend(function_names(inner))
            }
            _ => {}
        }
    }
    result
}
fn bases(program: &compat_codegen::CompatProgram) -> BTreeMap<usize, BytePos> {
    let mut offset = 100;
    program
        .graph
        .as_ref()
        .unwrap()
        .modules
        .iter()
        .map(|module| {
            let current = offset;
            offset += module.source.len() as u32 + 100;
            (module.id, BytePos(current))
        })
        .collect()
}
#[test]
fn entire_and_empty_external_entrypoint_are_identical_and_graph_is_unchanged() {
    let project = Project::new();
    let program = project.program();
    let before = format!("{:?}", program.graph);
    let bases = bases(&program);
    rustc_span::create_default_session_globals_then(|| {
        let original = compat_codegen::items_with_sources(&program, &bases).unwrap();
        let entire =
            compat_codegen::items_with_sources_emission(&program, &bases, &ProjectEmission::Entire)
                .unwrap();
        let entry = compat_codegen::items_with_sources_emission(
            &program,
            &bases,
            &ProjectEmission::Entrypoint(BTreeMap::new()),
        )
        .unwrap();
        assert_eq!(format!("{original:?}"), format!("{entire:?}"));
        assert_eq!(format!("{entire:?}"), format!("{entry:?}"));
    });
    assert_eq!(before, format!("{:?}", program.graph));
}
#[test]
fn selected_modules_need_only_their_spans_and_export_original_initializer_names() {
    let project = Project::new();
    let program = project.program();
    let graph = program.graph.as_ref().unwrap();
    let selected = graph.by_name["dep"];
    let bases = BTreeMap::from([(selected, BytePos(100))]);
    rustc_span::create_default_session_globals_then(|| {
        let items = compat_codegen::items_with_sources_emission(
            &program,
            &bases,
            &ProjectEmission::Modules(BTreeSet::from([selected])),
        )
        .unwrap();
        let functions = names(&items);
        assert!(!functions.contains("main"));
        assert!(!functions.contains("compat_entry"));
        let initializer = format!("compat_module_{selected}_0");
        assert!(functions.contains(&initializer));
        assert_eq!(items.len(), 2);
        let ItemKind::Mod(_, wrapper, rustc_ast::ast::ModKind::Loaded(inner, _, _)) =
            &items[0].kind
        else {
            panic!("source wrapper expected")
        };
        assert_eq!(wrapper.as_str(), format!("compat_source_{selected}"));
        assert!(matches!(items[0].vis.kind, VisibilityKind::Inherited));
        for item in inner {
            let ItemKind::Fn(function) = &item.kind else {
                panic!("definitions only")
            };
            assert!(function.ident.as_str().contains(&format!("_{selected}_")));
            if function.ident.as_str() == initializer {
                assert!(matches!(item.vis.kind, VisibilityKind::Public));
            }
        }
        let ItemKind::Use(reexport) = &items[1].kind else {
            panic!("initializer reexport expected")
        };
        assert!(matches!(items[1].vis.kind, VisibilityKind::Public));
        assert_eq!(
            reexport
                .prefix
                .segments
                .iter()
                .map(|segment| segment.ident.as_str().to_string())
                .collect::<Vec<_>>()
                .join("::"),
            format!("self::compat_source_{selected}::{initializer}")
        );
    });
}
#[test]
fn module_batches_cover_every_definition_and_external_entrypoint_only_registers() {
    let project = Project::new();
    let program = project.program();
    let graph = program.graph.as_ref().unwrap();
    let bases = bases(&program);
    let sources = graph
        .modules
        .iter()
        .filter(|module| {
            module.native_provider.is_none()
                && module.kind != pyrustc::package_sources::SourceKind::Namespace
        })
        .map(|module| module.id)
        .collect::<BTreeSet<_>>();
    rustc_span::create_default_session_globals_then(|| {
        let entire = compat_codegen::items_with_sources(&program, &bases).unwrap();
        let mut expected = names(&entire);
        expected.remove("main");
        expected.remove("compat_entry");
        let mut actual = BTreeSet::new();
        let mut actual_all = Vec::new();
        for id in &sources {
            let selected = BTreeMap::from([(*id, bases[id])]);
            let batch = compat_codegen::items_with_sources_emission(
                &program,
                &selected,
                &ProjectEmission::Modules(BTreeSet::from([*id])),
            )
            .unwrap();
            actual.extend(names(&batch));
            actual_all.extend(function_names(&batch));
        }
        assert_eq!(actual, expected);
        let mut expected_all = function_names(&entire)
            .into_iter()
            .filter(|name| name != "main" && name != "compat_entry")
            .collect::<Vec<_>>();
        actual_all.sort();
        expected_all.sort();
        assert_eq!(
            actual_all, expected_all,
            "wrapping must neither omit nor duplicate definitions"
        );
        let external = sources
            .iter()
            .map(|id| (*id, "native_batch".to_owned()))
            .collect();
        let entry = compat_codegen::items_with_sources_emission(
            &program,
            &bases,
            &ProjectEmission::Entrypoint(external),
        )
        .unwrap();
        assert_eq!(
            names(&entry),
            BTreeSet::from(["compat_entry".to_owned(), "main".to_owned()])
        );
        let text = format!("{entry:?}");
        assert!(text.contains("native_batch"));
        assert!(text.contains("register_import_failure"));
        assert!(text.contains("register_namespace"));
        assert!(text.contains("ensure_sys_module"));
    });
}
