//! A guarded input projection for the reference app's original Item model.
use crate::{Request, request_method_ref, request_raw_path};
use crate::fastapi_routes::{RouteSpec, Routes, Selection};
use serde_json::value::RawValue;
use std::collections::BTreeMap;

pub const SCOPE_EXTENSION: &str = "pyrustc.fastapi.item.v1";
const MAX_PROJECTED_BODY: usize = 64 * 1024;
const ITEM: &[RouteSpec<'static>] = &[
    RouteSpec { id: "create_item", path: "/v1/items/{item_id}", methods: &["POST"] },
];

pub struct ItemInput {
    pub name: String,
    pub name_uses_alias: bool,
    /// The original JSON token. The endpoint bridge uses the same decoder for
    /// string, int, and binary64 input before invoking the original model.
    pub price_token: Box<RawValue>,
    pub quantity: Option<i64>,
    pub details: Option<DetailsInput>,
}

pub struct DetailsInput {
    pub labels: Option<Vec<String>>,
    pub note: Option<Option<String>>,
}

pub fn select(request: &Request) -> Option<ItemInput> {
    let routes = Routes::new(ITEM, false)?;
    if !matches!(routes.select_parts(request_method_ref(request), request_raw_path(request)), Selection::Route { .. }) {
        return None;
    }
    let mut types = request.0.headers.iter().filter(|(name, _)| name == "content-type");
    let (_, content_type) = types.next()?;
    if types.next().is_some() || !content_type.as_slice().eq_ignore_ascii_case(b"application/json") {
        return None;
    }
    bind(request.0.body.as_slice())
}

pub fn bind(body: &[u8]) -> Option<ItemInput> {
    if body.len() > MAX_PROJECTED_BODY {
        return None;
    }
    // Validate the complete JSON document before taking field values. A map
    // retains the last value under the decoded key, like the original decoder.
    let mut fields = serde_json::from_slice::<BTreeMap<String, Box<RawValue>>>(body).ok()?;
    let (name, name_uses_alias) = match (fields.remove("title"), fields.remove("name")) {
        (Some(value), None) => (serde_json::from_str(value.get()).ok()?, true),
        (None, Some(value)) => (serde_json::from_str(value.get()).ok()?, false),
        _ => return None,
    };
    let price_token = fields.remove("price")?;
    if !matches!(price_token.get().as_bytes().first(), Some(b'"' | b'-' | b'0'..=b'9')) {
        return None;
    }
    let quantity = match fields.remove("quantity") {
        Some(value) => Some(serde_json::from_str(value.get()).ok()?),
        None => None,
    };
    let details = match fields.remove("details") {
        Some(value) => Some(bind_details(value.get())?),
        None => None,
    };
    fields.is_empty().then_some(ItemInput { name, name_uses_alias, price_token, quantity, details })
}

fn bind_details(value: &str) -> Option<DetailsInput> {
    let mut fields = serde_json::from_str::<BTreeMap<String, Box<RawValue>>>(value).ok()?;
    let labels = match fields.remove("labels") {
        Some(value) => Some(serde_json::from_str(value.get()).ok()?),
        None => None,
    };
    let note = match fields.remove("note") {
        Some(value) => Some(serde_json::from_str(value.get()).ok()?),
        None => None,
    };
    fields.is_empty().then_some(DetailsInput { labels, note })
}
