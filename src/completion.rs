//! `class` の値の中の候補。

use std::collections::BTreeSet;
use std::path::Path;

use crate::index::Index;
use crate::page::Page;
use crate::text::TextRange;

/// 一度に返す候補の数の上限。Tailwind の一覧は、2 万を超える。
const MAX_ITEMS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemKind {
    /// スタイルシートのクラス。
    Class,
    /// Tailwind のクラス。
    Utility,
    /// Tailwind の、後ろに `:` を付けて重ねるもの。
    Variant,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Item {
    pub kind: ItemKind,
    /// 見せる名前。
    pub label: String,
    /// 書く文字列。
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// 書き換える範囲。
    pub range: TextRange,
    pub items: Vec<Item>,
    /// 続きを打つと、ほかの候補が出うるか。
    pub is_incomplete: bool,
}

/// カーソル `offset` での候補。クラス名を書く所でなければ `None`。
#[must_use]
pub fn complete(index: &Index, path: &Path, page: &Page, offset: u32) -> Option<Found> {
    let list = page.list_at(offset)?;
    let word = list.word_at(&page.source, offset)?;
    let written = TextRange::new(word.start, offset).of(&page.source);
    // `hover:p` なら、`hover:` は残して `p` から後ろを書き換える。`[&:hover]` の中の `:` では区切らない。
    let variants = variants_end(written);
    let range = TextRange::new(word.start + u32::try_from(variants).unwrap_or(0), word.end);
    let typed = list.escape.unescape(&written[variants..]);
    let mut names = BTreeSet::new();
    let matches = |name: &str| name.starts_with(&*typed);
    let mut add = |kind, name: &str| {
        if matches(name) {
            names.insert((kind, name.to_owned()));
        }
    };
    if variants == 0 {
        for class in page.own_classes() {
            add(ItemKind::Class, &class.name);
        }
        for declared in index.classes(path) {
            add(ItemKind::Class, &declared.class.name);
        }
    }
    for catalog in index.catalogs_for(path) {
        for name in &catalog.classes {
            add(ItemKind::Utility, name);
        }
        for variant in &catalog.variants {
            for name in variant.names() {
                add(ItemKind::Variant, &format!("{name}:"));
            }
        }
    }
    let is_incomplete = names.len() > MAX_ITEMS || index.is_extracting(path);
    let items = names.into_iter().take(MAX_ITEMS).map(|(kind, label)| Item {
        kind,
        text: list.escape.escape(&label).into_owned(),
        label,
    });
    Some(Found {
        range,
        items: items.collect(),
        is_incomplete,
    })
}

/// 重ねたバリアントの終わり。なければ 0。
fn variants_end(written: &str) -> usize {
    let mut depth = 0_usize;
    let mut end = 0;
    for (at, byte) in written.bytes().enumerate() {
        match byte {
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth = depth.saturating_sub(1),
            b':' if depth == 0 => end = at + 1,
            _ => {}
        }
    }
    end
}
