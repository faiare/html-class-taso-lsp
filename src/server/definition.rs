//! 定義への答え。

use std::collections::HashMap;
use std::path::Path;

use lsp_types::{Position, Uri};
use serde_json::{Value, json};

use super::position::Positions;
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
    let mut files: HashMap<&Path, Option<(Uri, Positions)>> = HashMap::new();
    let places = pointed.places.iter().filter_map(|place| {
        // 位置は先頭から数えるので、ファイルごとにまとめて求める。
        let file = files.entry(&place.path).or_insert_with(|| {
            let source = snapshot.text(&place.path)?;
            let places = pointed.places.iter();
            let same = places.filter(|other| other.path == place.path);
            let ranges = same.flat_map(|place| [place.range, place.rule]);
            let positions = client.encoding.positions(source.as_bytes(), ranges);
            Some((snapshot.uri(&place.path)?, positions))
        });
        let (uri, positions) = file.as_ref()?;
        let name = positions.range(place.range);
        if !client.definition_links {
            return Some(json!({ "uri": uri, "range": name }));
        }
        Some(json!({
            "originSelectionRange": origin,
            "targetUri": uri,
            "targetRange": positions.range(place.rule),
            "targetSelectionRange": name,
        }))
    });
    let places: Vec<Value> = places.collect();
    // どのファイルも、索引に入れた後に消えていれば、指すものがない。
    if places.is_empty() {
        return Value::Null;
    }
    Value::Array(places)
}
