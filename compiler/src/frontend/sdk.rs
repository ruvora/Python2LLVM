use super::{Checker, Scope, Type, ast};
use crate::sdk::FunctionInfo;

impl Checker<'_> {
    pub(super) fn sdk_function(&self, name: &str) -> Option<FunctionInfo> {
        self.sdk.functions.get(name).cloned().or_else(|| {
            self.sdk
                .type_for_symbol(name)
                .and_then(|native| native.constructor.clone())
        })
    }

    pub(super) fn sdk_builtin_call(
        &mut self,
        name: &str,
        call: &ast::ExprCall,
        scope: &mut Scope,
    ) -> Option<Type> {
        let function = self.sdk_function(name)?;
        self.check_sdk_function(&function, call, scope)
    }

    fn check_sdk_function(
        &mut self,
        function: &FunctionInfo,
        call: &ast::ExprCall,
        scope: &mut Scope,
    ) -> Option<Type> {
        self.remember(
            &call.func,
            Type::Function(
                function
                    .signature
                    .parameters
                    .iter()
                    .map(|(_, ty)| ty.clone())
                    .collect(),
                Box::new(function.signature.return_type.clone()),
            ),
        );
        self.check_arguments(
            call,
            &function.signature.parameters,
            scope,
            Some(&function.python_name),
        );
        Some(function.signature.return_type.clone())
    }

    pub(super) fn sdk_method_call(
        &mut self,
        receiver: &Type,
        name: &str,
        call: &ast::ExprCall,
        scope: &mut Scope,
    ) -> Option<Type> {
        let Type::Native { name: native, .. } = receiver else {
            return None;
        };
        let Some(function) = self
            .sdk
            .types
            .get(native)
            .and_then(|native| native.methods.get(name))
            .cloned()
        else {
            self.error(
                &*call.func,
                format!("native type {native} has no declared method '{name}'"),
            );
            return Some(Type::None);
        };
        self.check_sdk_function(&function, call, scope)
    }
}
