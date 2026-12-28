//! スタイルシートの宣言するクラスと、読み込むほかのファイル。
//!
//! 索引もサーバーも知らない、いちばん下の層。

mod blocks;
mod lexer;
mod reader;

use std::borrow::Cow;
use std::sync::Arc;

use crate::language::{Host, Syntax};
use crate::text::TextRange;

/// 1 つのスタイルシートの要約。索引には、これだけを残す。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sheet {
    /// 書かれた順。同じ名前が何度も現れることがある。
    pub classes: Vec<Class>,
    pub imports: Vec<Import>,
}

/// セレクターの中の、1 つのクラス。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Class {
    /// `.` を含まず、`\:` などの書き換えを戻した名前。
    pub name: Box<str>,
    /// セレクターの中の、名前の範囲。`.` は含まない。`&-name` なら、その `-name`。
    pub range: TextRange,
    /// セレクターの始まりから、閉じる `}` まで。`@at-root .a { … }` と `@scope (.a) { … }` は、`@` から。
    pub rule: TextRange,
}

/// `@import`・`@use`・`@forward`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    /// 引用符や `url()` を除いた、書かれたままのもの。
    pub target: Box<str>,
    /// `target` の範囲。
    pub range: TextRange,
}

/// Tailwind の `@apply` の、クラス名を書く範囲。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    /// `@apply` の次の空白の後ろから、`;` か `}` の前まで。
    pub range: TextRange,
    /// 中のコメントと式。位置の順。
    pub holes: Vec<TextRange>,
}

/// ほかの言語のファイルの中の、スタイルシート。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// `<style>` と `</style>` の間。
    pub range: TextRange,
    pub syntax: Syntax,
    /// Vue の `module` の付いたものか。CSS Modules と同じく、`class` に名前を直に書かない。
    pub is_module: bool,
}

/// 開いている文書の中の、1 つのスタイルシートを読んだもの。範囲は、文書の中のもの。
#[derive(Clone, Debug)]
pub struct Style {
    pub block: Block,
    /// 索引と共有する。
    pub sheet: Arc<Sheet>,
    /// 位置の順。
    pub applied: Vec<Applied>,
}

impl Style {
    /// 全体がスタイルシートの `source`。
    #[must_use]
    pub fn whole(source: &str, syntax: Syntax) -> Self {
        let block = Block {
            range: TextRange::at(0, source.len()),
            syntax,
            is_module: false,
        };
        Self::within(source, block)
    }

    fn within(source: &str, block: Block) -> Self {
        let (mut sheet, mut applied) = reader::read(block.range.of(source), block.syntax);
        let start = block.range.start;
        if start > 0 {
            let shift = |range: &mut TextRange| {
                *range = TextRange::new(start + range.start, start + range.end);
            };
            for class in &mut sheet.classes {
                shift(&mut class.range);
                shift(&mut class.rule);
            }
            for import in &mut sheet.imports {
                shift(&mut import.range);
            }
            for applied in &mut applied {
                shift(&mut applied.range);
                applied.holes.iter_mut().for_each(shift);
            }
        }
        Self {
            block,
            sheet: sheet.into(),
            applied,
        }
    }
}

/// `source` を読む。書きかけや壊れたものでも、分かるところまで読む。
#[must_use]
pub fn read(source: &str, syntax: Syntax) -> Sheet {
    reader::read(source, syntax).0
}

/// `offset` が `@apply` の中でありうるか。全体を読まずに、ほとんどの位置を断るためのもの。
#[must_use]
pub fn may_be_applied(source: &str, syntax: Syntax, offset: u32) -> bool {
    reader::may_be_applied(source, syntax, offset as usize)
}

/// `source` の中の `<style>`。書き方の分からない `lang` のものは含まない。
#[must_use]
pub fn blocks(source: &str, host: Host) -> Vec<Block> {
    match host {
        Host::Script | Host::ScriptWithJsx => Vec::new(),
        _ => blocks::blocks(&masked(source, host), host),
    }
}

/// `source` の中の `<style>` のそれぞれを読んだもの。
#[must_use]
pub fn embedded(source: &str, host: Host) -> Vec<Style> {
    if matches!(host, Host::Script | Host::ScriptWithJsx) {
        return Vec::new();
    }
    let source = masked(source, host);
    let blocks = blocks::blocks(&source, host).into_iter();
    blocks.map(|block| Style::within(&source, block)).collect()
}

fn masked(source: &str, host: Host) -> Cow<'_, str> {
    match host {
        Host::Php => blocks::mask(source),
        _ => source.into(),
    }
}
