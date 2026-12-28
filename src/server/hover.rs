//! ホバーへの答え。

use std::path::Path;

use lsp_types::Position;
use serde_json::{Value, json};

use super::query::{Client, Snapshot};

pub fn answer(snapshot: &Snapshot, path: &Path, position: Position, client: Client) -> Value {
    let Some(page) = snapshot.page(path) else {
        return Value::Null;
    };
    let offset = client.encoding.at(&page.source, position);
    let text = |path: &Path| snapshot.text(path);
    let Some(hover) = crate::hover::hover(&snapshot.index, path, &page, offset, text) else {
        return Value::Null;
    };
    let rules = hover.rules.iter();
    let (kind, value) = if client.markdown {
        let blocks: Vec<_> = rules.map(|rule| fenced(rule)).collect();
        ("markdown", blocks.join("\n\n"))
    } else {
        ("plaintext", hover.rules.join("\n\n"))
    };
    json!({
        "contents": { "kind": kind, "value": value },
        "range": client.encoding.range(page.source.as_bytes(), hover.range),
    })
}

/// `rule` の中のどの `` ` `` の並びよりも長い囲みで、囲んだもの。
fn fenced(rule: &str) -> String {
    let runs = rule.split(|character| character != '`').map(str::len);
    let fence = "`".repeat(runs.max().unwrap_or_default().max(2) + 1);
    format!("{fence}css\n{rule}\n{fence}")
}
