//! Restricted route selection for a frozen FastAPI registration snapshot.
//! Framework dependency, model validation and endpoint execution remain with the caller.
use crate::{Request, request_method_ref, request_raw_path};
use std::borrow::Cow;

pub struct RouteSpec<'a> {
    pub id: &'a str,
    pub path: &'a str,
    pub methods: &'a [&'a str],
}

#[derive(Debug, PartialEq, Eq)]
pub enum PathParameter {
    Text(String),
    Integer(i64),
    OutOfRange,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Selection<'a> {
    Route { index: usize, params: Vec<(&'a str, PathParameter)> },
    MethodNotAllowed { index: usize },
    Redirect,
    NotFound,
}

pub struct Routes<'a> {
    routes: &'a [RouteSpec<'a>],
    redirect_slashes: bool,
}

impl<'a> Routes<'a> {
    pub fn new(routes: &'a [RouteSpec<'a>], redirect_slashes: bool) -> Option<Self> {
        if routes.iter().any(|route| route.methods.is_empty() || !valid_path(route.path)) {
            return None;
        }
        Some(Self { routes, redirect_slashes })
    }

    pub fn route(&self, index: usize) -> &RouteSpec<'a> {
        &self.routes[index]
    }

    pub fn select(&self, request: &Request) -> Selection<'a> {
        self.select_parts(request_method_ref(request), request_raw_path(request))
    }

    pub fn select_parts(&self, method: &str, raw_path: &[u8]) -> Selection<'a> {
        select_registered(self.routes.iter().map(|route| (route.path, route.methods)),
                          self.redirect_slashes, method, raw_path)
    }
}

pub fn valid_path(path: &str) -> bool {
    if !path.starts_with('/') {
        return false;
    }
    let mut names = Vec::new();
    for segment in path.split('/') {
        if !segment.contains(['{', '}']) {
            continue;
        }
        let Some((name, _)) = parameter(segment) else { return false };
        if names.contains(&name) {
            return false;
        }
        names.push(name);
    }
    true
}

/// Select among previously validated registrations, in priority order.
pub fn select_registered<'a, M: AsRef<str> + 'a>(
    routes: impl Iterator<Item = (&'a str, &'a [M])> + Clone,
    redirect_slashes: bool,
    method: &str,
    raw_path: &[u8],
) -> Selection<'a> {
    let decoded = decode_path(raw_path);
    let path = String::from_utf8_lossy(&decoded);
    let mut partial = None;
    for (index, (pattern, methods)) in routes.clone().enumerate() {
        if let Some(params) = match_segments(pattern, &path) {
            if methods.iter().any(|value| value.as_ref() == method) {
                return Selection::Route { index, params };
            }
            partial.get_or_insert(index);
        }
    }
    if let Some(index) = partial {
        return Selection::MethodNotAllowed { index };
    }
    if redirect_slashes && path != "/" {
        let alternate = if path.ends_with('/') {
            Cow::Borrowed(path.trim_end_matches('/'))
        } else {
            Cow::Owned(format!("{path}/"))
        };
        if routes.into_iter().any(|(pattern, _)| match_segments(pattern, &alternate).is_some()) {
            return Selection::Redirect;
        }
    }
    Selection::NotFound
}

#[derive(Clone, Copy)]
enum Converter {
    Str,
    Int,
}

/// Immutable route pattern prepared once when the Native service starts.
pub struct RoutePattern {
    prefix: String,
    tail: Vec<RouteSegment>,
}

enum RouteSegment {
    Literal(String),
    Capture(String, Converter),
}

impl RoutePattern {
    pub fn compile(path: &str) -> Option<Self> {
        if !valid_path(path) {
            return None;
        }
        let Some(split) = path.find('{') else {
            return Some(Self { prefix: path.into(), tail: Vec::new() });
        };
        let (prefix, tail) = path.split_at(split);
        let tail = tail.split('/').map(|segment| match parameter(segment) {
            Some((name, converter)) => RouteSegment::Capture(name.into(), converter),
            None => RouteSegment::Literal(segment.into()),
        }).collect();
        Some(Self { prefix: prefix.into(), tail })
    }

    fn matches(&self, path: &str) -> bool {
        let Some(path) = path.strip_prefix(&self.prefix) else {
            return false;
        };
        if self.tail.is_empty() {
            return path.is_empty();
        }
        let mut actual = path.split('/');
        self.tail.iter().all(|segment| match (segment, actual.next()) {
            (RouteSegment::Literal(expected), Some(text)) => expected == text,
            (RouteSegment::Capture(_, Converter::Str), Some(text)) => !text.is_empty(),
            (RouteSegment::Capture(_, Converter::Int), Some(text)) => {
                !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
            }
            _ => false,
        }) && actual.next().is_none()
    }

    fn captures(&self, path: &str) -> Vec<(&str, PathParameter)> {
        self.tail.iter().zip(path[self.prefix.len()..].split('/'))
            .filter_map(|(segment, text)| match segment {
                RouteSegment::Capture(name, Converter::Str) => Some((name.as_str(), PathParameter::Text(text.into()))),
                RouteSegment::Capture(name, Converter::Int) => Some((name.as_str(),
                    text.parse().map_or(PathParameter::OutOfRange, PathParameter::Integer))),
                RouteSegment::Literal(_) => None,
            }).collect()
    }
}

