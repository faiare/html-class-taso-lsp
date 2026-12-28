//! ソースの中の、クラス名の書かれた範囲。
//!
//! 索引もサーバーも知らない、いちばん下の層。範囲の外の位置には、このサーバーは何も答えない。
//!
//! タグは `markup`、JavaScript と JSX と Astro の本文は `script`、PHP と Blade の式は `php` が読む。式の
//! どの文字列がクラス名かは、`values` が決める。
//!
//! 次のものは、わざと見つけない。
//!
//! - 変数に入れた文字列、知らない関数の引数、`{ className: "…" }` のような、ただのオブジェクト
//! - `import { cn as x }` のように、名前を変えた関数と、`utils.cn(…)` のような、ほかのものの関数
//! - ブロックを持つ関数の `return`（`className={() => { return "…" }}`）
//! - `"btn-" + size` の `btn-` のような、一部しか分からない名前
//! - Pug のテンプレート、Alpine.js の `:class`、`$attributes->merge([…])`、PHP の文字列の中の HTML

mod escape;
mod markup;
mod php;
mod script;
mod values;

use std::borrow::Cow;
use std::cmp::Reverse;

use crate::language::Host;
use crate::text::TextRange;
pub use escape::Escape;
use script::{Dialect, Part};

/// 範囲の中の書き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// 空白で区切った、いくつもの名前。
    List,
    /// 1 つの名前だけ。Svelte の `class:name` や、Vue の `{ name: … }` の引用符のない名前。
    Name,
}

/// クラス名の書かれた、1 つの範囲。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassList {
    /// 囲みの引用符を含まない。
    pub range: TextRange,
    /// 式の埋め込まれた範囲（`${…}`・`{{ … }}` など）。記号を含み、位置の順。中に別の [`ClassList`] があることもある。
    pub holes: Vec<TextRange>,
    pub shape: Shape,
    pub escape: Escape,
}

/// 書かれた 1 つの名前。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word<'a> {
    pub range: TextRange,
    /// 書き換えを戻したもの。
    pub name: Cow<'a, str>,
}

impl ClassList {
    /// 書かれた名前。位置の順。埋め込んだ式に接するものは、一部しか分からないので含まない。
    pub fn words<'a>(&self, source: &'a str) -> Vec<Word<'a>> {
        let mut words = Vec::new();
        let mut start = self.range.start;
        let ends = self.holes.iter().map(|hole| (hole.start, hole.end));
        for (end, next) in ends.chain([(self.range.end, self.range.end)]) {
            let part = TextRange::new(start, end);
            let text = part.of(source);
            for word in text.split_ascii_whitespace() {
                // `split_ascii_whitespace` は、`text` の一部をそのまま返す。
                let at = word.as_ptr() as usize - text.as_ptr() as usize;
                let range = TextRange::at(part.start as usize + at, word.len());
                let touches_hole = range.start == part.start && part.start != self.range.start
                    || range.end == part.end && part.end != self.range.end;
                if !touches_hole {
                    let name = self.escape.unescape(word);
                    words.push(Word { range, name });
                }
            }
            start = next;
        }
        words
    }

    /// カーソル `offset` のある名前の範囲。名前の外なら、`offset` の位置の空の範囲。式の中なら `None`。
    #[must_use]
    pub fn word_at(&self, source: &str, offset: u32) -> Option<TextRange> {
        if !self.touches(offset) {
            return None;
        }
        let mut part = self.range;
        for hole in &self.holes {
            if hole.end <= offset {
                part.start = hole.end;
            } else {
                part.end = hole.start;
                break;
            }
        }
        let before = TextRange::new(part.start, offset).of(source);
        let after = TextRange::new(offset, part.end).of(source);
        let is_space = |character: char| character.is_ascii_whitespace();
        let left = before.len() - before.rfind(is_space).map_or(0, |at| at + 1);
        let right = after.find(is_space).unwrap_or(after.len());
        Some(TextRange::at(offset as usize - left, left + right))
    }

    /// `name` を、`source` の中のこの範囲に書く形にしたもの。
    #[must_use]
    pub fn write<'a>(&self, source: &str, name: &'a str) -> Cow<'a, str> {
        let written = self.escape.escape(name);
        if !written.contains('$') || self.shape == Shape::Name {
            return written;
        }
        let before = source[..self.range.start as usize].bytes().next_back();
        // `…` の中の `${` は、式の始まりになる。属性の値では、引用符が文字参照（`&#96;`）のこともある。
        let is_template = match self.escape {
            Escape::Script => before == Some(b'`'),
            Escape::ScriptInHtml => matches!(before, Some(b'`' | b';')),
            _ => false,
        };
        if is_template {
            written.replace('$', "\\$").into()
        } else {
            written
        }
    }

    /// カーソル `offset` が、式の外にあるか。端も含む。
    #[must_use]
    pub fn touches(&self, offset: u32) -> bool {
        let mut holes = self.holes.iter();
        self.range.touches(offset) && !holes.any(|hole| hole.start < offset && offset < hole.end)
    }
}

/// `source` の中の、クラス名の書かれた範囲。始まりの順。式の中のものは、外側のものに重なる。
#[must_use]
pub fn lists(source: &str, host: Host) -> Vec<ClassList> {
    let mut found = Vec::new();
    let mut code = |dialect| {
        script::scan(source, 0, Part::Code, dialect, &mut found);
    };
    match host {
        Host::Script => code(Dialect::SCRIPT),
        Host::ScriptWithJsx => code(Dialect::JSX),
        Host::Astro => markup::astro(source, &mut found),
        Host::Html | Host::Vue | Host::Svelte | Host::Php => {
            markup::lists(source, host, &mut found);
        }
    }
    found.sort_by_key(|list| (list.range.start, Reverse(list.range.end)));
    found
}

/// カーソル `offset` のある範囲。重なっていれば、いちばん内側のもの。
#[must_use]
pub fn at(lists: &[ClassList], offset: u32) -> Option<&ClassList> {
    let containing = lists.iter().filter(|list| list.touches(offset));
    containing.min_by_key(|list| list.range.end - list.range.start)
}
