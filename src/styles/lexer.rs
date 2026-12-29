//! スタイルシートの字句。どの位置も、バイトで数える。
//!
//! 閉じていないものは、読んだ所までを 1 つの字句とする。同じ所を読み直さないので、長さの 2 乗の時間は
//! かからない。

use std::borrow::Cow;

use crate::language::Syntax;

/// `<style>` の中の、PHP などの埋め込まれた所を塗りつぶす文字。CSS には現れない。
pub const MASK: u8 = 0;

#[derive(Clone, Copy)]
pub struct Lexer<'a> {
    pub source: &'a str,
    pub syntax: Syntax,
}

/// 名前か、名前と式の続いたもの。
pub struct Name<'a> {
    /// 書き換えを戻したもの。式を含んでいて決まらなければ `None`。
    pub text: Option<Cow<'a, str>>,
    pub end: usize,
}

impl<'a> Lexer<'a> {
    pub fn byte(self, at: usize) -> Option<u8> {
        self.source.as_bytes().get(at).copied()
    }

    fn starts_with(self, at: usize, text: &str) -> bool {
        self.source.as_bytes()[at..].starts_with(text.as_bytes())
    }

    /// `at` から始まるコメントの終わり。
    pub fn comment(self, at: usize) -> Option<usize> {
        if self.byte(at) != Some(b'/') {
            return None;
        }
        let rest = &self.source[at..];
        if let Some(inner) = rest.strip_prefix("/*") {
            Some(
                inner
                    .find("*/")
                    .map_or(self.source.len(), |end| at + end + 4),
            )
        } else if rest.starts_with("//") && self.syntax != Syntax::Css {
            Some(rest.find('\n').map_or(self.source.len(), |end| at + end))
        } else {
            None
        }
    }

    /// `at..end` の初めの、空白とコメントの終わり。埋め込まれた所も飛ばす。
    pub fn trivia(self, mut at: usize, end: usize) -> usize {
        while at < end {
            match self.byte(at) {
                Some(MASK) => at += 1,
                Some(byte) if byte.is_ascii_whitespace() => at += 1,
                _ => match self.comment(at) {
                    Some(comment_end) => at = comment_end,
                    None => break,
                },
            }
        }
        at.min(end)
    }

    /// `at` の `` ` `` から始まる、Less の JavaScript の終わり。閉じていなければ `None`。
    pub fn script(self, at: usize) -> Option<usize> {
        if self.syntax != Syntax::Less || self.byte(at) != Some(b'`') {
            return None;
        }
        let length = self.source[at + 1..].find('`')?;
        Some(at + 1 + length + 1)
    }

    /// `at` の引用符から始まる文字列の終わり。閉じていなければ、行の終わり。
    pub fn string(self, at: usize) -> usize {
        let quote = self.byte(at);
        let mut end = at + 1;
        while let Some(byte) = self.byte(end) {
            match byte {
                b'\\' => end += 2,
                b'\n' => return end,
                b'#' if self.syntax == Syntax::Scss && self.byte(end + 1) == Some(b'{') => {
                    return self.nested(end + 2, vec![quote.unwrap_or_default(), b'}']);
                }
                _ if Some(byte) == quote => return end + 1,
                _ => end += 1,
            }
        }
        self.source.len()
    }

    /// SCSS の、式と文字列の入れ子の終わり。`open` は、開いているものの閉じる文字。
    fn nested(self, mut at: usize, mut open: Vec<u8>) -> usize {
        while let Some(&close) = open.last() {
            let Some(byte) = self.byte(at) else {
                return self.source.len();
            };
            let is_expression = close == b'}';
            if byte == close || byte == b'\n' && !is_expression {
                open.pop();
                // 閉じていない文字列の後ろの改行は、文字列に含まない。
                at += usize::from(byte == close);
            } else if byte == b'\\' {
                at += 2;
            } else if byte == b'#' && self.byte(at + 1) == Some(b'{') {
                open.push(b'}');
                at += 2;
            } else if is_expression && matches!(byte, b'"' | b'\'') {
                open.push(byte);
                at += 1;
            } else if is_expression && byte == b'{' {
                // 式に `{` は現れない。閉じ忘れとみなして、規則の始まりとして読む。
                return at;
            } else if is_expression && self.starts_with(at, "/*") {
                at = self.comment(at).unwrap_or(at + 1);
            } else {
                at += 1;
            }
        }
        at
    }

    /// `at` から始まる、式の埋め込みの終わり。`#{…}`（SCSS）・`@{…}`（Less）・[`MASK`] の続き。
    pub fn hole(self, at: usize) -> Option<usize> {
        let opens = |mark| self.byte(at) == Some(mark) && self.byte(at + 1) == Some(b'{');
        match self.syntax {
            _ if self.byte(at) == Some(MASK) => {
                let masked = self.source.as_bytes()[at..].iter();
                Some(at + masked.take_while(|byte| **byte == MASK).count())
            }
            Syntax::Scss if opens(b'#') => Some(self.nested(at + 2, vec![b'}'])),
            Syntax::Less if opens(b'@') => {
                let end = self.name_bytes(at + 2);
                (self.byte(end) == Some(b'}')).then_some(end + 1)
            }
            _ => None,
        }
    }

