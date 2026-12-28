//! ソースの中の、クラス名の書かれた範囲。
//!
//! 索引もサーバーも知らない、いちばん下の層。範囲の外の位置には、このサーバーは何も答えない。

mod markup;

use std::borrow::Cow;

use crate::language::Host;
use crate::text::TextRange;

/// 範囲の中の書き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// 空白で区切った、いくつもの名前。
    List,
    /// 1 つの名前だけ。Svelte の `class:name` や、Vue の `{ name: … }` の引用符のない名前。
    Name,
}

/// 範囲の中の、文字の書き換え方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Escape {
    /// 書かれたまま。
    None,
    /// `&amp;` など。
    Html,
    /// JavaScript の文字列の `\\` など。
    Script,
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

    /// カーソル `offset` が、式の外にあるか。端も含む。
    #[must_use]
    pub fn touches(&self, offset: u32) -> bool {
        let mut holes = self.holes.iter();
        self.range.touches(offset) && !holes.any(|hole| hole.start < offset && offset < hole.end)
    }
}

impl Escape {
    /// 書かれた `text` の表すもの。
    #[must_use]
    pub fn unescape(self, text: &str) -> Cow<'_, str> {
        match self {
            Self::None => Cow::Borrowed(text),
            Self::Html => markup::unescape(text),
            Self::Script => unescape_script(text),
        }
    }

    /// `name` を、範囲の中に書く形にしたもの。
    #[must_use]
    pub fn escape(self, name: &str) -> Cow<'_, str> {
        let escaped = |special: &[char], write: fn(char) -> String| {
            if !name.contains(special) {
                return Cow::Borrowed(name);
            }
            let written = name.chars().map(|character| {
                if special.contains(&character) {
                    write(character)
                } else {
                    character.into()
                }
            });
            Cow::Owned(written.collect())
        };
        match self {
            Self::None => Cow::Borrowed(name),
            Self::Html => escaped(&['&', '"', '\''], |character| {
                let code = u32::from(character);
                format!("&#{code};")
            }),
            Self::Script => escaped(&['\\', '"', '\'', '`'], |character| {
                format!("\\{character}")
            }),
        }
    }
}

/// `\` の次の文字を、そのまま読む。名前に現れない `\n` などは考えない。
fn unescape_script(text: &str) -> Cow<'_, str> {
    if !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let mut characters = text.chars();
    let mut written = String::with_capacity(text.len());
    while let Some(character) = characters.next() {
        match character {
            '\\' => written.extend(characters.next()),
            _ => written.push(character),
        }
    }
    Cow::Owned(written)
}

/// `source` の中の、クラス名の書かれた範囲。始まりの順。式の中のものは、外側のものに重なる。
#[must_use]
pub fn lists(source: &str, host: Host) -> Vec<ClassList> {
    match host {
        Host::Html | Host::Vue | Host::Svelte | Host::Astro | Host::Php => markup::lists(source),
        // JSX も、引用符で囲んだ属性の書き方は同じ。
        Host::ScriptWithJsx => markup::lists(source),
        Host::Script => Vec::new(),
    }
}

/// カーソル `offset` のある範囲。重なっていれば、いちばん内側のもの。
#[must_use]
pub fn at(lists: &[ClassList], offset: u32) -> Option<&ClassList> {
    let containing = lists.iter().filter(|list| list.touches(offset));
    containing.min_by_key(|list| list.range.end - list.range.start)
}
