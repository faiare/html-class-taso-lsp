//! タグの、引用符で囲んだ `class` 属性。

use std::borrow::Cow;

use super::{ClassList, Escape, Shape};
use crate::text::TextRange;

pub fn lists(source: &str) -> Vec<ClassList> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(next) = source[at..].find('<') {
        at += next + 1;
        if let Some(rest) = source[at..].strip_prefix("!--") {
            at += rest.find("-->").map_or(source.len() - at, |end| end + 3);
        } else if source[at..].starts_with(|first: char| first.is_ascii_alphabetic()) {
            at = tag(source, at, &mut found);
        }
    }
    found
}

/// 名前が `at` から始まるタグを読み、終わりの位置を返す。
fn tag(source: &str, mut at: usize, found: &mut Vec<ClassList>) -> usize {
    let is_name = |character: char| {
        !character.is_ascii_whitespace() && !matches!(character, '=' | '>' | '/' | '"' | '\'')
    };
    let end = |at: usize, is_in: &dyn Fn(char) -> bool| {
        let rest = &source[at..];
        at + rest.find(|c| !is_in(c)).unwrap_or(rest.len())
    };
    let is_space = |character: char| character.is_ascii_whitespace();
    at = end(at, &is_name);
    loop {
        at = end(at, &is_space);
        let Some(first) = source[at..].chars().next() else {
            return at;
        };
        if first == '>' {
            return at + 1;
        }
        let name_end = end(at, &is_name);
        if name_end == at {
            at += first.len_utf8();
            continue;
        }
        let name = &source[at..name_end];
        at = end(name_end, &is_space);
        if !source[at..].starts_with('=') {
            continue;
        }
        at = end(at + 1, &is_space);
        let Some(quote) = source[at..]
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\''))
        else {
            continue;
        };
        let start = at + 1;
        let length = source[start..].find(quote);
        let length = length.unwrap_or(source.len() - start);
        if name.eq_ignore_ascii_case("class") || name == "className" {
            found.push(ClassList {
                range: TextRange::at(start, length),
                holes: Vec::new(),
                shape: Shape::List,
                escape: Escape::Html,
            });
        }
        at = (start + length + 1).min(source.len());
    }
}

/// 名前に現れうる文字参照だけを戻す。ほかは、書かれたまま残す。
pub fn unescape(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut written = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        written.push_str(&rest[..at]);
        rest = &rest[at..];
        let read = rest.find(';').and_then(|end| {
            let name = &rest[1..end];
            let character = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(digits) => u32::from_str_radix(digits, 16),
                        None => number.parse(),
                    };
                    char::from_u32(code.ok()?)?
                }
            };
            Some((character, end + 1))
        });
        let (character, length) = read.unwrap_or(('&', 1));
        written.push(character);
        rest = &rest[length..];
    }
    written.push_str(rest);
    Cow::Owned(written)
}
