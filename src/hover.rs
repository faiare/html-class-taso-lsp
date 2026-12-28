//! 指したクラスの規則を見せる文。

use std::path::Path;
use std::sync::Arc;

use crate::definition::declarations;
use crate::index::Index;
use crate::page::Page;
use crate::text::TextRange;

/// 見せる規則の数と、1 つの長さの上限。
const MAX_RULES: usize = 5;
const MAX_LENGTH: usize = 2000;

pub struct Hover {
    pub range: TextRange,
    /// 規則の書かれたままのもの。
    pub rules: Vec<String>,
}

/// カーソル `offset` のクラスの規則。`text` は、ファイルの中身を読む口。
pub fn hover(
    index: &Index,
    path: &Path,
    page: &Page,
    offset: u32,
    text: impl Fn(&Path) -> Option<Arc<str>>,
) -> Option<Hover> {
    let pointed = declarations(index, path, page, offset)?;
    let mut rules = Vec::new();
    for place in pointed.places {
        let Some(source) = text(&place.path) else {
            continue;
        };
        let rule = place.rule.of(&source);
        let mut end = rule.len().min(MAX_LENGTH);
        while !rule.is_char_boundary(end) {
            end -= 1;
        }
        let shown = if end < rule.len() {
            format!("{}…", &rule[..end])
        } else {
            rule.to_owned()
        };
        if !shown.is_empty() && !rules.contains(&shown) {
            rules.push(shown);
        }
        if rules.len() == MAX_RULES {
            break;
        }
    }
    (!rules.is_empty()).then_some(Hover {
        range: pointed.range,
        rules,
    })
}
