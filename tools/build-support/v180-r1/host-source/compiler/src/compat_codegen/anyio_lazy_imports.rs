use super::*;
use crate::compat_imports::{SourceModule, SourceOrigin};
use crate::package_sources::SourceKind;

const LAZY_IMPORTER_SHA256: &str = "3bda498fc4ab3abd3bbe6e1b01ea22603388e9a65997cb90db9e2165f1c95189";
const CALLER_SOURCES: [(&str, &str); 2] = [
    ("anyio", "39fae86118c8530fc9163d19c21d4901a6a331083856ab6802dd17a0e1c34701"),
    ("anyio.abc", "5c856f088d9cea8c9a39ca977bde24dabcd4e7fb3bf99367971193937e07e13d"),
];

#[derive(Default)]
struct LazyImports<'a> {
    exports: Vec<(&'a str, String, &'a str)>,
    deprecated: Vec<(&'a str, &'a str)>,
    submodules: Vec<&'a str>,
}

fn name(expression: &p::Expr, expected: &str) -> bool {
    matches!(expression, p::Expr::Name(node) if node.id.as_str() == expected)
}

fn literal_string(expression: &p::Expr) -> Option<&str> {
    let p::Expr::Constant(node) = expression else { return None };
    let p::Constant::Str(value) = &node.value else { return None };
    Some(value)
}

fn lazy_import_block(node: &p::StmtIf) -> bool {
    let p::Expr::BoolOp(test) = &*node.test else { return false };
    let [type_checking, p::Expr::UnaryOp(negated)] = &test.values[..] else { return false };
    let p::Expr::Call(install) = &*negated.operand else { return false };
    test.op == p::BoolOp::Or
        && name(type_checking, "TYPE_CHECKING")
        && negated.op == p::UnaryOp::Not
        && name(&install.func, "install_lazy_importer")
        && install.args.is_empty()
        && install.keywords.is_empty()
        && node.orelse.is_empty()
}

fn extract(body: &[p::Stmt]) -> Option<LazyImports<'_>> {
    let mut blocks = body.iter().filter_map(|statement| match statement {
        p::Stmt::If(node) if lazy_import_block(node) => Some(&node.body),
        _ => None,
    });
    let body = blocks.next()?;
    if blocks.next().is_some() {
        return None;
    }
    let mut found = LazyImports::default();
    for statement in body {
        match statement {
            p::Stmt::ImportFrom(node) => {
                if let Some(base) = &node.module {
                    let level = node.level.map(|value| value.to_usize()).unwrap_or(0);
                    let target = format!("{}{}", ".".repeat(level), base.as_str());
                    for alias in &node.names {
                        let attribute = alias.name.as_str();
                        if attribute == "*" {
                            return None;
                        }
                        let export = alias.asname.as_ref().map_or(attribute, |name| name.as_str());
                        found.exports.push((export, target.clone(), attribute));
                    }
                } else {
                    found.submodules.extend(node.names.iter().map(|alias| alias.name.as_str()));
                }
            }
            p::Stmt::Expr(node) => {
                let p::Expr::Call(call) = &*node.value else { continue };
                if !name(&call.func, "set_deprecated_aliases") {
                    continue;
                }
                let [p::Expr::Dict(aliases)] = &call.args[..] else { return None };
                if !call.keywords.is_empty() || aliases.keys.len() != aliases.values.len() {
                    return None;
                }
                for (key, value) in aliases.keys.iter().zip(&aliases.values) {
                    found.deprecated.push((literal_string(key.as_ref()?)?, literal_string(value)?));
                }
            }
            _ => {}
        }
    }
    Some(found)
}

fn source_read(node: &p::StmtTry) -> bool {
    let [p::Stmt::Assign(assign)] = &node.body[..] else { return false };
    let [target] = &assign.targets[..] else { return false };
    let p::Expr::Call(call) = &*assign.value else { return false };
    let p::Expr::Attribute(method) = &*call.func else { return false };
    let [argument] = &call.args[..] else { return false };
    let [p::ExceptHandler::ExceptHandler(handler)] = &node.handlers[..] else { return false };
    let Some(p::Expr::Tuple(errors)) = handler.type_.as_deref() else { return false };
    let [os_error, type_error] = &errors.elts[..] else { return false };
    let [p::Stmt::Return(fallback)] = &handler.body[..] else { return false };
    let Some(p::Expr::Tuple(empty)) = fallback.value.as_deref() else { return false };
    name(target, "source")
        && name(&method.value, "inspect")
        && method.attr.as_str() == "getsource"
        && name(argument, "module")
        && call.keywords.is_empty()
        && name(os_error, "OSError")
        && name(type_error, "TypeError")
        && handler.name.is_none()
        && matches!(&empty.elts[..], [p::Expr::Dict(exports), p::Expr::Dict(aliases), p::Expr::List(submodules)]
            if exports.keys.is_empty() && aliases.keys.is_empty() && submodules.elts.is_empty())
        && node.orelse.is_empty()
        && node.finalbody.is_empty()
}

