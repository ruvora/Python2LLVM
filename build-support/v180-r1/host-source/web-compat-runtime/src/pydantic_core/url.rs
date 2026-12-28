//! Owner-thread URL objects using the same WHATWG URL engine as the pinned
//! pydantic-core. Multi-host normalization follows its native URL validator.
//! See compat/web/pydantic-port/UPSTREAM-LICENSE for upstream MIT terms.
use super::*;
use ::url::{ParseError, Position, Url};
use num_traits::ToPrimitive;
use std::cmp::Ordering;
use std::fmt::Write;
mod plan;
pub(super) use plan::UrlPlan;

#[derive(Clone, Debug)]
pub(crate) struct UrlValue {
    primary: Url,
    extras: Vec<Url>,
    empty_path: bool,
    multi: bool,
}

fn special(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp" | "file")
}

fn empty_path(url: &Url, input: &str, preserve: bool) -> bool {
    if !preserve || url.path() != "/" || !special(url.scheme()) {
        return false;
    }
    let authority = input
        .split_once(':')
        .map_or("", |(_, rest)| rest)
        .trim_start_matches('/');
    !authority
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .contains('/')
}

fn unicode_host(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    if !special(url.scheme()) || !host.split('.').any(|label| label.starts_with("xn--")) {
        return Some(host.into());
    }
    let labels = host
        .split('.')
        .map(|label| match label.strip_prefix("xn--") {
            Some(encoded) => idna::punycode::decode_to_string(encoded),
            None => Some(label.to_owned()),
        })
        .collect::<Option<Vec<_>>>()?;
    Some(labels.join("."))
}

fn url_string(url: &Url, empty_path: bool, unicode: bool) -> String {
    let mut text = url.as_str().to_owned();
    if empty_path {
        let start = url[..Position::BeforePath].len();
        let end = url[..Position::AfterPath].len();
        text.replace_range(start..end, "");
    }
    if unicode {
        if let Some(host) = unicode_host(url) {
            let start = url[..Position::BeforeHost].len();
            let end = url[..Position::AfterHost].len();
            text.replace_range(start..end, &host);
        }
    }
    text
}

impl UrlValue {
    pub(super) fn text(&self, unicode: bool) -> String {
        let mut result = url_string(&self.primary, self.empty_path, unicode);
        if !self.extras.is_empty() {
            let mut authorities = String::new();
            for extra in &self.extras {
                let representation = url_string(extra, extra.path() == "/", unicode);
                authorities.push_str(&representation[extra.scheme().len() + 3..]);
                authorities.push(',');
            }
            result.insert_str(self.primary.scheme().len() + 3, &authorities);
        }
        result
    }

    fn path(&self) -> Option<&str> {
        match self.primary.path() {
            "" => None,
            "/" if self.empty_path => None,
            path => Some(path),
        }
    }
}

fn parse(input: &str, preserve: bool, multi: bool) -> Result<UrlValue, String> {
    if input.is_empty() {
        return Err("input is empty".into());
    }
    if !multi {
        let primary = Url::parse(input).map_err(|error| error.to_string())?;
        return Ok(UrlValue {
            empty_path: empty_path(&primary, input, preserve),
            primary,
            extras: Vec::new(),
            multi,
        });
    }
    let trimmed = input.trim_start_matches(|c: char| c <= ' ');
    let (scheme, host_path) = trimmed
        .split_once(':')
        .ok_or_else(|| ParseError::RelativeUrlWithoutBase.to_string())?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return Err(ParseError::RelativeUrlWithoutBase.to_string());
    }
    let normalized_scheme = scheme.to_ascii_lowercase();
    let authority = host_path.trim_start_matches(['/', '\\']);
    let prefix = &input[..input.len() - authority.len()];
    let host_end = authority
        .find(|c| matches!(c, '/' | '?' | '#') || c == '\\' && special(&normalized_scheme))
        .unwrap_or(authority.len());
    let mut hosts = authority[..host_end].split(',').collect::<Vec<_>>();
    let last = hosts.pop().expect("split retains final host");
    let last = format!("{prefix}{last}{}", &authority[host_end..]);
    let primary = Url::parse(&last).map_err(|error| error.to_string())?;
    let extra_scheme = if special(primary.scheme()) {
        primary.scheme()
    } else {
        "x"
    };
    let mut extras = Vec::with_capacity(hosts.len());
    if !hosts.is_empty() && !primary.has_host() {
        return Err(ParseError::EmptyHost.to_string());
    }
    for host in hosts {
        if host.is_empty() {
            return Err(ParseError::EmptyHost.to_string());
        }
        let extra =
            Url::parse(&format!("{extra_scheme}://{host}")).map_err(|error| error.to_string())?;
        if !extra.has_host() {
            return Err(ParseError::EmptyHost.to_string());
        }
        extras.push(extra);
    }
    Ok(UrlValue {
        empty_path: empty_path(&primary, &last, preserve),
        primary,
        extras,
        multi,
    })
}

