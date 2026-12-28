//! Ordered literal projections of bound parameters and stored attributes.
use super::*;

pub(crate) enum Read<'a> {
    Local { slot: u32, fields: Vec<&'a str> },
    Text(&'a str),
    Bool(bool),
    None,
}

pub(crate) fn analyze<'a>(
    expression: &'a p::Expr,
    local_slot: impl Fn(&str) -> Option<u32>,
) -> Option<Vec<(&'a str, Read<'a>)>> {
    let p::Expr::Dict(record) = expression else {
        return None;
    };
    if record.values.is_empty() || record.values.len() > 16 {
        return None;
    }
    let mut names = BTreeSet::new();
    let mut has_fields = false;
    let fields = record
        .keys
        .iter()
        .zip(&record.values)
        .map(|(key, value)| {
            let p::Expr::Constant(key) = key.as_ref()? else {
                return None;
            };
            let p::Constant::Str(key) = &key.value else {
                return None;
            };
            if !names.insert(key.as_str()) {
                return None;
            }
            let value = match value {
                p::Expr::Constant(value) => match &value.value {
                    p::Constant::Str(text) => Read::Text(text),
                    p::Constant::Bool(boolean) => Read::Bool(*boolean),
                    p::Constant::None => Read::None,
                    _ => return None,
                },
                mut field => {
                    let mut path = Vec::new();
                    while let p::Expr::Attribute(attribute) = field {
                        if path.len() >= 4 || attribute.attr.as_str().starts_with("__") {
                            return None;
                        }
                        path.push(attribute.attr.as_str());
                        field = &attribute.value;
                    }
                    let p::Expr::Name(root) = field else {
                        return None;
                    };
                    path.reverse();
                    has_fields |= !path.is_empty();
                    Read::Local {
                        slot: local_slot(root.id.as_str())?,
                        fields: path,
                    }
                }
            };
            Some((key.as_str(), value))
        })
        .collect::<Option<Vec<_>>>()?;
    has_fields.then_some(fields)
}
