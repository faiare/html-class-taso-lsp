//! 指したクラスの規則を見せる文。
//!
//! スタイルシートのものは、ここで作る。Tailwind のものは、ほかのプロセスに尋ねる（[`Question`]）ので、答えが
//! 届いてから加える。

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use crate::completion::is_listed;
use crate::definition::{declarations, word_at};
use crate::index::Index;
use crate::language::{Language, Syntax};
use crate::page::Page;
use crate::styles;
use crate::tailwind::{Explained, Question, Source};
use crate::text::TextRange;

/// 見せる規則の数と、1 つの長さと行数の上限。
const MAX_RULES: usize = 5;
const MAX_LENGTH: usize = 2000;
const MAX_LINES: usize = 40;
/// 外側の `@media` などの、見せる数と、1 つの長さの上限。
const MAX_OUTER: usize = 8;
const MAX_PRELUDE: usize = 200;
/// 見せる Tailwind の版の長さの上限。
const MAX_VERSION: usize = 40;

pub struct Hover {
    pub range: TextRange,
    pub rules: Vec<Rule>,
    /// 見せなかった規則の数。
    pub omitted: usize,
    /// Tailwind のクラスかもしれなければ、尋ねること。
    pub question: Option<Question>,
}

pub struct Rule {
    pub syntax: Syntax,
    /// 初めの行に、ファイルの名前と行を、コメントとして書いたもの。
    pub text: String,
}

impl Rule {
    /// Tailwind の答えた規則。
    #[must_use]
    pub fn generated(Explained { title, css }: &Explained) -> Self {
        Self {
            syntax: Syntax::Css,
            text: format!("/* {title} */\n{}", nested(&[], css.trim_end())),
        }
    }
}

/// `name` を尋ねる、`path` に当てる Tailwind の入口。一覧に名前のあるものを先にする。
///
/// 答えを待つと、子の用意の分だけ遅れる。スタイルシートのクラスで（`is_declared`）、どの一覧にもなければ、
/// 尋ねない。
fn question(index: &Index, path: &Path, name: &str, is_declared: bool) -> Option<Question> {
    let mut entries = index.nearest_entries(path);
    if is_declared || entries.len() > 1 {
        let (listed, others): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|(_, _, catalog)| is_listed(catalog, name));
        if is_declared && listed.is_empty() {
            return None;
        }
        entries = listed;
        entries.extend(others);
    }
    let sources = entries.into_iter().map(|(entry, state, catalog)| {
        let version = catalog.version.chars().filter(|part| !part.is_control());
        let version: String = version.take(MAX_VERSION).collect();
        let title = format!("Tailwind CSS {version} ({})", index.shown_name(entry));
        Source {
            entry: entry.to_owned(),
            version: state.version,
            title: title.replace("*/", "* /"),
        }
    });
    let sources: Vec<_> = sources.collect();
    let name = name.to_owned();
    (!sources.is_empty()).then_some(Question { name, sources })
}

/// カーソル `offset` のクラスの規則。`text` は、ファイルの中身を読む口。
///
/// 見せる規則も、尋ねることもなければ `None`。
pub fn hover(
    index: &Index,
    path: &Path,
    page: &Page,
    offset: u32,
    text: impl Fn(&Path) -> Option<Arc<str>>,
) -> Option<Hover> {
    let (word, _) = word_at(page, offset)?;
    let pointed = declarations(index, path, page, offset);
    let (places, omitted) = pointed.map_or_else(Default::default, |pointed| {
        (pointed.places, pointed.omitted)
    });
    let count = places.len() + omitted;
    let mut sources = HashMap::new();
    let mut rules = Vec::new();
    for place in places.iter().take(MAX_RULES) {
        let source = sources.entry(&place.path);
        let Some(source) = source.or_insert_with(|| text(&place.path)) else {
            continue;
        };
        // `<style>` の中なら、その中だけを見る。
        let (syntax, start) = match Language::of(&place.path) {
            Some(Language::Style(syntax)) => (syntax, 0),
            Some(Language::Host(host)) => {
                let mut blocks = styles::blocks(source, host).into_iter();
                let block = blocks.find(|block| block.range.contains_range(place.rule));
                let Some(block) = block else {
                    continue;
                };
                (block.syntax, block.range.start as usize)
            }
            None => continue,
        };
        let (rule, name) = (place.rule.of(source), place.range.of(source));
        // 索引に入れた後に、ディスクの内容が変わっている。
        if rule.is_empty() || name.is_empty() || !place.rule.contains_range(place.range) {
            continue;
        }
        let end = place.rule.start as usize;
        let outer = enclosing(&source[start..end], syntax);
        let line = source[..end].matches('\n').count() + 1;
        let name = index.shown_name(&place.path).replace("*/", "* /");
        rules.push(Rule {
            syntax,
            text: format!("/* {name}:{line} */\n{}", nested(&outer, rule)),
        });
    }
    let question = question(index, path, &word.name, !rules.is_empty());
    let omitted = if rules.is_empty() {
        0
    } else {
        count - rules.len()
    };
    (!rules.is_empty() || question.is_some()).then_some(Hover {
        range: word.range,
        rules,
        omitted,
        question,
    })
}

/// `rule` を、外側の `outer` の中に、字下げして書いたもの。
fn nested(outer: &[String], rule: &str) -> String {
    let mut text = String::new();
    let mut indent = String::new();
    for prelude in outer {
        text.push_str(&format!("{indent}{prelude} {{\n"));
        indent.push_str("  ");
    }
    for line in shortened(rule).lines() {
        if !line.is_empty() {
            text.push_str(&indent);
            text.push_str(line);
        }
        text.push('\n');
    }
    for depth in (0..outer.len()).rev() {
        text.push_str(&"  ".repeat(depth));
        text.push_str("}\n");
    }
    text.truncate(text.trim_end().len());
    text
}