fn from_value(heap: &Heap, value: &Value) -> RuntimeResult<Option<Rc<UrlValue>>> {
    let Some(object) = value.object() else {
        return Ok(None);
    };
    if heap.kind(object)? != ObjectKind::Instance {
        return Ok(None);
    }
    if let Some(NativeInstancePayload::Pydantic(data)) = heap.native_instance_payload(object)? {
        if let PydanticObject::Url(url) = &*data {
            return Ok(Some(url.clone()));
        }
    }
    Ok(None)
}

fn new_url(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    construct(heap, env, call, false)
}

fn new_multi(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    construct(heap, env, call, true)
}

fn construct(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    multi: bool,
) -> RuntimeResult<Value> {
    let (class, call) = constructor_arguments(call)?;
    let name = if multi { "MultiHostUrl" } else { "Url" };
    let title = if multi { "multi-host-url" } else { "url" };
    let args = parse_arguments(&call, name, &["url", "preserve_empty_path"], 1, 1)?;
    let preserve = match args[1].as_ref() {
        None => false,
        Some(Value::Bool(value)) => *value,
        _ => {
            return Err(RuntimeError::TypeError(
                "preserve_empty_path must be a boolean".into(),
            ));
        }
    };
    let input = args[0].as_ref().expect("required URL");
    let module =
        env.ok_or_else(|| RuntimeError::TypeError("missing pydantic-core module".into()))?;
    let text = if let Some(existing) = from_value(heap, input)? {
        if existing.multi == multi {
            return allocate(heap, class, PydanticObject::Url(existing));
        }
        existing.text(false)
    } else {
        match json::input_bytes(heap, input) {
            Ok(bytes) => String::from_utf8(bytes)
                .map_err(|_| RuntimeError::ValueError("URL input must be valid UTF-8".into()))?,
            Err(RuntimeError::TypeError(_)) => {
                return schema::invalid_input(
                    heap,
                    module,
                    title,
                    "url_type",
                    "URL input should be a string or URL".into(),
                    input.clone(),
                    None,
                );
            }
            Err(error) => return Err(error),
        }
    };
    match parse(&text, preserve, multi) {
        Ok(parsed) => allocate(heap, class, PydanticObject::Url(Rc::new(parsed))),
        Err(error) => schema::invalid_input(
            heap,
            module,
            title,
            "url_parsing",
            format!("Input should be a valid URL, {error}"),
            input.clone(),
            Some(serde_json::json!({"error": error})),
        ),
    }
}

fn url_data(heap: &Heap, env: Option<ObjectHandle>) -> RuntimeResult<Rc<UrlValue>> {
    match &*payload(heap, env)? {
        PydanticObject::Url(value) => Ok(value.clone()),
        _ => Err(RuntimeError::TypeError("expected pydantic-core URL".into())),
    }
}

fn text_value(value: Option<&str>) -> Value {
    value.map(Value::from).unwrap_or(Value::None)
}

fn scheme(h: &mut Heap, e: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(url_data(h, e)?.primary.scheme()))
}
fn host(h: &mut Heap, e: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(text_value(url_data(h, e)?.primary.host_str()))
}
fn username(h: &mut Heap, e: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = url_data(h, e)?;
    let name = data.primary.username();
    Ok(text_value((!name.is_empty()).then_some(name)))
}
fn password(h: &mut Heap, e: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(text_value(url_data(h, e)?.primary.password()))
}
fn port(h: &mut Heap, e: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(url_data(h, e)?
        .primary
        .port_or_known_default()
        .map(|p| Value::from(i64::from(p)))
        .unwrap_or(Value::None))
}
fn path(h: &mut Heap, e: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(text_value(url_data(h, e)?.path()))
}
fn query(h: &mut Heap, e: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(text_value(url_data(h, e)?.primary.query()))
}
fn fragment(h: &mut Heap, e: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(text_value(url_data(h, e)?.primary.fragment()))
}
fn unicode_host_method(
    h: &mut Heap,
    e: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(unicode_host(&url_data(h, e)?.primary)
        .map(Value::from)
        .unwrap_or(Value::None))
}