fn array(values: Vec<Box<r::Expr>>, span: Span) -> Box<r::Expr> {
    b::borrow(b::expr(r::ExprKind::Array(values.into()), span), span)
}

fn strings(values: &[&str], span: Span) -> Box<r::Expr> {
    let fields: Vec<_> = values.iter().map(|value| b::lit_str(value, span)).collect();
    b::expr(r::ExprKind::Tup(fields.into()), span)
}

fn descriptor(module: &SourceModule, map: LazyImports<'_>, span: Span) -> Box<r::Expr> {
    let exports = map.exports.into_iter()
        .map(|(name, target, attr)| strings(&[name, &target, attr], span)).collect();
    let deprecated = map.deprecated.into_iter()
        .map(|(alias, target)| strings(&[alias, target], span)).collect();
    let submodules = map.submodules.into_iter()
        .map(|name| b::lit_str(name, span)).collect();
    structure(
        "AnyioLazyImportMap",
        vec![
            ("module", b::lit_str(&module.name, span)),
            ("source_sha256", b::lit_str(&module.source_sha256, span)),
            ("exports", array(exports, span)),
            ("deprecated", array(deprecated, span)),
            ("submodules", array(submodules, span)),
        ],
        span,
    )
}

impl Generator {
    pub(super) fn anyio_lazy_imports(
        &mut self,
        node: &p::StmtTry,
        scope: &Scope,
    ) -> Result<Vec<r::Stmt>, String> {
        if !scope.function || scope.qualname != "_build_lazy_map" || !source_read(node) {
            return Ok(vec![]);
        }
        let Some(graph) = self.graph.as_ref() else { return Ok(vec![]) };
        let importer = &graph.modules[self.module_id];
        if importer.origin != SourceOrigin::PinnedInventory
            || importer.name != "anyio._lazyimport"
            || importer.source_sha256 != LAZY_IMPORTER_SHA256
        {
            return Ok(vec![]);
        }
        let span = self.span(node);
        let mut maps = Vec::new();
        for (name, sha256) in CALLER_SOURCES {
            let Some(module) = graph.module(name).filter(|module| {
                module.origin == SourceOrigin::PinnedInventory
                    && module.root == importer.root
                    && module.kind == SourceKind::Package
                    && module.native_provider.is_none()
                    && module.source_sha256 == sha256
            }) else { continue };
            let map = extract(&module.body).ok_or_else(|| format!(
                "could not extract the pinned AnyIO lazy import block from {}", module.path.display()
            ))?;
            maps.push(descriptor(module, map, span));
        }
        if maps.is_empty() {
            return Ok(vec![]);
        }

        let mut statements = Vec::new();
        let module = self.load("module", scope, span);
        let module = self.rooted(module, &mut statements, span);
        let lookup = b::try_expr(b::method(
            b::name("heap", span), "source_anyio_lazy_imports",
            vec![b::name(&module, span), array(maps, span)], span,
        ), span);
        let resolved = self.temporary();
        statements.push(b::binding(&resolved, None, Some(lookup), span));
        let resolved = b::name(&resolved, span);
        let test = b::method(resolved.clone(), "is_some", vec![], span);
        let returned = b::method(resolved, "expect", vec![b::lit_str("checked lazy import map", span)], span);
        let early_return = b::expr(r::ExprKind::Ret(Some(result(returned, span))), span);
        statements.push(b::stmt(b::expr(r::ExprKind::If(
            test, b::block(vec![b::stmt(early_return, span)], span), None,
        ), span), span));
        Ok(statements)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_only_the_pinned_import_block_shape() {
        let parsed = crate::compat_parser::parse_suite(r#"
if TYPE_CHECKING or not install_lazy_importer():
    from ..child import exported as renamed
    from . import first as alias, second
    if condition:
        from .other import ignored
    from outside import item
    set_deprecated_aliases({'old': 'pkg.current', 'older': 'pkg.other'})
if TYPE_CHECKING or standalone():
    from .wrong import ignored
"#, "__init__.py").unwrap();
        let map = extract(&parsed.body).unwrap();
        assert_eq!(map.exports, vec![
            ("renamed", "..child".to_owned(), "exported"),
            ("item", "outside".to_owned(), "item"),
        ]);
        assert_eq!(map.submodules, ["first", "second"]);
        assert_eq!(map.deprecated, [("old", "pkg.current"), ("older", "pkg.other")]);
    }
}
