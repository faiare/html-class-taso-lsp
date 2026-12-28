//! スタイルシートの読み取り。

use super::{Block, Class, Import, Sheet};
use crate::language::Syntax;
use crate::text::TextRange;

pub fn read(source: &str, syntax: Syntax) -> Sheet {
    let mut reader = Reader {
        source,
        syntax,
        at: 0,
        sheet: Sheet::default(),
        open: Vec::new(),
    };
    reader.run();
    reader.sheet
}

struct Reader<'a> {
    source: &'a str,
    syntax: Syntax,
    at: usize,
    sheet: Sheet,
    /// 開いている `{` ごとの、そこで宣言したクラスの `sheet.classes` での始まり。
    open: Vec<std::ops::Range<usize>>,
}

impl Reader<'_> {
    fn run(&mut self) {
        let mut start = 0;
        while let Some(byte) = self.source.as_bytes().get(self.at) {
            match byte {
                b'{' => {
                    let first = self.sheet.classes.len();
                    self.selector(start, self.at);
                    self.open.push(first..self.sheet.classes.len());
                    self.at += 1;
                    start = self.at;
                }
                b'}' => {
                    self.at += 1;
                    if let Some(classes) = self.open.pop() {
                        self.close(classes);
                    }
                    start = self.at;
                }
                b';' => {
                    self.import(start, self.at);
                    self.at += 1;
                    start = self.at;
                }
                _ => self.skip(),
            }
        }
        while let Some(classes) = self.open.pop() {
            self.close(classes);
        }
    }

    /// 閉じた所を、宣言したクラスの範囲の終わりにする。
    fn close(&mut self, classes: std::ops::Range<usize>) {
        let end = u32::try_from(self.at).unwrap_or(u32::MAX);
        for class in &mut self.sheet.classes[classes] {
            class.rule.end = end;
        }
    }

    /// コメントか文字列か 1 文字を飛ばす。
    fn skip(&mut self) {
        let rest = &self.source[self.at..];
        let length = if let Some(comment) = rest.strip_prefix("/*") {
            comment.find("*/").map_or(rest.len(), |end| end + 4)
        } else if rest.starts_with("//") && self.syntax != Syntax::Css {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with(['"', '\'']) {
            let quote = rest.as_bytes()[0];
            let mut bytes = rest.bytes().enumerate().skip(1);
            loop {
                match bytes.next() {
                    Some((_, b'\\')) => {
                        bytes.next();
                    }
                    Some((at, byte)) if byte == quote || byte == b'\n' => break at + 1,
                    Some(_) => {}
                    None => break rest.len(),
                }
            }
        } else {
            rest.chars().next().map_or(1, char::len_utf8)
        };
        self.at += length;
    }

    /// `start..end` のセレクターの中のクラスを加える。
    fn selector(&mut self, start: usize, end: usize) {
        let resume = self.at;
        self.at = start;
        // 前の規則との間の、空白とコメントは含まない。
        while self.at < end {
            let rest = &self.source[self.at..end];
            let is_comment =
                rest.starts_with("/*") || rest.starts_with("//") && self.syntax != Syntax::Css;
            if !is_comment && !rest.starts_with(|first: char| first.is_ascii_whitespace()) {
                break;
            }
            self.skip();
        }
        let rule = TextRange::at(self.at, end.saturating_sub(self.at));
        let is_at_rule = self.source[self.at..end].starts_with('@');
        while self.at < end && !is_at_rule {
            if self.source.as_bytes()[self.at] != b'.' {
                self.skip();
                continue;
            }
            self.at += 1;
            let (name, length) = name(&self.source[self.at..end]);
            if !name.is_empty() {
                self.sheet.classes.push(Class {
                    name: name.into(),
                    range: TextRange::at(self.at, length),
                    rule,
                });
            }
            self.at += length;
        }
        self.at = resume;
    }

    fn import(&mut self, start: usize, end: usize) {
        let text = &self.source[start..end];
        let words = ["@import", "@use", "@forward"];
        let Some(at) = words.iter().find_map(|word| text.find(word)) else {
            return;
        };
        let Some(open) = text[at..].find(['"', '\'']).map(|open| at + open + 1) else {
            return;
        };
        let quote = char::from(text.as_bytes()[open - 1]);
        if let Some(length) = text[open..].find(quote) {
            let range = TextRange::at(start + open, length);
            let target = range.of(self.source).into();
            self.sheet.imports.push(Import { target, range });
        }
    }
}

/// `text` の初めの名前と、その書かれた長さ。名前でなければ空。
fn name(text: &str) -> (String, usize) {
    let mut name = String::new();
    let mut characters = text.char_indices().peekable();
    while let Some(&(at, character)) = characters.peek() {
        let is_digit = character.is_ascii_digit();
        if character == '\\' {
            characters.next();
            let mut code = String::new();
            while let Some((_, digit)) =
                characters.next_if(|(_, c)| code.len() < 6 && c.is_ascii_hexdigit())
            {
                code.push(digit);
            }
            if code.is_empty() {
                name.extend(characters.next().map(|(_, escaped)| escaped));
            } else {
                characters.next_if(|(_, c)| c.is_ascii_whitespace());
                let code = u32::from_str_radix(&code, 16).ok();
                name.push(code.and_then(char::from_u32).unwrap_or('\u{fffd}'));
            }
        } else if character.is_ascii_alphabetic()
            || matches!(character, '-' | '_')
            || !character.is_ascii()
            || is_digit && at > 0
        {
            name.push(character);
            characters.next();
        } else {
            return (name, at);
        }
    }
    (name, text.len())
}

pub fn blocks(source: &str) -> Vec<Block> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(open) = source[at..].find("<style") {
        at += open + "<style".len();
        let Some(length) = source[at..].find('>') else {
            break;
        };
        let attributes = &source[at..at + length];
        at += length + 1;
        let length = source[at..].find("</style").unwrap_or(source.len() - at);
        let syntax = if !attributes.contains("lang=") {
            Some(Syntax::Css)
        } else if attributes.contains("scss") {
            Some(Syntax::Scss)
        } else if attributes.contains("less") {
            Some(Syntax::Less)
        } else {
            attributes.contains("css").then_some(Syntax::Css)
        };
        found.extend(syntax.map(|syntax| Block {
            range: TextRange::at(at, length),
            syntax,
        }));
        at += length;
    }
    found
}
