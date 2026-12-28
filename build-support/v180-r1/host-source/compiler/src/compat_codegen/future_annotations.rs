//! Future annotation strings are produced from parsed expressions at build
//! time. They never become runtime eval input.
use super::*;
use rustpython_ast::Visitor;

pub(super) fn enabled(body: &[p::Stmt]) -> bool {
    body.iter().any(|statement| {
        matches!(statement, p::Stmt::ImportFrom(node)
        if node.level.is_none_or(|level|level.to_usize()==0)
        && node.module.as_ref().is_some_and(|name|name.as_str()=="__future__")
        && node.names.iter().any(|alias|alias.name.as_str()=="annotations"))
    })
}

impl CompatProgram {
    pub(super) fn validate_futures(&self, body: &[p::Stmt]) -> Result<(), String> {
        #[derive(Default)]
        struct Futures {
            offsets: Vec<u32>,
        }
        impl Visitor for Futures {
            walk_match_cases!();
            fn visit_stmt_import_from(&mut self, node: p::StmtImportFrom) {
                if node.level.is_none_or(|level| level.to_usize() == 0)
                    && node
                        .module
                        .as_ref()
                        .is_some_and(|name| name.as_str() == "__future__")
                {
                    self.offsets.push(node.start().into());
                }
            }
        }
        let mut all = Futures::default();
        for statement in body {
            all.visit_stmt(statement.clone());
        }
        let mut permitted = BTreeSet::new();
        for (index, statement) in body.iter().enumerate() {
            if index == 0
                && matches!(statement,p::Stmt::Expr(node) if matches!(&*node.value,p::Expr::Constant(node) if matches!(node.value,p::Constant::Str(_))))
            {
                continue;
            }
            let p::Stmt::ImportFrom(node) = statement else {
                break;
            };
            if !node.level.is_none_or(|level| level.to_usize() == 0)
                || !node
                    .module
                    .as_ref()
                    .is_some_and(|name| name.as_str() == "__future__")
            {
                break;
            }
            for name in &node.names {
                if !matches!(
                    name.name.as_str(),
                    "nested_scopes"
                        | "generators"
                        | "division"
                        | "absolute_import"
                        | "with_statement"
                        | "print_function"
                        | "unicode_literals"
                        | "barry_as_FLUFL"
                        | "generator_stop"
                        | "annotations"
                ) {
                    return Err(self.diagnostic(
                        node,
                        &format!("future feature {} is not defined", name.name),
                    ));
                }
                if name.name.as_str() == "barry_as_FLUFL" {
                    return Err(self.diagnostic(node,"barry_as_FLUFL grammar is not supported by native compatibility compilation yet"));
                }
            }
            permitted.insert(u32::from(node.start()));
        }
        if let Some(offset) = all
            .offsets
            .into_iter()
            .find(|offset| !permitted.contains(offset))
        {
            return Err(self.at(
                offset,
                "from __future__ imports must occur at the beginning of the file",
            ));
        }
        Ok(())
    }
    pub(super) fn validate_signature_annotation(&self, value: &p::Expr) -> Result<(), String> {
        self.validate_annotation_syntax(value)?;
        if enabled(&self.body) {
            Ok(())
        } else {
            self.validate_expr(value)
        }
    }
}

pub(super) fn string(value: &p::Expr, templates: &crate::compat_parser::TemplatePlans) -> String {
    use rustpython_ast::fold::{self, Fold};
    struct Normalize<'a>(&'a crate::compat_parser::TemplatePlans);
    impl Fold<p::text_size::TextRange> for Normalize<'_> {
        type TargetU = p::text_size::TextRange;
        type Error = std::convert::Infallible;
        type UserContext = ();
        fn will_map_user(&mut self, _: &p::text_size::TextRange) {}
        fn map_user(
            &mut self,
            value: p::text_size::TextRange,
            _: (),
        ) -> Result<p::text_size::TextRange, Self::Error> {
            Ok(value)
        }
        fn fold_expr(&mut self, value: p::Expr) -> Result<p::Expr, Self::Error> {
            let range = value.range();
            let atom = |name: String| {
                p::Expr::Name(p::ExprName {
                    range,
                    id: name.into(),
                    ctx: p::ExprContext::Load,
                })
            };
            if let Some(plan) = self.0.get(&crate::compat_parser::template_key(&value)) {
                let mut values = Vec::new();
                for (index, text) in plan.strings.iter().enumerate() {
                    if !text.is_empty() {
                        values.push(p::Expr::Constant(p::ExprConstant {
                            range,
                            value: p::Constant::Str(text.clone()),
                            kind: None,
                        }));
                    }
                    if let Some(interpolation) = plan.interpolations.get(index) {
                        values.push(p::Expr::FormattedValue(p::ExprFormattedValue {
                            range,
                            value: Box::new(atom(interpolation.expression.clone())),
                            conversion: match interpolation.conversion {
                                Some('r') => p::ConversionFlag::Repr,
                                Some('s') => p::ConversionFlag::Str,
                                Some('a') => p::ConversionFlag::Ascii,
                                _ => p::ConversionFlag::None,
                            },
                            format_spec: interpolation
                                .format_spec
                                .clone()
                                .map(|value| self.fold_expr(value).map(Box::new))
                                .transpose()?,
                        }));
                    }
                }
                let formatted = p::Expr::JoinedStr(p::ExprJoinedStr { range, values }).to_string();
                // Adapt a generated f-string AST representation, never source
                // text. Template interpolation expression text is language
                // metadata and intentionally preserves its original spacing.
                return Ok(atom(format!(
                    "t{}",
                    formatted
                        .strip_prefix('f')
                        .expect("JoinedStr representation")
                )));
            }
            if matches!(&value,p::Expr::Constant(node) if matches!(node.value,p::Constant::Float(number) if number==f64::INFINITY))
            {
                return Ok(atom("1e309".into()));
            }
            fold::fold_expr(self, value)
        }
    }
    Normalize(templates)
        .fold_expr(value.clone())
        .unwrap()
        .to_string()
}
pub(super) fn string_expression(
    value: &p::Expr,
    templates: &crate::compat_parser::TemplatePlans,
) -> p::Expr {
    let start = value.start();
    p::Expr::Constant(p::ExprConstant {
        range: p::text_size::TextRange::new(start, start),
        value: p::Constant::Str(string(value, templates)),
        kind: None,
    })
}
