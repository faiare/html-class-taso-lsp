//! ホバーへの答え。

use std::path::Path;

use lsp_types::Position;
use serde_json::{Value, json};

use super::query::{Client, Snapshot};
use crate::hover::Rule;
use crate::language::Syntax;
use crate::locale::localized;

pub fn answer(snapshot: &Snapshot, path: &Path, position: Position, client: Client) -> Value {
    let Some(page) = snapshot.page(path) else {
        return Value::Null;
    };
    let offset = client.encoding.at(&page.source, position);
    let text = |path: &Path| snapshot.text(path);
    let Some(hover) = crate::hover::hover(&snapshot.index, path, &page, offset, text) else {
        return Value::Null;
    };
    let omitted = hover.omitted;
    let omitted = (omitted > 0).then(|| {
        localized!(
            client.locale,
            "{omitted} more not shown",
            "ほかに {omitted} か所"
        )
    });
    let rules = hover.rules.into_iter();
    let (kind, blocks): (_, Vec<String>) = if client.markdown {
        ("markdown", rules.map(|rule| fenced(&rule)).collect())
    } else {
        ("plaintext", rules.map(|rule| rule.text).collect())
    };
    let blocks: Vec<String> = blocks.into_iter().chain(omitted).collect();
    json!({
        "contents": { "kind": kind, "value": blocks.join("\n\n") },
        "range": client.encoding.range(page.source.as_bytes(), hover.range),
    })
}

/// 中のどの `` ` `` の並びよりも長い囲みで、囲んだもの。
fn fenced(Rule { syntax, text }: &Rule) -> String {
    let runs = text.split(|character| character != '`').map(str::len);
    let fence = "`".repeat(runs.max().unwrap_or_default().max(2) + 1);
    let language = match syntax {
        Syntax::Css => "css",
        Syntax::Scss => "scss",
        Syntax::Less => "less",
    };
    format!("{fence}{language}\n{text}\n{fence}")
}