    /// `at` から始まる `url(…)` の、引用符のない中身の範囲と、`)` を含む終わり。引用符があるか、1 行の
    /// 中で閉じていなければ `None`。
    pub fn bare_url(self, at: usize) -> Option<(usize, usize, usize)> {
        let word = self.source.as_bytes().get(at..at + 4)?;
        if !word.eq_ignore_ascii_case(b"url(") {
            return None;
        }
        let mut start = at + 4;
        while self.byte(start).is_some_and(|b| b.is_ascii_whitespace()) {
            start += 1;
        }
        let mut end = start;
        loop {
            match self.byte(end)? {
                b')' => break,
                b'\\' => end += 2,
                // どれも、引用符のない `url(…)` には書けない。
                b'"' | b'\'' | b'(' | b'\n' => return None,
                _ => end = self.hole(end).unwrap_or(end + 1),
            }
        }
        let inner = self.source[start..end].trim_ascii_end();
        Some((start, start + inner.len(), end + 1))
    }

    /// `at` の `(` の前が `url` で、引用符がなければ、その終わり。
    pub fn url_end(self, at: usize) -> Option<usize> {
        let start = at.checked_sub(3)?;
        let is_longer = start > 0 && self.byte(start - 1).is_some_and(is_name);
        if is_longer {
            return None;
        }
        self.bare_url(start).map(|(_, _, end)| end)
    }

    /// `at` の `(` に対応する `)` の後ろ。`end` までになければ `end`。
    pub fn parentheses(self, mut at: usize, end: usize) -> usize {
        let mut depth = 0_usize;
        while at < end {
            match self.byte(at) {
                Some(b'(') => depth += 1,
                Some(b')') if depth <= 1 => return at + 1,
                Some(b')') => depth -= 1,
                _ => {}
            }
            at = self.step(at);
        }
        end
    }

    /// `at` のコメント・文字列・`url(…)`・式・Less の JavaScript か、1 文字の終わり。
    pub fn step(self, at: usize) -> usize {
        let whole = match self.byte(at) {
            Some(b'/') => self.comment(at),
            Some(b'"' | b'\'') => Some(self.string(at)),
            Some(b'`') => self.script(at),
            Some(b'u' | b'U') => self.bare_url(at).map(|(_, _, end)| end),
            Some(b'\\') => Some(at + 2),
            _ => self.hole(at),
        };
        let mut end = whole.unwrap_or(at + 1).min(self.source.len());
        while !self.source.is_char_boundary(end) {
            end += 1;
        }
        end
    }

    fn name_bytes(self, at: usize) -> usize {
        let bytes = self.source.as_bytes()[at.min(self.source.len())..].iter();
        at + bytes.take_while(|byte| is_name(**byte)).count()
    }

    /// `at` から、名前が始まるか。数や、`-` だけのものは名前でない。
    pub fn starts_name(self, at: usize) -> bool {
        let is_start = |at: usize| match self.byte(at) {
            Some(b'\\') => self.is_escape(at),
            Some(byte) => is_name(byte) && byte != b'-' && !byte.is_ascii_digit(),
            None => false,
        };
        if self.byte(at) == Some(b'-') {
            self.byte(at + 1) == Some(b'-') || is_start(at + 1)
        } else {
            is_start(at)
        }
    }

    /// `at` の `\` が、後ろの文字と組になるか。
    fn is_escape(self, at: usize) -> bool {
        self.byte(at + 1)
            .is_some_and(|next| !matches!(next, b'\n' | b'\r' | b'\x0c'))
    }

    /// `at` からの、名前に使える文字と式の続き。初めの文字は確かめない。
    pub fn name(self, at: usize) -> Name<'a> {
        let mut end = self.name_bytes(at);
        let mut text = Some(Cow::Borrowed(&self.source[at..end]));
        loop {
            if self.byte(end) == Some(b'\\') && self.is_escape(end) {
                let (character, after) = self.escape(end);
                if let Some(text) = &mut text {
                    text.to_mut().push(character);
                }
                end = after;
            } else if let Some(after) = self.hole(end) {
                text = None;
                end = after;
            } else {
                let after = self.name_bytes(end);
                if after == end {
                    return Name { text, end };
                }
                if let Some(text) = &mut text {
                    text.to_mut().push_str(&self.source[end..after]);
                }
                end = after;
            }
        }
    }

    /// `at` の `\` の表す文字と、その終わり。
    fn escape(self, at: usize) -> (char, usize) {
        let rest = &self.source[at + 1..];
        let digits = rest.bytes().take(6).take_while(u8::is_ascii_hexdigit);
        let length = digits.count();
        if length == 0 {
            let character = rest.chars().next().unwrap_or(char::REPLACEMENT_CHARACTER);
            return (character, at + 1 + character.len_utf8());
        }
        let code = u32::from_str_radix(&rest[..length], 16).unwrap_or(0);
        let character = char::from_u32(code).filter(|character| *character != '\0');
        // 後ろの空白 1 つは、数の終わりの印。
        let space = match rest.as_bytes().get(length..) {
            Some([b'\r', b'\n', ..]) => 2,
            Some([space, ..]) if space.is_ascii_whitespace() => 1,
            _ => 0,
        };
        let character = character.unwrap_or(char::REPLACEMENT_CHARACTER);
        (character, at + 1 + length + space)
    }
}

pub fn is_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_') || byte >= 0x80
}