/// 2 行目から後の余分な字下げを除いて、長いものを行の終わりで切る。
fn shortened(rule: &str) -> String {
    // 切るのは初めの方だけなので、長い規則の全体は見ない。
    let mut end = rule.len().min(MAX_LENGTH);
    while !rule.is_char_boundary(end) {
        end -= 1;
    }
    let mut shown = &rule[..end];
    let mut lines = shown.match_indices('\n').map(|(at, _)| at);
    let last = if end < rule.len() {
        lines.take(MAX_LINES).last()
    } else {
        lines.nth(MAX_LINES - 1)
    };
    shown = &shown[..last.unwrap_or(shown.len())];
    let is_cut = shown.len() < rule.len();

    let space = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();
    let lines = shown.lines().skip(1).filter(|line| !line.trim().is_empty());
    let indent = lines.map(space).min().unwrap_or(0);
    let mut lines = shown.lines();
    let mut text = lines.next().unwrap_or_default().to_owned();
    for line in lines {
        text.push('\n');
        text.push_str(line.get(indent..).unwrap_or_default().trim_end());
    }
    if is_cut {
        text.push_str("\n…");
    }
    text
}

/// `before` の終わりで開いている `{` の前に書かれたもの。外側のものが先。
fn enclosing(before: &str, syntax: Syntax) -> Vec<String> {
    let bytes = before.as_bytes();
    // `#{$a}` と `@{a}` の `{` は、`None`。
    let mut open: Vec<Option<Range<usize>>> = Vec::new();
    // 今の文の始まり。空白とコメントを含まない。
    let mut start: Option<usize> = None;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let rest = &before[at..];
        if let Some(comment) = rest.strip_prefix("/*") {
            at += comment.find("*/").map_or(rest.len(), |end| end + 4);
            continue;
        }
        // `url(http://…)` の `//` は、コメントではない。
        let follows_colon = at > 0 && bytes[at - 1] == b':';
        if syntax != Syntax::Css && rest.starts_with("//") && !follows_colon {
            at += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if !byte.is_ascii_whitespace() && !matches!(byte, b'{' | b'}' | b';') {
            start.get_or_insert(at);
        }
        match byte {
            b'"' | b'\'' => {
                at += string_length(&bytes[at..]);
                continue;
            }
            b'\\' => at += 1,
            b'{' if at > 0 && matches!(bytes[at - 1], b'#' | b'@') => open.push(None),
            b'{' => open.push(Some(start.take().unwrap_or(at)..at)),
            b'}' => {
                if open.pop().is_none_or(|closed| closed.is_some()) {
                    start = None;
                }
            }
            b';' => start = None,
            _ => {}
        }
        at += before[at..].chars().next().map_or(1, char::len_utf8);
    }
    let outer = open.into_iter().flatten().take(MAX_OUTER);
    let shown = outer.map(|range| {
        let written = before[range].chars().take(MAX_PRELUDE + 1);
        let written: String = written.collect();
        let mut words: Vec<&str> = written.split_whitespace().collect();
        if written.chars().count() > MAX_PRELUDE {
            words.push("…");
        }
        words.join(" ")
    });
    shown.collect()
}

/// 引用符で始まる文字列の長さ。閉じていなければ、行の終わりまで。
fn string_length(text: &[u8]) -> usize {
    let mut at = 1;
    while let Some(&byte) = text.get(at) {
        match byte {
            b'\\' => at += 1,
            b'\n' => return at,
            _ if byte == text[0] => return at + 1,
            _ => {}
        }
        at += 1;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_blocks_are_found() {
        for (before, syntax, expected) in [
            (
                ".a { } @media (min-width: 1px) {\n  ",
                Syntax::Css,
                vec!["@media (min-width: 1px)"],
            ),
            (
                "@layer x; /* { */ @layer\n  y {",
                Syntax::Css,
                vec!["@layer y"],
            ),
            (
                ".a { b: \"{\"; &:hover { c: url(a.b); ",
                Syntax::Scss,
                vec![".a", "&:hover"],
            ),
            (".a-#{$b} { // {\n .c { } ", Syntax::Scss, vec![".a-#{$b}"]),
            (
                ".@{x} { b: url(http://a); .c {",
                Syntax::Less,
                vec![".@{x}", ".c"],
            ),
            ("} } \\", Syntax::Css, vec![]),
            ("\"あ\\", Syntax::Css, vec![]),
            ("\\あ {", Syntax::Css, vec!["\\あ"]),
        ] {
            assert_eq!(enclosing(before, syntax), expected, "{before}");
        }
    }

    #[test]
    fn long_rules_are_cut_at_a_line() {
        let rule = format!(".a {{\n{}  }}", "    b: c;\n".repeat(100));
        let shown = shortened(&rule);
        assert_eq!(shown.lines().count(), MAX_LINES + 1);
        assert!(
            shown.starts_with(".a {\nb: c;\n") && shown.ends_with("b: c;\n…"),
            "{shown}"
        );
        let rule = format!(".a {{{}}}", "あ".repeat(1000));
        assert!(shortened(&rule).ends_with("あ\n…"));
        assert_eq!(shortened(".a {\n    b: c;\n  }"), ".a {\n  b: c;\n}");
    }
}
