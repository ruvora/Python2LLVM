//! Verify the finite middleware plan before publishing the service table.

use crate::hir::service::middleware::{Layer, MiddlewarePlan, Operand, Origin, Response, Selector};

pub(super) fn verify(plan: &MiddlewarePlan) -> Result<(), String> {
    if plan.layers.len() > 64 || plan.handlers.len() > 64 {
        return Err("too many middleware layers or exception handlers".into());
    }
    for layer in &plan.layers {
        match layer {
            Layer::Cors(cors) => {
                for origin in &cors.allow_origins {
                    match origin {
                        Origin::Literal(value) => text(value)?,
                        Origin::Environment { key, default, .. } => {
                            environment(key)?;
                            if let Some(default) = default { text(default)?; }
                        }
                    }
                }
                for value in cors.allow_methods.iter().chain(&cors.allow_headers).chain(&cors.expose_headers) {
                    text(value)?;
                }
            }
            Layer::Http { guards, headers } => {
                for guard in guards {
                    header(&guard.test.header)?;
                    match &guard.test.expected {
                        Some(Operand::Literal(_)) if matches!(guard.test.header.as_str(), "authorization" | "proxy-authorization") => {
                            return Err("middleware credentials must be read from the execution environment".into());
                        }
                        Some(Operand::Literal(value)) => text(value)?,
                        Some(Operand::RequiredEnvironment(key)) => environment(key)?,
                        None => {}
                    }
                    response(&guard.response)?;
                }
                for change in headers {
                    header(&change.name)?;
                    text(&change.value)?;
                }
            }
        }
    }
    for handler in &plan.handlers {
        if let Selector::Status(status) = handler.selector
            && !(200..=599).contains(&status)
        {
            return Err("invalid exception handler status".into());
        }
        response(&handler.response)?;
    }
    Ok(())
}

fn environment(key: &str) -> Result<(), String> {
    if key.is_empty() || key.contains(['=', '\0']) {
        Err("invalid middleware environment key".into())
    } else {
        Ok(())
    }
}

fn response(value: &Response) -> Result<(), String> {
    if !(200..=599).contains(&value.status) || matches!(value.status, 204 | 304) && !value.body.is_empty() {
        return Err("invalid static middleware response".into());
    }
    for (name, value) in &value.headers {
        header(name)?;
        text(value)?;
    }
    Ok(())
}

fn header(name: &str) -> Result<(), String> {
    if name.is_empty() || name.bytes().any(|c| !c.is_ascii_lowercase() && !c.is_ascii_digit()
        && !b"!#$%&'*+-.^`_|~".contains(&c))
        || matches!(name, "content-length" | "transfer-encoding" | "connection" | "upgrade" | "trailer")
    {
        return Err("invalid or transport-owned middleware header".into());
    }
    Ok(())
}

fn text(value: &str) -> Result<(), String> {
    if value.chars().any(|c| c > '\u{ff}' || c == '\u{7f}' || c < ' ' && c != '\t') {
        return Err("invalid Latin-1 middleware header value".into());
    }
    Ok(())
}
