//! スタイルシートの宣言するクラスと、読み込むほかのファイル。
//!
//! 索引もサーバーも知らない、いちばん下の層。

mod blocks;
mod lexer;
mod reader;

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

/// ほかの言語のファイルの中の、スタイルシート。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// `<style>` と `</style>` の間。
    pub range: TextRange,
    pub syntax: Syntax,
}

/// `source` を読む。書きかけや壊れたものでも、分かるところまで読む。
#[must_use]
pub fn read(source: &str, syntax: Syntax) -> Sheet {
    reader::read(source, syntax)
}

/// `source` の中の `<style>`。書き方の分からない `lang` のものと、Vue の `module` のものは含まない。
#[must_use]
pub fn blocks(source: &str, host: Host) -> Vec<Block> {
    match host {
        Host::Html | Host::Vue | Host::Svelte | Host::Astro => blocks::blocks(source, host),
        Host::Php => blocks::blocks(&blocks::mask(source), host),
        Host::Script | Host::ScriptWithJsx => Vec::new(),
    }
}

/// `source` の中の `<style>` が宣言するクラス。範囲は、`source` の中のもの。
#[must_use]
pub fn embedded(source: &str, host: Host) -> Vec<Class> {
    let source = match host {
        Host::Php => blocks::mask(source),
        _ => source.into(),
    };
    let blocks = blocks(&source, host).into_iter();
    let classes = blocks.flat_map(|block| {
        let start = block.range.start;
        let shift = move |range: TextRange| TextRange::new(start + range.start, start + range.end);
        let sheet = read(block.range.of(&source), block.syntax);
        sheet.classes.into_iter().map(move |class| Class {
            name: class.name,
            range: shift(class.range),
            rule: shift(class.rule),
        })
    });
    classes.collect()
}
