//! Wire binding for the verified lookup route.
use super::{int_value, path_part, bytes_out};
use super::super::{OwnedBytes, Span, INVALID, MAX_BODY, OK};
use serde_json::{Value, json};

fn decode_query(input: &[u8]) -> String {
    let plain: Vec<u8> = input.iter().map(|&byte| if byte == b'+' { b' ' } else { byte }).collect();
    path_part(&plain)
}

fn count_field(query: &[u8]) -> Option<String> {
    query.split(|&ch| ch == b'&').filter_map(|pair| {
        let mut fields = pair.splitn(2, |&ch| ch == b'=');
        (decode_query(fields.next()?) == "count").then(|| decode_query(fields.next().unwrap_or_default()))
    }).last()
}

fn session_cookie(input: &[u8]) -> Option<String> {
    let text: String = input.iter().copied().map(char::from).collect();
    text.split(';').filter_map(|part| {
        let (key, value) = part.split_once('=')?;
        if key.trim() != "session" {
            return None;
        }
        let raw = value.trim();
        if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
            // Cookie quoted pairs can escape a quote or carry an octal byte.
            let mut chars = raw[1..raw.len()-1].chars().peekable();
            let mut value = String::new();
            while let Some(ch) = chars.next() {
                if ch != '\\' {
                    value.push(ch);
                    continue;
                }
                let Some(next) = chars.next() else {
                    value.push(ch);
                    break;
                };
                let mut look = chars.clone();
                if matches!(next, '0'..='3')
                    && let (Some(a), Some(b)) = (look.next().and_then(|c| c.to_digit(8)), look.next().and_then(|c| c.to_digit(8)))
                {
                    chars = look;
                    value.push(char::from((next.to_digit(8).expect("octal") * 64 + a * 8 + b) as u8));
                } else {
                    value.push(next);
                }
            }
            Some(value)
        } else {
            Some(raw.to_owned())
        }
    }).last()
}

fn bind(path: &[u8], query: &[u8], cookie: &[u8], header: Option<&[u8]>,
        default: i64, minimum: i64) -> (i32, Value) {
    let id = path_part(path);
    if id.is_empty() || id.contains('/') {
        return (404, json!({"detail":"Not Found"}));
    }
    let mut errors = Vec::with_capacity(2);
    let item_id = match int_value(&json!(id)) {
        Ok(number) => number,
        Err((kind, message)) => {
            errors.push(json!({"type":kind,"loc":["path","item_id"],"msg":message,"input":id}));
            0
        }
    };
    let mut count = default;
    if let Some(raw) = count_field(query) {
        match int_value(&json!(raw)) {
            Ok(value) if value >= minimum => count = value,
            Ok(_) => errors.push(json!({"type":"greater_than_equal", "loc":["query","count"],
                "msg":format!("Input should be greater than or equal to {minimum}"), "input":raw, "ctx":{"ge":minimum}})),
            Err((kind, message)) => errors.push(json!({"type":kind,"loc":["query","count"],"msg":message,"input":raw})),
        }
    }
    if errors.is_empty() {
        let header = header.map(|bytes| bytes.iter().copied().map(char::from).collect::<String>());
        (OK, json!({"item_id":item_id,"count":count,"cookie":session_cookie(cookie),"header":header}))
    } else {
        (422, json!({"detail":errors}))
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn pyr_http_a5_lookup_bind(path: *const Span, query: *const Span, cookie: *const Span,
                                            header: *const Span, default: i64, minimum: i64,
                                            out: *mut OwnedBytes) -> i32 {
    let (Some(path), Some(query), Some(cookie), Some(out)) =
        (unsafe { (path.as_ref(), query.as_ref(), cookie.as_ref(), out.as_mut()) }) else { return INVALID };
    *out = OwnedBytes::empty();
    let (Some(path), Some(query), Some(cookie)) =
        (unsafe { (path.bytes(MAX_BODY), query.bytes(MAX_BODY), cookie.bytes(MAX_BODY)) }) else { return INVALID };
    let header = unsafe { header.as_ref() }.and_then(|span| unsafe { span.bytes(MAX_BODY) });
    let (status, value) = bind(path, query, cookie, header, default, minimum);
    match bytes_out(out, value.to_string().as_bytes()) {
        OK => status,
        error => error,
    }
}
