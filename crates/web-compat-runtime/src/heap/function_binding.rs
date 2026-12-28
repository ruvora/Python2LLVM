//! Python-function diagnostics over the existing public Signature/BindError ABI.
//! Builtins and opaque native wrappers retain their existing binding errors.
use super::*;
use crate::{Argument, BindError, ParameterKind, Signature};

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}
fn names(names: &[&str]) -> String {
    let quoted = names
        .iter()
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>();
    match quoted.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        many => format!(
            "{}, and {}",
            many[..many.len() - 1].join(", "),
            many.last().unwrap()
        ),
    }
}

// Same bounded weighted edit distance used by the existing FunctionType
// keyword diagnostics: case-only replacements cost one, other edits two.
fn suggestion<'a>(name: &str, signature: &'a Signature) -> Option<&'a str> {
    let source = name.as_bytes();
    if source.len() > 40 || signature.parameters.len() > 750 {
        return None;
    }
    let mut selected = None;
    let mut best = usize::MAX;
    for parameter in &signature.parameters {
        if parameter.kind == ParameterKind::PositionalOnly {
            continue;
        }
        let target = parameter.name.as_bytes();
        if target.len() > 40 {
            continue;
        }
        let threshold = ((source.len() + target.len() + 3) * 2 / 6).min(best.saturating_sub(1));
        let mut previous = (0..=target.len())
            .map(|index| index * 2)
            .collect::<Vec<_>>();
        for (i, a) in source.iter().enumerate() {
            let mut row = vec![(i + 1) * 2];
            for (j, b) in target.iter().enumerate() {
                let replacement = if a == b {
                    0
                } else if a.is_ascii_alphabetic()
                    && b.is_ascii_alphabetic()
                    && a.eq_ignore_ascii_case(b)
                {
                    1
                } else {
                    2
                };
                row.push(
                    (previous[j + 1] + 2)
                        .min(row[j] + 2)
                        .min(previous[j] + replacement),
                );
            }
            previous = row;
        }
        let distance = previous[target.len()];
        if distance <= threshold && distance < best {
            best = distance;
            selected = Some(parameter.name.as_str());
        }
    }
    selected
}

fn diagnostic(
    name: &str,
    signature: &Signature,
    call: &CallArgs,
    error: &BindError,
    positional_defaults: usize,
) -> Option<String> {
    let label = format!("{name}()");
    // CP checks all positional-only names when an otherwise unrecognized
    // keyword is encountered, even if that keyword came first in the call.
    if signature.varkw.is_none()
        && matches!(
            error,
            BindError::PositionalOnlyKeyword(_) | BindError::UnexpectedKeyword(_)
        )
    {
        let supplied = signature.parameters.iter().filter(|parameter| parameter.kind == ParameterKind::PositionalOnly
            && call.arguments.iter().any(|argument| matches!(argument, Argument::Keyword(name, _) if *name == parameter.name)))
            .map(|parameter| parameter.name.as_str()).collect::<Vec<_>>();
        if !supplied.is_empty() {
            return Some(format!(
                "{label} got some positional-only arguments passed as keyword arguments: '{}'",
                supplied.join(", ")
            ));
        }
    }
    Some(match error {
        BindError::MissingRequired(missing) => {
            let positional = signature
                .parameters
                .iter()
                .filter(|parameter| {
                    parameter.kind != ParameterKind::KeywordOnly
                        && missing.contains(&parameter.name)
                })
                .map(|parameter| parameter.name.as_str())
                .collect::<Vec<_>>();
            let (missing, kind) = if positional.is_empty() {
                (
                    signature
                        .parameters
                        .iter()
                        .filter(|parameter| {
                            parameter.kind == ParameterKind::KeywordOnly
                                && missing.contains(&parameter.name)
                        })
                        .map(|parameter| parameter.name.as_str())
                        .collect::<Vec<_>>(),
                    "keyword-only",
                )
            } else {
                (positional, "positional")
            };
            format!(
                "{label} missing {} required {kind} argument{}: {}",
                missing.len(),
                plural(missing.len()),
                names(&missing)
            )
        }
        BindError::TooManyPositional { maximum, supplied } => {
            // __defaults__ may be assigned a tuple longer than co_argcount.
            // CP preserves that length even in its displayed negative minimum.
            let minimum = *maximum as i128 - positional_defaults as i128;
            let accepted = if minimum == *maximum as i128 {
                format!("{maximum} positional argument{}", plural(*maximum))
            } else {
                format!("from {minimum} to {maximum} positional arguments")
            };
            let keyword_only = signature.parameters.iter().filter(|parameter| parameter.kind == ParameterKind::KeywordOnly
                && call.arguments.iter().any(|argument| matches!(argument, Argument::Keyword(name, _) if *name == parameter.name))).count();
            let given = if keyword_only == 0 {
                format!("{supplied} {}", if *supplied == 1 { "was" } else { "were" })
            } else {
                format!(
                    "{supplied} positional argument{} (and {keyword_only} keyword-only argument{}) were",
                    plural(*supplied),
                    plural(keyword_only)
                )
            };
            format!("{label} takes {accepted} but {given} given")
        }
        BindError::MultipleValues(parameter) => {
            format!("{label} got multiple values for argument '{parameter}'")
        }
        BindError::DuplicateKeyword(parameter) => {
            format!("{label} got multiple values for keyword argument '{parameter}'")
        }
        BindError::UnexpectedKeyword(parameter) | BindError::PositionalOnlyKeyword(parameter) => {
            let mut message = format!("{label} got an unexpected keyword argument '{parameter}'");
            if let Some(candidate) = suggestion(parameter, signature) {
                message.push_str(&format!(". Did you mean '{candidate}'?"));
            }
            message
        }
        BindError::InvalidSignature(_) => return None,
    })
}

impl Heap {
    pub(super) fn python_function_binding_error(
        &self,
        handle: ObjectHandle,
        signature: &Signature,
        call: &CallArgs,
        error: BindError,
    ) -> RuntimeResult<RuntimeError> {
        let function = self.function_object(handle)?;
        if function.builtin || function.code.is_none() {
            return Ok(RuntimeError::Binding(error));
        }
        let name =
            self.native_unicode(&function.qualname_value)?
                .ok_or(RuntimeError::Unsupported(
                    "Python function qualname has no native string payload",
                ))?;
        let defaults = function
            .defaults
            .map(|defaults| self.tuple_items(defaults).map(|values| values.len()))
            .transpose()?
            .unwrap_or(0);
        Ok(match diagnostic(&name, signature, call, &error, defaults) {
            Some(message) => RuntimeError::TypeError(message),
            None => RuntimeError::Binding(error),
        })
    }
}
