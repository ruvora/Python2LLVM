use super::{HttpSource, PathValueRef, Rejection, RequestView, json};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) enum Body {
    Missing,
    Raw(Value),
    Json(Value),
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().copied().map(char::from).collect()
}

fn ascii_hex(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

fn escaped_byte(bytes: &[u8]) -> Option<u8> {
    if let [b'%', high, low, ..] = bytes {
        Some(ascii_hex(*high)? * 16 + ascii_hex(*low)?)
    } else {
        None
    }
}

fn query_component(mut bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if text.is_ascii() && !bytes.iter().any(|byte| matches!(byte, b'%' | b'+')) {
            return text.to_owned();
        }
    }
    let mut result = String::new();
    while let Some((&first, rest)) = bytes.split_first() {
        if escaped_byte(bytes).is_some() {
            let mut escaped = Vec::new();
            while let Some(byte) = escaped_byte(bytes) {
                escaped.push(byte);
                bytes = &bytes[3..];
            }
            result.push_str(&String::from_utf8_lossy(&escaped));
        } else {
            result.push(if first == b'+' {
                ' '
            } else {
                char::from(first)
            });
            bytes = rest;
        }
    }
    result
}

fn cookie_value(value: &str) -> String {
    let Some(quoted) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        return value.into();
    };
    let mut chars = quoted.chars().peekable();
    let mut result = String::new();
    while let Some(character) = chars.next() {
        if character != '\\' {
            result.push(character);
            continue;
        }
        let Some(next) = chars.next() else {
            result.push(character);
            break;
        };
        let mut lookahead = chars.clone();
        if let ('0'..='3', Some(second @ '0'..='7'), Some(third @ '0'..='7')) =
            (next, lookahead.next(), lookahead.next())
        {
            let decoded =
                (next as u8 - b'0') * 64 + (second as u8 - b'0') * 8 + (third as u8 - b'0');
            result.push(char::from(decoded));
            chars = lookahead;
        } else {
            result.push(next);
        }
    }
    result
}

pub(super) struct HttpValues {
    query: BTreeMap<String, Vec<String>>,
    headers: BTreeMap<String, Vec<String>>,
    cookies: BTreeMap<String, String>,
}

impl HttpValues {
    pub(super) fn read(
        request: &RequestView<'_>,
        query_needed: bool,
        headers_needed: bool,
        cookies_needed: bool,
    ) -> Self {
        let mut query = BTreeMap::<_, Vec<_>>::new();
        let mut headers = BTreeMap::<_, Vec<_>>::new();
        let mut cookies = BTreeMap::new();
        for pair in request
            .query
            .split(|&byte| byte == b'&')
            .filter(|pair| query_needed && !pair.is_empty())
        {
            let equals = pair
                .iter()
                .position(|&byte| byte == b'=')
                .unwrap_or(pair.len());
            let name = query_component(&pair[..equals]);
            let value = query_component(pair.get(equals + 1..).unwrap_or_default());
            query.entry(name).or_default().push(value);
        }
        if headers_needed || cookies_needed {
            request.headers.for_each(|key, value| {
                let is_cookie = key.eq_ignore_ascii_case(b"cookie");
                if !headers_needed && !is_cookie {
                    return;
                }
                let value = latin1(value);
                if cookies_needed && is_cookie {
                    for part in value.split(';') {
                        let (key, content) = part.split_once('=').unwrap_or(("", part));
                        let (key, content) = (key.trim(), content.trim());
                        if !key.is_empty() || !content.is_empty() {
                            cookies.insert(key.into(), cookie_value(content));
                        }
                    }
                }
                if headers_needed {
                    headers.entry(latin1(key).to_lowercase()).or_default().push(value);
                }
            });
        }
        Self {
            query,
            headers,
            cookies,
        }
    }

    pub(super) fn select(
        &self,
        request: &RequestView<'_>,
        source: HttpSource,
        key: &str,
        repeated: bool,
    ) -> Option<Value> {
        match source {
            HttpSource::Path => request.path.get(key).map(|value| match value {
                PathValueRef::Integer(value) => Value::from(value),
                PathValueRef::Text(value) => Value::String(value.into()),
            }),
            HttpSource::Cookie => self
                .cookies
                .get(key)
                .map(|value| Value::String(value.clone())),
            HttpSource::Query | HttpSource::Header => {
                let values = if source == HttpSource::Header {
                    self.headers.get(&key.to_ascii_lowercase())?
                } else {
                    self.query.get(key)?
                };
                if repeated {
                    Some(Value::Array(
                        values.iter().cloned().map(Value::String).collect(),
                    ))
                } else {
                    let value = if source == HttpSource::Query {
                        values.last()
                    } else {
                        values.first()
                    };
                    value.cloned().map(Value::String)
                }
            }
        }
    }
}

fn looks_like_json(content: &[u8]) -> bool {
    fn json_mime(content: &str) -> bool {
        let mime = content.split(';').next().unwrap_or("").trim();
        mime.split_once('/').is_some_and(|(category, subtype)| {
            category.eq_ignore_ascii_case("application")
                && (subtype.eq_ignore_ascii_case("json")
                    || subtype.rsplit_once('+')
                        .is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case("json")))
        })
    }

    if content.is_ascii() {
        return json_mime(std::str::from_utf8(content).expect("ASCII header"));
    }
    json_mime(&latin1(content))
}

fn unsupported_encoding(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\xff\xfe")
        || bytes.starts_with(b"\xfe\xff")
        || bytes.first() == Some(&0)
        || bytes.get(1) == Some(&0)
}

pub(super) fn decode_body(request: &RequestView<'_>, required: bool) -> Result<Body, Rejection> {
    if !required || request.body.is_empty() {
        return Ok(Body::Missing);
    }
    if request.body.len() > 64 * 1024 * 1024 {
        return Err(Rejection::unsupported(
            "JSON body exceeds the V175 document limit",
        ));
    }
    if !request.content_type.is_some_and(looks_like_json) {
        return std::str::from_utf8(request.body)
            .map(|text| Body::Raw(Value::String(text.into())))
            .map_err(|_| Rejection::unsupported("non-UTF-8 raw body"));
    }
    if unsupported_encoding(request.body) {
        return Err(Rejection::unsupported(
            "JSON encodings other than UTF-8 are outside the Native body profile",
        ));
    }
    let bytes = request
        .body
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(request.body);
    let text = std::str::from_utf8(bytes).map_err(|_| Rejection {
        status: Some(400),
        issues: Vec::new(),
        detail: Some("There was an error parsing the body".into()),
    })?;
    json::parse(text).map(Body::Json)
}
