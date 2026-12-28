use super::{Checker, Scope, Type, ast};
impl Checker<'_> {
    pub(super) fn guarded_import_expression(
        &mut self,
        node: &ast::ExprSubscript,
        scope: &mut Scope,
        expected: Option<&Type>,
    ) -> Option<Type> {
        let ast::Expr::Tuple(tuple) = &*node.value else {
            return None;
        };
        if tuple.elts.len() != 2
            || !matches!(&tuple.elts[0],ast::Expr::Call(call) if matches!(&*call.func,ast::Expr::Name(name) if name.id.as_str()=="_pyrust_alias_epoch_guard"))
            || !matches!(&*node.slice,ast::Expr::Constant(value) if matches!(&value.value,ast::Constant::Int(value) if value.to_string()=="1"))
        {
            return None;
        }
        let first = self.expression(&tuple.elts[0], scope, None);
        let second = self.expression(&tuple.elts[1], scope, expected);
        self.remember(&node.value, Type::Tuple(vec![first, second.clone()]));
        self.remember(&node.slice, Type::Int);
        Some(second)
    }

    pub(super) fn import_builtin_call(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        expression: &ast::Expr,
        scope: &mut Scope,
    ) -> Option<Type> {
        if name == "_pyrust_native_epoch" {
            self.require_arity(expression, call.args.len() + call.keywords.len(), 0);
            self.remember(
                &call.func,
                Type::Function(vec![], Box::new(Type::ModuleEpoch)),
            );
            return Some(Type::ModuleEpoch);
        }
        if name == "_pyrust_unbound_epoch" {
            self.require_arity(expression, call.args.len() + call.keywords.len(), 2);
            for (argument, expected) in call.args.iter().zip([Type::Str, Type::Bool]) {
                let actual = self.expression(argument, scope, Some(&expected));
                self.require(argument, &expected, &actual);
            }
            self.remember(
                &call.func,
                Type::Function(vec![Type::Str, Type::Bool], Box::new(Type::ModuleEpoch)),
            );
            return Some(Type::ModuleEpoch);
        }
        if matches!(
            name,
            "_pyrust_import_module"
                | "_pyrust_export_epoch"
                | "_pyrust_alias_epoch_guard"
                | "_pyrust_module_boundary"
        ) {
            self.require_arity(expression, call.args.len() + call.keywords.len(), 1);
            for argument in &call.args {
                let actual = self.expression(
                    argument,
                    scope,
                    Some(&if name == "_pyrust_alias_epoch_guard" {
                        Type::ModuleEpoch
                    } else {
                        Type::Int
                    }),
                );
                self.require(
                    argument,
                    &if name == "_pyrust_alias_epoch_guard" {
                        Type::ModuleEpoch
                    } else {
                        Type::Int
                    },
                    &actual,
                );
            }
            let result = if name == "_pyrust_export_epoch" {
                Type::ModuleEpoch
            } else {
                Type::None
            };
            self.remember(
                &call.func,
                Type::Function(
                    vec![if name == "_pyrust_alias_epoch_guard" {
                        Type::ModuleEpoch
                    } else {
                        Type::Int
                    }],
                    Box::new(result.clone()),
                ),
            );
            return Some(result);
        }
        if !matches!(
            name,
            "_pyrust_import_value" | "_pyrust_module_get" | "_pyrust_check_import_symbol"
        ) {
            return None;
        }
        for argument in &call.args {
            let ty = self.expression(argument, scope, Some(&Type::Str));
            self.require(argument, &Type::Str, &ty);
        }
        self.require_arity(expression, call.args.len() + call.keywords.len(), 3);
        let source = match call.args.first() {
            Some(ast::Expr::Constant(value)) => match &value.value {
                ast::Constant::Str(value) => Some(value),
                _ => None,
            },
            _ => None,
        };
        let result = if name == "_pyrust_check_import_symbol" {
            Type::None
        } else if let Some(ty) = source.and_then(|source| self.globals.get(source)).cloned() {
            ty
        } else {
            self.error(
                expression,
                "module value has no explicit source type declaration",
            );
            Type::None
        };
        self.remember(
            &call.func,
            Type::Function(vec![Type::Str; 3], Box::new(result.clone())),
        );
        Some(result)
    }
}
