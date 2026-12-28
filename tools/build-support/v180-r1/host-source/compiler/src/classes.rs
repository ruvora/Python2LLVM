use std::collections::{BTreeMap, BTreeSet};

use rustpython_parser::ast;

use crate::frontend::Signature;
use crate::types::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    Instance,
    Static,
    Class,
}

#[derive(Clone, Debug)]
pub struct MethodInfo {
    pub kind: MethodKind,
    pub name: String,
    pub owner: String,
    pub signature: Signature,
    pub body: ast::Suite,
    pub definition: ast::StmtFunctionDef,
    pub defaults: BTreeMap<String, ast::Expr>,
    pub initialized_fields: BTreeSet<String>,
    pub initializes_super: bool,
    pub is_async: bool,
}

#[derive(Clone, Debug)]
pub struct PropertyInfo {
    pub getter: MethodInfo,
    pub setter: Option<MethodInfo>,
}

#[derive(Clone, Debug)]
pub struct ExceptionClassInfo {
    pub name: String,
    pub display_name: String,
    pub bases: Vec<String>,
    pub mro: Vec<String>,
    pub base_kind: String,
    pub flag: String,
    pub definition: ast::StmtClassDef,
    pub fields: BTreeMap<String, Type>,
    pub own_fields: BTreeMap<String, Type>,
    pub field_defaults: BTreeMap<String, (String, ast::Expr)>,
    pub methods: BTreeMap<String, MethodInfo>,
    pub own_methods: BTreeMap<String, MethodInfo>,
    pub properties: BTreeMap<String, PropertyInfo>,
    pub own_properties: BTreeMap<String, PropertyInfo>,
}

pub fn exception_field_default(owner: &str, field: &str) -> String {
    format!("_pyrust_exception_field_default_{owner}_{field}")
}
pub fn exception_method_default(owner: &str, method: &str, parameter: &str) -> String {
    format!("_pyrust_exception_method_default_{owner}_{method}_{parameter}")
}

#[derive(Clone, Debug)]
pub struct ClassInfo {
    pub name: String,
    pub bases: Vec<String>,
    pub mro: Vec<String>,
    pub fields: BTreeMap<String, Type>,
    pub own_fields: BTreeMap<String, Type>,
    pub instance_fields: BTreeSet<String>,
    pub class_variables: BTreeMap<String, Type>,
    pub field_owners: BTreeMap<String, String>,
    pub field_defaults: BTreeMap<String, ast::Expr>,
    pub field_default_owners: BTreeMap<String, String>,
    pub methods: BTreeMap<String, MethodInfo>,
    pub own_methods: BTreeMap<String, MethodInfo>,
    pub properties: BTreeMap<String, PropertyInfo>,
    pub own_properties: BTreeMap<String, PropertyInfo>,
    pub definition: ast::StmtClassDef,
}

/// Compute a closed hierarchy's C3 method resolution order. The returned list
/// starts with the class itself and contains each ancestor exactly once.
pub fn c3_mro(name: &str, bases: &BTreeMap<String, Vec<String>>) -> Result<Vec<String>, String> {
    fn resolve(
        name: &str,
        bases: &BTreeMap<String, Vec<String>>,
        visiting: &mut Vec<String>,
        completed: &mut BTreeMap<String, Vec<String>>,
    ) -> Result<Vec<String>, String> {
        if let Some(mro) = completed.get(name) {
            return Ok(mro.clone());
        }
        if visiting.iter().any(|ancestor| ancestor == name) {
            let mut cycle = visiting.clone();
            cycle.push(name.to_owned());
            return Err(format!("cyclic class inheritance: {}", cycle.join(" -> ")));
        }
        let direct = bases
            .get(name)
            .ok_or_else(|| format!("unknown base class '{name}'"))?;
        if direct.iter().collect::<BTreeSet<_>>().len() != direct.len() {
            return Err(format!("class '{name}' has a duplicate direct base"));
        }
        visiting.push(name.to_owned());
        let mut sequences = Vec::new();
        for base in direct {
            sequences.push(resolve(base, bases, visiting, completed)?);
        }
        sequences.push(direct.clone());
        let mut mro = vec![name.to_owned()];
        while sequences.iter().any(|sequence| !sequence.is_empty()) {
            let candidate = sequences
                .iter()
                .filter_map(|sequence| sequence.first())
                .find(|candidate| {
                    !sequences
                        .iter()
                        .any(|sequence| sequence.iter().skip(1).any(|item| item == *candidate))
                })
                .cloned()
                .ok_or_else(|| {
                    format!("class '{name}' has an inconsistent C3 method resolution order")
                })?;
            mro.push(candidate.clone());
            for sequence in &mut sequences {
                if sequence.first() == Some(&candidate) {
                    sequence.remove(0);
                }
            }
        }
        visiting.pop();
        completed.insert(name.to_owned(), mro.clone());
        Ok(mro)
    }
    resolve(name, bases, &mut Vec::new(), &mut BTreeMap::new())
}