fn query_params(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = url_data(heap, env)?;
    let list = heap.list(Vec::new())?;
    let _list = heap.root(Value::Object(list))?;
    for (key, value) in data.primary.query_pairs() {
        let pair = heap.tuple(vec![
            Value::from(key.into_owned()),
            Value::from(value.into_owned()),
        ])?;
        heap.list_append(list, Value::Object(pair))?;
    }
    Ok(Value::Object(list))
}

fn hosts(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = url_data(heap, env)?;
    let list = heap.list(Vec::new())?;
    let _list = heap.root(Value::Object(list))?;
    for url in data
        .extras
        .iter()
        .chain(data.primary.has_host().then_some(&data.primary))
    {
        let host = heap.dict()?;
        let _host = heap.root(Value::Object(host))?;
        for (key, value) in [
            (
                "username",
                text_value((!url.username().is_empty()).then_some(url.username())),
            ),
            ("password", text_value(url.password())),
            ("host", text_value(url.host_str())),
            (
                "port",
                url.port_or_known_default()
                    .map(|p| Value::from(i64::from(p)))
                    .unwrap_or(Value::None),
            ),
        ] {
            heap.dict_set(host, Value::from(key), value)?;
        }
        heap.list_append(list, Value::Object(host))?;
    }
    Ok(Value::Object(list))
}

fn url_str(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    Ok(Value::from(url_data(heap, env)?.text(false)))
}

fn url_repr(heap: &mut Heap, env: Option<ObjectHandle>, _: BoundCall) -> RuntimeResult<Value> {
    let data = url_data(heap, env)?;
    let name = if data.multi { "MultiHostUrl" } else { "Url" };
    Ok(Value::from(format!("{name}('{}')", data.text(false))))
}

fn unicode_string(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    _: BoundCall,
) -> RuntimeResult<Value> {
    Ok(Value::from(url_data(heap, env)?.text(true)))
}

fn equals(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    compare(heap, env, call, |order| order == Ordering::Equal)
}

fn not_equals(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    compare(heap, env, call, |order| order != Ordering::Equal)
}

fn compare(
    heap: &Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    matches: fn(Ordering) -> bool,
) -> RuntimeResult<Value> {
    let left = url_data(heap, env)?;
    let args = parse_arguments(&call, "URL comparison", &["other"], 1, 1)?;
    let Some(right) = from_value(heap, args[0].as_ref().expect("required other"))? else {
        return Ok(Value::NotImplemented);
    };
    if left.multi != right.multi {
        return Ok(Value::NotImplemented);
    }
    Ok(Value::Bool(matches(
        left.text(left.multi).cmp(&right.text(right.multi)),
    )))
}

const USERINFO: &percent_encoding::AsciiSet = &percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'=')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'|')
    .add(b'%');

fn append_host(
    heap: &Heap,
    output: &mut String,
    fields: &[Option<Value>],
    encode: bool,
) -> RuntimeResult<()> {
    let mut strings = Vec::new();
    for value in &fields[..3] {
        strings.push(match value {
            None | Some(Value::None) => None,
            Some(value) => {
                Some(heap.native_unicode(value)?.ok_or_else(|| {
                    RuntimeError::TypeError("URL component must be a string".into())
                })?)
            }
        });
    }
    let [host, username, password] = strings.as_slice() else {
        unreachable!()
    };
    for (index, value) in [(0, username), (1, password)] {
        if index == 1 && password.is_some() {
            output.push(':');
        }
        if let Some(value) = value {
            if encode {
                write!(
                    output,
                    "{}",
                    percent_encoding::percent_encode(value.as_bytes(), USERINFO)
                )
                .expect("String write");
            } else {
                output.push_str(value);
            }
        }
    }
    if username.is_some() || password.is_some() {
        output.push('@');
    }
    if let Some(host) = host {
        output.push_str(host);
    }
    if let Some(value) = fields[3].as_ref().filter(|value| **value != Value::None) {
        let port = heap
            .native_integer(value)?
            .and_then(|value| value.to_u16())
            .ok_or_else(|| {
                RuntimeError::TypeError("URL port must be an unsigned 16-bit integer".into())
            })?;
        write!(output, ":{port}").expect("String write");
    }
    Ok(())
}

