//! PHP のタグと、Blade の式と指示。
//!
//! PHP は、終わりを決めるために字句だけを読む。クラス名を探すのは、表示する式と `@class(…)` の中だけ。

use super::values::{Container, Role, Values};
use super::{ClassList, Escape, Shape};
use crate::text::TextRange;

/// HTML の中の、PHP の式か文の並び。
pub struct Island {
    /// 閉じる記号の後ろ。
    pub end: usize,
    /// 値がそのまま書き出される式。
    pub shown: Option<TextRange>,
}

/// Blade の指示。
pub struct Directive<'a> {
    pub name: &'a str,
    /// `(` と `)` の間。
    pub arguments: Option<TextRange>,
    pub end: usize,
}

/// 閉じていない `@if(` を、終わりまで探す回数の上限。
const MAX_FAILURES: usize = 32;

/// `"{$…}"` の長さの上限。
const MAX_INTERPOLATION: usize = 1024;

/// PHP の式の始まりを見分ける。閉じる記号がないと分かったものは、探し直さない。
#[derive(Default)]
pub struct Islands {
    /// 閉じる記号ごとの、もう後ろにないか。
    missing: [bool; 4],
    failures: usize,
}

const BLADE: [(&str, &str); 3] = [("{{--", "--}}"), ("{{", "}}"), ("{!!", "!!}")];

impl Islands {
    /// `at` から始まるもの。
    pub fn at(&mut self, source: &str, at: usize) -> Option<Island> {
        let rest = source.get(at..)?;
        if let Some(code) = rest.strip_prefix("<?") {
            // XML 宣言は、ただの文字。
            if code.starts_with("xml") {
                return None;
            }
            let word = if code.starts_with('=') {
                1
            } else {
                let is_named = code.get(..3).is_some_and(|c| c.eq_ignore_ascii_case("php"));
                if is_named { 3 } else { 0 }
            };
            let start = at + 2 + word;
            let end = skip_code(source, start, Stop::Tag).unwrap_or(source.len());
            let inner = source[start..end].strip_suffix("?>");
            let inner = inner.unwrap_or(&source[start..end]);
            let shown = if word == 1 {
                Some(0)
            } else {
                let trimmed = inner.trim_start();
                let is_echo = trimmed.strip_prefix("echo").is_some_and(|after| {
                    !after.starts_with(|next: char| next.is_alphanumeric() || next == '_')
                });
                is_echo.then_some(inner.len() - trimmed.len() + "echo".len())
            };
            let shown = shown.map(|skip| TextRange::at(start + skip, inner.len() - skip));
            return Some(Island { end, shown });
        }
        let kind = BLADE.iter().position(|(open, _)| rest.starts_with(open))?;
        let (open, close) = BLADE[kind];
        let length = self.find(kind, &rest[open.len()..], close)?;
        let start = at + open.len();
        Some(Island {
            end: start + length + close.len(),
            shown: (kind > 0).then(|| TextRange::at(start, length)),
        })
    }

    fn find(&mut self, kind: usize, text: &str, close: &str) -> Option<usize> {
        if self.missing[kind] {
            return None;
        }
        let found = text.find(close);
        self.missing[kind] = found.is_none();
        found
    }

    /// `at` の `@` から始まる指示。Tailwind の `@container` や、Alpine.js の `@click` は指示でない。
    pub fn directive<'a>(&mut self, source: &'a str, at: usize) -> Option<Directive<'a>> {
        let bytes = source.as_bytes();
        let before = at.checked_sub(1).map(|before| bytes[before]);
        if before.is_some_and(|byte| is_word(byte) || byte == b'@') {
            return None;
        }
        let start = at + 1;
        let rest = bytes.get(start..)?;
        let is_name = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
        let length = rest.iter().position(|byte| !is_name(byte));
        let name_end = start + length.unwrap_or(rest.len());
        let name = &source[start..name_end];
        if name.is_empty() {
            return None;
        }
        let after = &bytes[name_end..];
        let spaces = after.iter().take_while(|b| matches!(b, b' ' | b'\t'));
        let open = name_end + spaces.count();
        if bytes.get(open) == Some(&b'(') {
            if self.failures >= MAX_FAILURES {
                return None;
            }
            let Some(end) = skip_code(source, open, Stop::Pair) else {
                self.failures += 1;
                return None;
            };
            return Some(Directive {
                name,
                arguments: Some(TextRange::at(open + 1, end - open - 2)),
                end,
            });
        }
        let end = if name == "php" {
            let close = "@endphp";
            name_end + self.find(3, &source[name_end..], close)? + close.len()
        } else if name.starts_with("end")
            || matches!(
                name,
                "else"
                    | "default"
                    | "break"
                    | "continue"
                    | "auth"
                    | "guest"
                    | "production"
                    | "empty"
                    | "once"
            )
        {
            name_end
        } else {
            return None;
        };
        Some(Directive {
            name,
            arguments: None,
            end,
        })
    }
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// `?>`。
    Tag,
    /// 初めの括弧と対になるもの。
    Pair,
}

