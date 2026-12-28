//! 定義への答え。

use std::path::Path;

use lsp_types::Position;
use serde_json::{Value, json};

use super::query::{Client, Snapshot};
use crate::definition::declarations;

pub fn answer(snapshot: &Snapshot, path: &Path, position: Position, client: Client) -> Value {
    let Some(page) = snapshot.page(path) else {
        return Value::Null;
    };
    let offset = client.encoding.at(&page.source, position);
    let Some(pointed) = declarations(&snapshot.index, path, &page, offset) else {
        return Value::Null;
    };
    let origin = client.encoding.range(page.source.as_bytes(), pointed.range);
    let places = pointed.places.iter().filter_map(|place| {
        let source = snapshot.text(&place.path)?;
        let uri = snapshot.uri(&place.path)?;
        let name = client.encoding.range(source.as_bytes(), place.range);
        if !client.definition_links {
            return Some(json!({ "uri": uri, "range": name }));
        }
        let rule = client.encoding.range(source.as_bytes(), place.rule);
        Some(json!({
            "originSelectionRange": origin,
            "targetUri": uri,
            "targetRange": rule,
            "targetSelectionRange": name,
        }))
    });
    Value::Array(places.collect())
}
