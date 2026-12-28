#![feature(rustc_private)]
extern crate rustc_ast;
extern crate rustc_driver;
extern crate rustc_interface;
extern crate rustc_session;
extern crate rustc_span;

use pyrustc::ast_builder as b;
use rustc_ast::ast as r;
use rustc_driver::{Callbacks, Compilation};
use rustc_interface::interface;
use rustc_session::config::Input;
use rustc_span::{DUMMY_SP, FileName};
use std::{path::PathBuf, process::Command};

struct AstProbe {
    kind: String,
}
impl Callbacks for AstProbe {
    fn config(&mut self, config: &mut interface::Config) {
        config.input = Input::Str {
            name: FileName::Custom("in-memory-ast-probe.py".into()),
            input: String::new(),
        };
    }
    fn after_crate_root_parsing(
        &mut self,
        _: &interface::Compiler,
        krate: &mut r::Crate,
    ) -> Compilation {
        let span = DUMMY_SP;
        let unit = || {
            Box::new(r::Ty {
                id: r::DUMMY_NODE_ID,
                kind: r::TyKind::Tup(Default::default()),
                span,
            })
        };
        let body = if self.kind == "type" {
            vec![b::binding(
                "value",
                Some(b::ty_path("String", vec![], span)),
                Some(b::lit_int(1, span)),
                span,
            )]
        } else {
            let mut body = vec![
                b::binding(
                    "value",
                    Some(b::ty_path("i64", vec![], span)),
                    Some(b::lit_int(1, span)),
                    span,
                ),
                b::binding(
                    "reference",
                    None,
                    Some(b::borrow(b::name("value", span), span)),
                    span,
                ),
            ];
            if self.kind == "borrow" {
                body.push(b::stmt(
                    b::assign(b::name("value", span), b::lit_int(2, span), span),
                    span,
                ));
            }
            body.push(b::binding(
                "observed",
                None,
                Some(b::expr(
                    r::ExprKind::Unary(r::UnOp::Deref, b::name("reference", span)),
                    span,
                )),
                span,
            ));
            body
        };
        krate.items = vec![b::function(
            "main",
            vec![],
            unit(),
            b::block(body, span),
            span,
        )]
        .into();
        Compilation::Continue
    }
}

#[test]
fn memory_ast_reaches_rustc_type_and_borrow_checks() {
    if let Ok(kind) = std::env::var("PYRUSTC_AST_PROBE") {
        let rustc =
            PathBuf::from(std::env::var_os("USERPROFILE").unwrap()).join(".cargo/bin/rustc.exe");
        let root = Command::new(rustc)
            .args([
                "+nightly-2026-12-03-x86_64-pc-windows-gnu",
                "--print",
                "sysroot",
            ])
            .output()
            .unwrap();
        assert!(root.status.success());
        let sysroot = String::from_utf8(root.stdout).unwrap().trim().to_owned();
        let output =
            std::env::temp_dir().join(format!("pyrustc-probe-{}.rmeta", std::process::id()));
        let arguments = vec![
            "pyrustc-ast-probe".into(),
            "in-memory-ast-probe.py".into(),
            "--edition=2024".into(),
            "--crate-name=ast_probe".into(),
            "--sysroot".into(),
            sysroot,
            "--emit=metadata".into(),
            "-Aunused".into(),
            "-o".into(),
            output.to_string_lossy().into_owned(),
        ];
        let mut callbacks = AstProbe { kind: kind.clone() };
        let failed = rustc_driver::catch_fatal_errors(|| {
            rustc_driver::compiler_entrypoint(&arguments, &mut callbacks)
        })
        .is_err();
        assert_eq!(failed, kind != "valid");
        if output.exists() {
            std::fs::remove_file(output).unwrap();
        }
        return;
    }
    for (kind, expected) in [
        ("valid", None),
        ("type", Some("E0308")),
        ("borrow", Some("E0506")),
    ] {
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "memory_ast_reaches_rustc_type_and_borrow_checks",
                "--nocapture",
            ])
            .env("PYRUSTC_AST_PROBE", kind)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{kind}: {}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        if let Some(expected) = expected {
            assert!(
                String::from_utf8_lossy(&result.stderr).contains(expected),
                "missing rustc {expected}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}