/// `at` からの PHP の、終わりの後ろ。なければ `None`。
fn skip_code(source: &str, mut at: usize, stop: Stop) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0_usize;
    while let Some(&byte) = bytes.get(at) {
        if stop == Stop::Tag && bytes[at..].starts_with(b"?>") {
            return Some(at + 2);
        }
        if let Some(end) = skip_quiet(source, at, stop == Stop::Tag) {
            at = end;
            continue;
        }
        match byte {
            b'\'' | b'"' | b'`' => {
                at = string(source, at, None).1;
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if stop == Stop::Pair => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return (byte == b')').then_some(at + 1);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// `at` のコメントかヒアドキュメントの終わり。
fn skip_quiet(source: &str, at: usize, ends_at_tag: bool) -> Option<usize> {
    let rest = &source.as_bytes()[at..];
    match rest {
        [b'/', b'*', inner @ ..] => {
            let end = inner.windows(2).position(|pair| pair == b"*/");
            Some(end.map_or(source.len(), |end| at + end + 4))
        }
        // `#[` は属性。
        [b'/', b'/', ..] | [b'#', ..] if !rest.starts_with(b"#[") => {
            let mut bytes = rest.iter().enumerate();
            let end = bytes.find(|(end, byte)| {
                **byte == b'\n' || ends_at_tag && rest[*end..].starts_with(b"?>")
            });
            Some(at + end.map_or(rest.len(), |(end, _)| end))
        }
        [b'<', b'<', b'<', ..] => heredoc(source, at),
        _ => None,
    }
}

/// `at` の `<<<` から、閉じる名前の後ろまで。閉じていなければ、終わりまで。
fn heredoc(source: &str, at: usize) -> Option<usize> {
    let opening = source[at + 3..].trim_start_matches([' ', '\t']);
    let label = opening.trim_start_matches(['"', '\'']);
    let length = label.bytes().position(|byte| !is_word(byte))?;
    let (label, after) = label.split_at(length);
    let body = after.trim_start_matches(['"', '\'']);
    if label.is_empty() || !body.starts_with(['\n', '\r']) {
        return None;
    }
    let mut start = source.len() - body.len();
    while let Some(line) = source[start..].find('\n') {
        start += line + 1;
        let rest = source[start..].trim_start_matches([' ', '\t']);
        let closes = rest.strip_prefix(label);
        if let Some(after) = closes.filter(|after| !after.bytes().next().is_some_and(is_word)) {
            return Some(source.len() - after.len());
        }
        start = source.len() - rest.len();
    }
    Some(source.len())
}

/// `at` の引用符から始まる文字列の、中身の範囲と、終わりの後ろ。`holes` に、`"…"` の中の変数を加える。
fn string(source: &str, at: usize, mut holes: Option<&mut Vec<TextRange>>) -> (TextRange, usize) {
    let bytes = source.as_bytes();
    let quote = bytes[at];
    let start = at + 1;
    let mut at = start;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'\\' => at += 2,
            _ if byte == quote => return (TextRange::at(start, at - start), at + 1),
            b'$' | b'{' if quote != b'\'' => match interpolation(&bytes[at..]) {
                Some(length) => {
                    if let Some(holes) = &mut holes {
                        holes.push(TextRange::at(at, length));
                    }
                    at += length;
                }
                None => at += 1,
            },
            _ => at += 1,
        }
    }
    (TextRange::at(start, bytes.len() - start), bytes.len())
}

/// `$name`・`$name[…]`・`$name->name`・`{$…}`・`${…}` の長さ。
fn interpolation(bytes: &[u8]) -> Option<usize> {
    let word = |from: usize| {
        let rest = bytes.get(from..).unwrap_or_default();
        rest.iter().take_while(|byte| is_word(**byte)).count()
    };
    if bytes.starts_with(b"{$") || bytes.starts_with(b"${") {
        let bytes = &bytes[..bytes.len().min(MAX_INTERPOLATION)];
        let mut depth = 0_usize;
        let mut quote = None;
        let end = bytes.iter().position(|byte| {
            match (quote, byte) {
                (Some(open), _) => {
                    if open == *byte {
                        quote = None;
                    }
                }
                (None, b'\'' | b'"') => quote = Some(*byte),
                (None, b'{') => depth += 1,
                (None, b'}') => {
                    depth -= 1;
                    return depth == 0;
                }
                _ => {}
            }
            false
        });
        return end.map(|end| end + 1);
    }
    let is_name = bytes[0] == b'$'
        && bytes
            .get(1)
            .is_some_and(|b| is_word(*b) && !b.is_ascii_digit());
    if !is_name {
        return None;
    }
    let end = 1 + word(1);
    let rest = &bytes[end..];
    Some(match rest {
        [b'[', inner @ ..] => {
            let mut inner = inner.iter().take(MAX_INTERPOLATION);
            let close = inner.position(|byte| matches!(byte, b']' | b'"' | b'\n'));
            let close = close.filter(|close| rest[close + 1] == b']');
            close.map_or(end, |close| end + close + 2)
        }
        [b'-', b'>', next, ..] if is_word(*next) => end + 2 + word(end + 2),
        [b'?', b'-', b'>', next, ..] if is_word(*next) => end + 3 + word(end + 3),
        _ => end,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Operator,
    Operand,
    /// `array`。
    Array,
    /// `match`。
    Match,
    /// `match (…)`。
    MatchSubject,
}

/// 開いている括弧。
struct Frame {
    close: u8,
    has_values: bool,
    is_match: bool,
}

/// `range` の式の、クラス名の書かれた範囲。
pub fn expression(source: &str, range: TextRange) -> Vec<ClassList> {
    let mut found = Vec::new();
    let mut values = Values::new(source, &mut found);
    values.open(Container::Hole, Role::Class);
    let mut reader = Reader {
        source: &source[..range.end as usize],
        at: range.start as usize,
        values,
        frames: Vec::new(),
        last: Last::Operator,
        arrow_function: None,
    };
    while reader.token() {}
    while reader.pop().is_some() {}
    reader.values.close();
    reader.values.into_rest()
}

struct Reader<'a, 'f> {
    source: &'a str,
    at: usize,
    values: Values<'a, 'f>,
    frames: Vec<Frame>,
    last: Last,
    /// `fn` の書かれた深さ。次の `=>` は、配列のものでない。
    arrow_function: Option<usize>,
}

impl<'a, 'f> Reader<'a, 'f> {
    /// 今の括弧の中を読む意味があるなら、`values`。
    fn values(&mut self) -> Option<&mut Values<'a, 'f>> {
        let is_read = self.frames.last().is_none_or(|frame| frame.has_values);
        is_read.then_some(&mut self.values)
    }

    fn with(&mut self, act: impl FnOnce(&mut Values<'a, 'f>)) {
        if let Some(values) = self.values() {
            act(values);
        }
    }

    fn operator(&mut self, length: usize, act: impl FnOnce(&mut Values<'a, 'f>)) {
        self.at += length;
        self.last = Last::Operator;
        self.with(act);
    }

    fn operand(&mut self, last: Last) {
        self.last = last;
        self.with(Values::operand);
    }

    fn pop(&mut self) -> Option<Frame> {
        let frame = self.frames.pop()?;
        if frame.has_values {
            self.values.close();
        }
        Some(frame)
    }

    /// 1 つの字句を読む。終わりなら `false`。
    fn token(&mut self) -> bool {
        let source = self.source;
        let bytes = source.as_bytes();
        let Some(&byte) = bytes.get(self.at) else {
            return false;
        };
        if let Some(end) = skip_quiet(source, self.at, false) {
            if byte == b'<' {
                self.operand(Last::Operand);
            }
            self.at = end;
            return true;
        }
        let rest = &bytes[self.at..];
        let next = rest.get(1).copied();
        let is_operand = !matches!(self.last, Last::Operator);
        match byte {
            _ if byte.is_ascii_whitespace() => self.at += 1,
            b';' => return false,
            b'\'' | b'"' => self.string(byte),
            b'`' => {
                self.at = string(source, self.at, None).1;
                self.operand(Last::Operand);
            }
            b'0'..=b'9' => {
                let is_number = |byte: &u8| is_word(*byte) || *byte == b'.';
                self.at += rest.iter().take_while(|byte| is_number(byte)).count();
                self.operand(Last::Operand);
            }
            b'$' | b'\\' => {
                self.at += 1;
                self.at += rest[1..].iter().take_while(|b| is_word(**b)).count();
                self.operand(Last::Operand);
            }
            _ if is_word(byte) => self.word(),
            b'?' if rest.starts_with(b"?->") => self.member(3),
            b'-' if next == Some(b'>') => self.member(2),
            b':' if next == Some(b':') => self.member(2),
            b'.' if rest.starts_with(b"...") => {
                self.at += 3;
                self.last = Last::Operator;
            }
            b'.' if is_operand && next != Some(b'=') => self.operator(1, Values::plus),
            b'(' | b'[' | b'{' => self.open(byte),
            b')' | b']' | b'}' => self.close(byte),
            b',' => self.operator(1, Values::comma),
            b'=' if next == Some(b'>') => {
                let depth = self.frames.len();
                let is_function = self.arrow_function.take_if(|open| *open == depth);
                self.operator(2, |values| {
                    if is_function.is_some() || !values.double_arrow() {
                        values.arrow();
                    }
                });
            }
            b'?' if next == Some(b'?') => self.operator(2, Values::or),
            b'|' if next == Some(b'|') => self.operator(2, Values::or),
            b'&' if next == Some(b'&') => self.operator(2, Values::and),
            b'?' => self.operator(1, |values| values.question(false)),
            b':' => self.operator(1, Values::colon),
            _ => self.operator(1, |values| values.operator(byte)),
        }
        true
    }

    fn string(&mut self, quote: u8) {
        let mut holes = Vec::new();
        let (range, end) = string(self.source, self.at, Some(&mut holes));
        self.at = end;
        self.last = Last::Operand;
        let escape = match quote {
            b'\'' => Escape::PhpSingle,
            _ => Escape::PhpDouble,
        };
        self.with(|values| {
            values.text(ClassList {
                range,
                holes,
                shape: Shape::List,
                escape,
            });
        });
    }

    fn word(&mut self) {
        let rest = &self.source[self.at..];
        let length = rest.bytes().position(|byte| !is_word(byte));
        let word = &rest[..length.unwrap_or(rest.len())];
        self.at += word.len();
        match word.to_ascii_lowercase().as_str() {
            "and" => self.operator(0, Values::and),
            "or" => self.operator(0, Values::or),
            "xor" | "instanceof" | "new" | "clone" | "print" => {
                self.operator(0, |values| values.operator(b'='));
            }
            "fn" => {
                self.arrow_function = Some(self.frames.len());
                self.operand(Last::Operand);
            }
            "array" => self.operand(Last::Array),
            "match" => self.operand(Last::Match),
            _ => self.operand(Last::Operand),
        }
    }

    /// `->name`・`::name`。
    fn member(&mut self, length: usize) {
        self.at += length;
        let rest = &self.source.as_bytes()[self.at..];
        self.at += rest.iter().take_while(|byte| is_word(**byte)).count();
        self.last = Last::Operand;
        self.with(|values| values.member(false));
    }

    fn open(&mut self, byte: u8) {
        let last = std::mem::replace(&mut self.last, Last::Operator);
        let is_match = byte == b'(' && last == Last::Match;
        let has_values = self.values().is_some_and(|values| {
            let role = values.role();
            match (byte, last) {
                (b'(', Last::Operator) => values.open(Container::Group, role),
                (b'(', Last::Array) | (b'[', Last::Operator) => {
                    values.open(Container::PhpArray, role)
                }
                (b'{', Last::MatchSubject) => values.open(Container::Match, role),
                (b'[', _) => {
                    values.index();
                    false
                }
                _ => {
                    values.call();
                    false
                }
            }
        });
        self.at += 1;
        self.frames.push(Frame {
            close: match byte {
                b'(' => b')',
                b'[' => b']',
                _ => b'}',
            },
            has_values,
            is_match,
        });
    }

    fn close(&mut self, byte: u8) {
        self.at += 1;
        self.last = Last::Operand;
        // 書きかけでは、対にならないものは読み飛ばす。
        if self.frames.last().is_none_or(|frame| frame.close != byte) {
            return;
        }
        if self.pop().is_some_and(|frame| frame.is_match) {
            self.last = Last::MatchSubject;
        }
    }
}
