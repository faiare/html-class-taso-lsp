//! 範囲の中の、文字の書き換え方。

use std::borrow::Cow;

/// 範囲の中の、文字の書き換え方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Escape {
    /// 書かれたまま。
    None,
    /// `&amp;` など。
    Html,
    /// 引用符で囲まない属性の値。`&amp;` などに加えて、値を終わらせる文字も書き換える。
    HtmlUnquoted,
    /// JavaScript の文字列の `\\` など。
    Script,
    /// HTML の属性の値に書いた、JavaScript の文字列。
    ScriptInHtml,
    /// PHP の `'…'`。`\'` と `\\` だけを書き換える。
    PhpSingle,
    /// PHP の `"…"`。
    PhpDouble,
}

impl Escape {
    /// 書かれた `text` の表すもの。
    #[must_use]
    pub fn unescape(self, text: &str) -> Cow<'_, str> {
        match self {
            Self::None => Cow::Borrowed(text),
            Self::Html | Self::HtmlUnquoted => unescape_html(text),
            Self::Script => unescape_backslash(text, |_| true),
            Self::ScriptInHtml => match unescape_html(text) {
                Cow::Borrowed(text) => unescape_backslash(text, |_| true),
                Cow::Owned(text) => Cow::Owned(unescape_backslash(&text, |_| true).into_owned()),
            },
            Self::PhpSingle => unescape_backslash(text, |next| matches!(next, '\\' | '\'')),
            Self::PhpDouble => unescape_backslash(text, |next| matches!(next, '\\' | '"' | '$')),
        }
    }

    /// `name` を、範囲の中に書く形にしたもの。
    #[must_use]
    pub fn escape(self, name: &str) -> Cow<'_, str> {
        let html = |character| format!("&#{};", u32::from(character));
        let backslash = |character| format!("\\{character}");
        match self {
            Self::None => Cow::Borrowed(name),
            Self::Html => replace(name, &['&', '"', '\''], html),
            Self::HtmlUnquoted => {
                replace(name, &['&', '"', '\'', '`', '<', '>', '=', '{', '}'], html)
            }
            Self::Script => replace(name, &['\\', '"', '\'', '`'], backslash),
            Self::ScriptInHtml => {
                replace(
                    name,
                    &['\\', '"', '\'', '`', '&'],
                    |character| match character {
                        '&' => html(character),
                        '"' | '\'' => format!("\\{}", html(character)),
                        _ => backslash(character),
                    },
                )
            }
            Self::PhpSingle => replace(name, &['\\', '\''], backslash),
            Self::PhpDouble => replace(name, &['\\', '"', '$'], backslash),
        }
    }
}

/// `special` の文字だけを書き換える。
fn replace<'a>(name: &'a str, special: &[char], write: impl Fn(char) -> String) -> Cow<'a, str> {
    if !name.contains(special) {
        return Cow::Borrowed(name);
    }
    let mut written = String::with_capacity(name.len() + 8);
    for character in name.chars() {
        if special.contains(&character) {
            written.push_str(&write(character));
        } else {
            written.push(character);
        }
    }
    Cow::Owned(written)
}

/// `is_escaped` の文字の前の `\` を除く。名前に現れない `\n` などは考えない。
fn unescape_backslash(text: &str, is_escaped: impl Fn(char) -> bool) -> Cow<'_, str> {
    if !text.contains('\\') {
        return Cow::Borrowed(text);
    }
    let mut characters = text.chars().peekable();
    let mut written = String::with_capacity(text.len());
    while let Some(character) = characters.next() {
        if character == '\\'
            && let Some(escaped) = characters.next_if(|next| is_escaped(*next))
        {
            written.push(escaped);
        } else {
            written.push(character);
        }
    }
    Cow::Owned(written)
}

/// 文字参照の名前と数字の、長さの上限。`&` ごとに、遠くの `;` まで読まない。
const MAX_REFERENCE: usize = 10;

/// 名前に現れうる文字参照だけを戻す。ほかは、書かれたまま残す。
fn unescape_html(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut written = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        written.push_str(&rest[..at]);
        rest = &rest[at..];
        let (character, length) = reference(rest).unwrap_or(('&', 1));
        written.push(character);
        rest = &rest[length..];
    }
    written.push_str(rest);
    Cow::Owned(written)
}

/// `text` の初めの文字参照の、表す文字と長さ。
fn reference(text: &str) -> Option<(char, usize)> {
    let mut bytes = text.bytes().take(MAX_REFERENCE + 2);
    let end = bytes.position(|byte| byte == b';')?;
    let name = &text[1..end];
    let character = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "lbrack" | "lsqb" => '[',
        "rbrack" | "rsqb" => ']',
        "colon" => ':',
        "sol" => '/',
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_names_are_read_back() {
        let names = ["a", "content-['\"']", "[&>p]:a\\b", "w-[calc(1px=`$x`)]"];
        let ways = [
            Escape::None,
            Escape::Html,
            Escape::HtmlUnquoted,
            Escape::Script,
            Escape::ScriptInHtml,
            Escape::PhpSingle,
            Escape::PhpDouble,
        ];
        for name in names {
            for way in ways {
                assert_eq!(way.unescape(&way.escape(name)), name, "{way:?}");
            }
        }
        assert!(!Escape::ScriptInHtml.escape("\"'").contains(['"', '\'']));
    }

    #[test]
    fn unknown_references_are_kept() {
        let text = "[&>p]:&nbsp;&#x26;&amp;&#99999999;&";
        assert_eq!(
            Escape::Html.unescape(text),
            "[&>p]:&nbsp;&&&#99999999;&",
            "{text}"
        );
        assert_eq!(Escape::PhpSingle.unescape(r"\d\'"), r"\d'");
    }
}