fn build_url(heap: &mut Heap, env: Option<ObjectHandle>, call: BoundCall) -> RuntimeResult<Value> {
    build(heap, env, call, false)
}

fn build_multi(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
) -> RuntimeResult<Value> {
    build(heap, env, call, true)
}

fn build(
    heap: &mut Heap,
    env: Option<ObjectHandle>,
    call: BoundCall,
    multi: bool,
) -> RuntimeResult<Value> {
    let names = [
        "scheme",
        "host",
        "username",
        "password",
        "port",
        "path",
        "query",
        "fragment",
        if multi { "hosts" } else { "encode_credentials" },
    ];
    let args = parse_arguments(&call, "URL.build", &names, 0, 1)?;
    let scheme = heap
        .native_unicode(args[0].as_ref().expect("required scheme"))?
        .ok_or_else(|| RuntimeError::TypeError("URL scheme must be a string".into()))?;
    let mut text = format!("{scheme}://");
    if multi && args[8].as_ref().is_some_and(|value| *value != Value::None) {
        if args[1..5]
            .iter()
            .flatten()
            .any(|value| *value != Value::None)
        {
            return Err(RuntimeError::ValueError(
                "expected one of `hosts` or singular values to be set.".into(),
            ));
        }
        let hosts = get_iterator(heap, args[8].clone().expect("hosts"))?;
        let mut first = true;
        while let Some(item) = iterator_next(heap, &hosts.get()?)? {
            let value = item.get()?;
            let Some(item) = value.object() else {
                return Err(RuntimeError::TypeError(
                    "URL host must be a dictionary".into(),
                ));
            };
            if heap.kind(item)? != ObjectKind::Dict {
                return Err(RuntimeError::TypeError(
                    "URL host must be a dictionary".into(),
                ));
            }
            let fields = ["host", "username", "password", "port"]
                .into_iter()
                .map(|name| heap.dict_get(item, &Value::from(name)))
                .collect::<RuntimeResult<Vec<_>>>()?;
            if fields.iter().flatten().all(|value| *value == Value::None) {
                return Err(RuntimeError::ValueError("empty host entry".into()));
            }
            if !first {
                text.push(',');
            }
            first = false;
            append_host(heap, &mut text, &fields, false)?;
        }
    } else {
        if args[1].as_ref().is_none_or(|value| *value == Value::None) {
            return Err(RuntimeError::ValueError("URL.build requires a host".into()));
        }
        let encode = args[8].as_ref() == Some(&Value::Bool(true));
        append_host(heap, &mut text, &args[1..5], encode)?;
    }
    for (delimiter, value) in [('/', &args[5]), ('?', &args[6]), ('#', &args[7])] {
        if let Some(value) = value.as_ref().filter(|value| **value != Value::None) {
            let part = heap
                .native_unicode(value)?
                .ok_or_else(|| RuntimeError::TypeError("URL component must be a string".into()))?;
            text.push(delimiter);
            text.push_str(&part);
        }
    }
    let class = heap.native_method_receiver(env)?;
    let mut call = CallArgs::default();
    call.positional(Value::from(text));
    heap.call_value(class, call)?.get()
}

pub(super) fn initialize(heap: &Heap, module: ObjectHandle) -> RuntimeResult<()> {
    let url = class(heap, module, "Url", BuiltinType::Object, Some(new_url))?;
    let multi = class(
        heap,
        module,
        "MultiHostUrl",
        BuiltinType::Object,
        Some(new_multi),
    )?;
    for (class, build) in [(url, build_url as NativeCode), (multi, build_multi)] {
        for (name, callback) in [
            ("scheme", scheme as NativeCode),
            ("path", path),
            ("query", query),
            ("fragment", fragment),
        ] {
            install_getter(heap, class, name, callback)?;
        }
        install_methods(
            heap,
            class,
            &[
                ("query_params", query_params),
                ("unicode_string", unicode_string),
                ("__str__", url_str),
                ("__repr__", url_repr),
                ("__eq__", equals),
                ("__ne__", not_equals),
            ],
        )?;
        let method = heap.class_method_descriptor(class, "build", None, build)?;
        heap.set_attr(class, "build", Value::Object(method))?;
    }
    for (name, callback) in [
        ("host", host as NativeCode),
        ("port", port),
        ("username", username),
        ("password", password),
    ] {
        install_getter(heap, url, name, callback)?;
    }
    install_methods(heap, url, &[("unicode_host", unicode_host_method)])?;
    install_methods(heap, multi, &[("hosts", hosts)])
}
