//! Environment proxy selection for the supported HTTPX deployment profile.

use reqwest::{Proxy, Url};
use std::{env, ffi::OsString, net::Ipv4Addr};

const NAMES: [&str; 4] = ["http_proxy", "https_proxy", "all_proxy", "no_proxy"];
const BAD_BYPASS: &str = "unsupported NO_PROXY entry (expected a DNS name, IPv4 address or *)";

enum Bypass {
    Exact(String),
    Domain { name: String, subdomains_only: bool },
}

impl Bypass {
    fn parse(entry: &str) -> Result<Self, &'static str> {
        let entry = entry.to_ascii_lowercase();
        if entry == "localhost" || entry.parse::<Ipv4Addr>().is_ok() {
            return Ok(Self::Exact(entry));
        }
        let (subdomains_only, name) = match entry.strip_prefix('.') {
            Some(name) => (true, name),
            None => (false, entry.as_str()),
        };
        let labels = name.strip_suffix('.').unwrap_or(name);
        // Reject numeric lookalikes that the transport's URL parser might
        // canonicalize as IPv4, and patterns outside the supported grammar.
        if !labels.split('.').all(|label| {
            !label.is_empty() && label.len() <= 63
                && !label.starts_with('-') && !label.ends_with('-')
                && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        }) || labels.rsplit('.').next().is_some_and(|label| label.bytes().all(|byte| byte.is_ascii_digit())) {
            return Err(BAD_BYPASS);
        }
        Ok(Self::Domain { name: name.into(), subdomains_only })
    }

    fn matches(&self, host: &str) -> bool {
        match self {
            Self::Exact(name) => host == name,
            Self::Domain { name, subdomains_only } => {
                (!subdomains_only && host == name)
                    || host.strip_suffix(name).is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.'))
            }
        }
    }
}

fn proxy_url(value: Option<OsString>) -> Result<Option<Url>, &'static str> {
    value.map(|value| {
        let text = value.to_str().ok_or("proxy address must use UTF-8")?;
        let url = if text.contains("://") { Url::parse(text) } else { Url::parse(&format!("http://{text}")) }
            .map_err(|_| "invalid proxy address")?;
        if !matches!(url.scheme(), "http" | "https") || url.host().is_none()
            || url.path() != "/" || url.query().is_some() || url.fragment().is_some()
        {
            return Err("unsupported proxy address (expected an HTTP(S) proxy authority)");
        }
        Ok(url)
    }).transpose()
}

pub(super) fn from_environment() -> Result<Option<Proxy>, &'static str> {
    let cgi = env::var_os("REQUEST_METHOD").is_some();
    let mut fallback: [Option<OsString>; NAMES.len()] = Default::default();
    let mut preferred: [Option<OsString>; NAMES.len()] = Default::default();
    for (name, value) in env::vars_os() {
        let Some(name) = name.to_str() else { continue };
        let Some(index) = NAMES.iter().position(|key| name.eq_ignore_ascii_case(key)) else { continue };
        if name.ends_with("_proxy") {
            preferred[index] = Some(value);
        } else if !value.is_empty() && !(cgi && index == 0) {
            fallback[index] = Some(value);
        }
    }
    let [http, https, all, no] = std::array::from_fn(|i| {
        preferred[i].take().or_else(|| fallback[i].take()).filter(|value| !value.is_empty())
    });

    let no = no.as_deref().map_or(Some(""), |value| value.to_str()).ok_or(BAD_BYPASS)?;
    let entries = || no.split(',').map(str::trim).filter(|entry| !entry.is_empty());
    if entries().any(|entry| entry == "*") { return Ok(None); }
    let bypass = entries().map(Bypass::parse).collect::<Result<Vec<_>, _>>()?;
    let http = proxy_url(http)?;
    let https = proxy_url(https)?;
    let all = proxy_url(all)?;
    if http.is_none() && https.is_none() && all.is_none() { return Ok(None); }

    // Reqwest invokes this callback for each destination, including redirects.
    Ok(Some(Proxy::custom(move |url| {
        let host = url.host_str()?;
        if bypass.iter().any(|rule| rule.matches(host)) { return None; }
        match url.scheme() {
            "http" => http.as_ref(),
            "https" => https.as_ref(),
            _ => return None,
        }.or(all.as_ref()).cloned()
    })))
}
