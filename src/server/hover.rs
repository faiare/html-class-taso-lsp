//! ホバーへの答え。

use std::path::Path;
use std::sync::Arc;

use lsp_types::Position;
use serde_json::{Value, json};

use super::query::{Client, Snapshot};
use crate::hover::{Hover, Rule};
use crate::language::Syntax;
use crate::locale::localized;
use crate::page::Page;
use crate::tailwind::{Explained, Question};

/// Tailwind の答えを加える前の答え。
pub struct Draft {
    hover: Hover,
    page: Arc<Page>,
    client: Client,
}

pub fn draft(
    snapshot: &Snapshot,
    path: &Path,
    position: Position,
    client: Client,
) -> Option<Draft> {
    let page = snapshot.page(path)?;
    let offset = client.encoding.at(&page.source, position);
    let text = |path: &Path| snapshot.text(path);
    let hover = crate::hover::hover(&snapshot.index, path, &page, offset, text)?;
    Some(Draft {
        hover,
        page,
        client,
    })
}

impl Draft {
    /// Tailwind に尋ねること。尋ねたら、答えを [`Self::finish`] に渡す。
    pub fn question(&mut self) -> Option<Question> {
        self.hover.question.take()
    }

    pub fn finish(self, explained: Option<&Explained>) -> Value {
        let Self {
            hover,
            page,
            client,
        } = self;
        let shown = |rule: Rule| {
            if client.markdown {
                fenced(&rule)
            } else {
                rule.text
            }
        };
        let mut blocks: Vec<String> = hover.rules.into_iter().map(shown).collect();
        let omitted = hover.omitted;
        if omitted > 0 {
            blocks.push(localized!(
                client.locale,
                "{omitted} more not shown",
                "ほかに {omitted} か所"
            ));
        }
        blocks.extend(explained.map(Rule::generated).map(shown));
        if blocks.is_empty() {
            return Value::Null;
        }
        let kind = if client.markdown {
            "markdown"
        } else {
            "plaintext"
        };
        json!({
            "contents": { "kind": kind, "value": blocks.join("\n\n") },
            "range": client.encoding.range(page.source.as_bytes(), hover.range),
        })
    }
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
