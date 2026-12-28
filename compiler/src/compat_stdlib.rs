//! Exact, build-time-only selection of supported original CPython source.
//! The complete reference text is retained for original byte spans and metadata;
//! only the selected class and helpers are AOT compiled. Nothing parses/executes
//! source at runtime.
use crate::{compat_parser::ParsedSuite, package_sources::sha256};
use rustpython_parser::ast;

pub const TYPES_SOURCE: &str = include_str!("compat_stdlib/types_3_14_8.py");
pub const TYPES_LF_SHA256: &str =
    "8c54d3d5ffc1d1204237e6c69b25c27c7b05b483128f185eeed9ba7ef2229ac2";
pub const TYPES_FILENAME: &str = "<pyrustc-stdlib/CPython-3.14.8/types.py>";

pub fn types_supplement(source: &str, filename: &str) -> Result<Option<ParsedSuite>, String> {
    // Other versioned inventories retain the existing finite native adapter;
    // their DynamicClassAttribute remains pending rather than borrowing a body.
    if sha256(source.replace("\r\n", "\n").as_bytes()) != TYPES_LF_SHA256 {
        return Ok(None);
    }
    let mut parsed = crate::compat_parser::parse_suite(source, filename)
        .map_err(|error| format!("verified types source cannot be parsed: {error}"))?;
    parsed.body = parsed.body.into_iter().enumerate().filter_map(|(index, statement)| {
        let selected = matches!(&statement, ast::Stmt::ClassDef(node) if node.name.as_str()=="DynamicClassAttribute")
            || matches!(&statement, ast::Stmt::FunctionDef(node) if matches!(node.name.as_str(), "new_class" | "resolve_bases" | "prepare_class" | "_calculate_meta"));
        let module_doc = index == 0 && matches!(&statement, ast::Stmt::Expr(node) if matches!(&*node.value,ast::Expr::Constant(value) if matches!(&value.value,ast::Constant::Str(_))));
        (selected || module_doc).then_some(statement)
    }).collect();
    if parsed.body.len() != 6 {
        return Err("verified types source selection did not contain its docstring, four class-creation helpers and DynamicClassAttribute".into());
    }
    Ok(Some(parsed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ast::Ranged;
    #[test]
    fn exact_original_class_keeps_its_source_and_method_offsets() {
        let parsed = types_supplement(TYPES_SOURCE, TYPES_FILENAME)
            .unwrap()
            .unwrap();
        let class = parsed
            .body
            .iter()
            .find_map(|statement| match statement {
                ast::Stmt::ClassDef(class) => Some(class),
                _ => None,
            })
            .unwrap();
        assert_eq!(class.name.as_str(), "DynamicClassAttribute");
        assert_eq!(
            TYPES_SOURCE[..u32::from(class.start()) as usize]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1,
            189
        );
        assert_eq!(
            class
                .body
                .iter()
                .filter(|statement| matches!(statement, ast::Stmt::FunctionDef(_)))
                .count(),
            7
        );
        assert!(
            !class.body.iter().any(|statement| matches!(
                statement,
                ast::Stmt::Import(_) | ast::Stmt::ImportFrom(_)
            ))
        );
        let functions = parsed
            .body
            .iter()
            .filter_map(|statement| match statement {
                ast::Stmt::FunctionDef(function) => Some((
                    function.name.as_str(),
                    TYPES_SOURCE[..u32::from(function.start()) as usize]
                        .bytes()
                        .filter(|byte| *byte == b'\n')
                        .count()
                        + 1,
                )),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            functions,
            vec![
                ("new_class", 80),
                ("resolve_bases", 90),
                ("prepare_class", 111),
                ("_calculate_meta", 143)
            ]
        );
        assert!(parsed.body.iter().all(|statement| !matches!(
            statement,
            ast::Stmt::Import(_) | ast::Stmt::ImportFrom(_)
        )));
    }
    #[test]
    fn unverified_source_is_never_used_as_a_supplement() {
        assert!(
            types_supplement(
                &TYPES_SOURCE.replace("class DynamicClassAttribute:", "class Replaced:"),
                "types.py"
            )
            .unwrap()
            .is_none()
        );
        assert!(
            types_supplement("# arbitrary pinned fixture\n", "types.py")
                .unwrap()
                .is_none()
        );
        assert!(
            types_supplement(&TYPES_SOURCE.replace("\r\n", "\n"), "types.py")
                .unwrap()
                .is_some()
        );
    }
}
