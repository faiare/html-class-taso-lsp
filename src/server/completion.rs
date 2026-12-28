//! 補完への答え。候補は [`crate::completion`] が選ぶ。

use std::path::Path;

use lsp_types::{CompletionItemKind, Position};
use serde_json::{Value, json};

use super::query::{Client, Snapshot};
use crate::completion::{ItemKind, complete};

/// 打つと候補を開く文字。名前の文字では、相手が自分で開く。
const TRIGGERS: [&str; 9] = ["\"", "'", "`", " ", ":", "-", ".", "/", "!"];

pub fn options() -> Value {
    json!({ "triggerCharacters": TRIGGERS })
}

pub fn answer(snapshot: &Snapshot, path: &Path, position: Position, client: Client) -> Value {
    let Some(page) = snapshot.page(path) else {
        return Value::Null;
    };
    let offset = client.encoding.at(&page.source, position);
    let Some(found) = complete(&snapshot.index, path, &page, offset) else {
        return Value::Null;
    };
    // 行と列は先頭から数えるので、候補ごとに求めない。
    let range = client.encoding.range(page.source.as_bytes(), found.range);
    let items = found.items.into_iter().enumerate().map(|(order, item)| {
        let kind = match item.kind {
            ItemKind::Class => CompletionItemKind::CLASS,
            ItemKind::Utility => CompletionItemKind::VALUE,
            ItemKind::Variant => CompletionItemKind::MODULE,
        };
        let mut shown = json!({
            "label": item.label,
            "kind": kind,
            "sortText": format!("{order:04}"),
            "textEdit": { "range": range, "newText": item.text },
        });
        // 省けば、相手は `label` で絞り込む。
        if item.text != item.label {
            shown["filterText"] = item.text.into();
        }
        if client.label_details {
            shown["labelDetails"] = json!({ "description": item.origin });
        } else {
            shown["detail"] = item.origin.into();
        }
        shown
    });
    let items: Vec<Value> = items.collect();
    json!({ "isIncomplete": found.is_incomplete, "items": items })
}