pub fn select_compiled<'a>(
    routes: impl Iterator<Item = (&'a RoutePattern, &'a [String])> + Clone,
    redirect_slashes: bool,
    method: &str,
    raw_path: &[u8],
) -> Selection<'a> {
    let decoded = decode_path(raw_path);
    let path = String::from_utf8_lossy(&decoded);
    let mut partial = None;
    for (index, (pattern, methods)) in routes.clone().enumerate() {
        if pattern.matches(&path) {
            if methods.iter().any(|value| value == method) {
                return Selection::Route { index, params: pattern.captures(&path) };
            }
            partial.get_or_insert(index);
        }
    }
    if let Some(index) = partial {
        return Selection::MethodNotAllowed { index };
    }
    if redirect_slashes && path != "/" {
        let alternate = if path.ends_with('/') {
            Cow::Borrowed(path.trim_end_matches('/'))
        } else {
            Cow::Owned(format!("{path}/"))
        };
        if routes.into_iter().any(|(pattern, _)| pattern.matches(&alternate)) {
            return Selection::Redirect;
        }
    }
    Selection::NotFound
}

fn parameter(segment: &str) -> Option<(&str, Converter)> {
    let inner = segment.strip_prefix('{')?.strip_suffix('}')?;
    let (name, converter) = match inner.split_once(':') {
        None => (inner, Converter::Str),
        Some((name, "str")) => (name, Converter::Str),
        Some((name, "int")) => (name, Converter::Int),
        _ => return None,
    };
    let mut bytes = name.bytes();
    let start = bytes.next()?;
    (start.is_ascii_alphabetic() || start == b'_')
        .then_some(())?;
    bytes.all(|ch| ch.is_ascii_alphanumeric() || ch == b'_').then_some((name, converter))
}

fn match_segments<'a>(pattern: &'a str, path: &str) -> Option<Vec<(&'a str, PathParameter)>> {
    let mut actual = path.split('/');
    let mut params = Vec::new();
    for segment in pattern.split('/') {
        let actual = actual.next()?;
        if let Some((name, converter)) = parameter(segment) {
            if actual.is_empty() {
                return None;
            }
            let value = match converter {
                Converter::Str => PathParameter::Text(actual.to_string()),
                Converter::Int if actual.bytes().all(|byte| byte.is_ascii_digit()) => {
                    actual.parse().map_or(PathParameter::OutOfRange, PathParameter::Integer)
                }
                Converter::Int => return None,
            };
            params.push((name, value));
        } else if segment != actual {
            return None;
        }
    }
    actual.next().is_none().then_some(params)
}

fn decode_path(path: &[u8]) -> Cow<'_, [u8]> {
    if !path.contains(&b'%') {
        return Cow::Borrowed(path);
    }
    let hex = |byte: u8| (byte as char).to_digit(16).map(|digit| digit as u8);
    let mut bytes = Vec::with_capacity(path.len());
    let mut offset = 0;
    while offset < path.len() {
        if let [b'%', high, low] = path.get(offset..offset + 3).unwrap_or_default()
            && let (Some(high), Some(low)) = (hex(*high), hex(*low))
        {
            bytes.push(high * 16 + low);
            offset += 3;
            continue;
        }
        bytes.push(path[offset]);
        offset += 1;
    }
    Cow::Owned(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_route_selection_preserves_registration_semantics() {
        let routes = [
            ("/docs", "GET"),
            ("/items/{number:int}/view", "GET"),
            ("/items/{name}/view", "PUT"),
            ("/items/{name}/view", "GET"),
            ("/items/summary", "GET"),
            ("/{name}", "GET"),
        ];
        let methods = routes.map(|(_, method)| [method.to_owned()]);
        let patterns = routes.map(|(path, _)| RoutePattern::compile(path).unwrap());
        for (method, path) in [
            ("GET", "/docs"), ("POST", "/docs"), ("GET", "/items/42/view"),
            ("GET", "/items/999999999999999999999/view"), ("PUT", "/items/42/view"),
            ("GET", "/items/a%20b/view"), ("GET", "/items/%ED%95%9C/view"),
            ("GET", "/items/a%2Fb/view"), ("GET", "/items/%FF/view"),
            ("POST", "/items/foo/view"), ("GET", "/items//view"),
            ("GET", "/items/summary"), ("GET", "/items/summary/"),
            ("GET", "/items/7/view/"), ("GET", "/"),
        ] {
            let raw = path.as_bytes();
            let old = routes.iter().zip(&methods).map(|((pattern, _), method)| (*pattern, method.as_slice()));
            let compiled = patterns.iter().zip(&methods).map(|(pattern, method)| (pattern, method.as_slice()));
            assert_eq!(select_compiled(compiled, true, method, raw),
                       select_registered(old, true, method, raw), "{method} {path}");
        }
    }
}
