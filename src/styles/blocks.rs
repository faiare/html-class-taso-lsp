//! ほかの言語のファイルの中の `<style>`。

use std::borrow::Cow;

use super::Block;
use super::lexer::MASK;
use crate::language::{Host, Syntax};
use crate::text::TextRange;

/// 中をタグとして読まない要素。
const RAW: [&str; 4] = ["style", "script", "textarea", "title"];

/// `with_modules` なら、Vue の `module` の付いたものも含む。
pub fn blocks(source: &str, host: Host, with_modules: bool) -> Vec<Block> {
    // 部品の名前と区別するので、大文字の `<Title>` などは当たらない。`<style />` の形で閉じられる。
    let is_component = matches!(host, Host::Vue | Host::Svelte | Host::Astro);
    let mut found = Vec::new();
    let mut at = match host {
        Host::Astro => front_matter(source),
        _ => 0,
    };
    while let Some(open) = source[at..].find('<') {
        at += open + 1;
        if let Some(comment) = source[at..].strip_prefix("!--") {
            at = comment
                .find("-->")
                .map_or(source.len(), |end| at + "!--".len() + end);
            continue;
        }
        if !source[at..].starts_with(|first: char| first.is_ascii_alphabetic()) {
            continue;
        }
        let tag = Tag::read(source, at);
        at = tag.end;
        let raw = RAW
            .iter()
            .find(|raw| tag.name == **raw || !is_component && tag.name.eq_ignore_ascii_case(raw));
        let Some(raw) = raw.filter(|_| tag.is_closed && !(is_component && tag.is_empty)) else {
            continue;
        };
        let end = end_tag(source, at, raw);
        // Vue の `module` の付いたものは、CSS Modules と同じく、`class` に名前を直に書かない。
        if *raw == "style" && (with_modules || !(host == Host::Vue && tag.is_module)) {
            let syntax = tag.lang.or(tag.kind).map_or(Some(Syntax::Css), syntax);
            found.extend(syntax.map(|syntax| Block {
                range: TextRange::at(at, end - at),
                syntax,
            }));
        }
        at = end;
    }
    found
}

/// Astro の、初めの `---` で囲んだ TypeScript の終わり。
fn front_matter(source: &str) -> usize {
    let text =
        source.trim_start_matches(|first: char| first == '\u{feff}' || first.is_whitespace());
    let Some(inner) = text.strip_prefix("---") else {
        return 0;
    };
    let start = source.len() - inner.len();
    inner.find("\n---").map_or(0, |end| start + end + 4)
}

/// `name` の要素の、`at` からの中身の終わり。閉じていなければ、`source` の終わり。
fn end_tag(source: &str, mut at: usize, name: &str) -> usize {
    while let Some(open) = source[at..].find("</") {
        at += open;
        let rest = &source.as_bytes()[at + 2..];
        let is_same = rest
            .get(..name.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(name.as_bytes()));
        let next = rest.get(name.len());
        if is_same && next.is_none_or(|next| next.is_ascii_whitespace() || b"/>".contains(next)) {
            return at;
        }
        at += 2;
    }
    source.len()
}

/// `lang` か `type` の値の表す書き方。字下げの Sass と Stylus は読まない。
fn syntax(value: &str) -> Option<Syntax> {
    let value = value.split(';').next()?.trim().to_ascii_lowercase();
    let name = value.strip_prefix("text/").unwrap_or(&value);
    match name.strip_prefix("x-").unwrap_or(name) {
        "" | "css" | "postcss" | "pcss" | "tailwindcss" => Some(Syntax::Css),
        "scss" => Some(Syntax::Scss),
        "less" => Some(Syntax::Less),
        _ => None,
    }
}

/// 開始タグ。
struct Tag<'a> {
    name: &'a str,
    lang: Option<&'a str>,
    /// `type` の値。
    kind: Option<&'a str>,
    is_module: bool,
    /// `/>` で終わるか。
    is_empty: bool,
    /// `>` があるか。
    is_closed: bool,
    end: usize,
}

impl<'a> Tag<'a> {
    /// `at` から始まる名前のタグ。`>` の前に次の `<` があれば、そこまで。
    fn read(source: &'a str, at: usize) -> Self {
        let bytes = source.as_bytes();
        let until = |at: usize, stops: &[u8]| {
            let rest = bytes[at..].iter();
            let is_in = |byte: &&u8| !byte.is_ascii_whitespace() && !stops.contains(byte);
            at + rest.take_while(is_in).count()
        };
        let space = |at: usize| {
            let rest = bytes[at..].iter();
            at + rest.take_while(|byte| byte.is_ascii_whitespace()).count()
        };
        let name_end = until(at, b"/><");
        let mut tag = Self {
            name: &source[at..name_end],
            lang: None,
            kind: None,
            is_module: false,
            is_empty: false,
            is_closed: false,
            end: name_end,
        };
        loop {
            tag.end = space(tag.end);
            match bytes.get(tag.end) {
                None | Some(b'<') => return tag,
                Some(b'>') => {
                    tag.end += 1;
                    tag.is_closed = true;
                    return tag;
                }
                Some(b'/' | b'=') => {
                    tag.is_empty = bytes[tag.end] == b'/';
                    tag.end += 1;
                    continue;
                }
                Some(_) => tag.is_empty = false,
            }
            let name = tag.end;
            tag.end = until(name, b"=/><");
            let name = &source[name..tag.end];
            let equals = space(tag.end);
            let mut value = "";
            if bytes.get(equals) == Some(&b'=') {
                let start = space(equals + 1);
                if let Some(quote @ (b'"' | b'\'')) = bytes.get(start) {
                    let length = source[start + 1..].find(char::from(*quote));
                    let end = length.map_or(source.len(), |length| start + 1 + length);
                    value = &source[start + 1..end];
                    tag.end = (end + 1).min(source.len());
                } else {
                    tag.end = until(start, b"><");
                    value = &source[start..tag.end];
                }
            }
            // 同じ属性は、初めのものを使う。
            if name.eq_ignore_ascii_case("lang") {
                tag.lang.get_or_insert(value);
            } else if name.eq_ignore_ascii_case("type") {
                tag.kind.get_or_insert(value);
            } else if name == "module" {
                tag.is_module = true;
            }
        }
    }
}

/// PHP の `<?php … ?>` と、Blade の `{{ … }}`・`{!! … !!}`・`{{-- … --}}` を、同じ長さの [`MASK`] で
/// 塗りつぶしたもの。
pub fn mask(source: &str) -> Cow<'_, str> {
    let mut masked = String::new();
    let mut copied = 0;
    let mut at = 0;
    while let Some(open) = source[at..].find(['<', '{']) {
        at += open;
        let rest = &source[at..];
        // 閉じていないものを終わりまで飛ばすのは、PHP のコードとコメントだけ。
        let (close, reaches_end) = if rest.starts_with("<?") {
            ("?>", true)
        } else if rest.starts_with("{{--") {
            ("--}}", true)
        } else if rest.starts_with("{{") {
            ("}}", false)
        } else if rest.starts_with("{!!") {
            ("!!}", false)
        } else {
            at += 1;
            continue;
        };
        let end = if reaches_end {
            let end = rest.find(close).map(|end| end + close.len());
            at + end.unwrap_or(rest.len())
        } else {
            // JavaScript などの `{{` を、要素をまたいで式とみなさない。
            let stop = rest.match_indices(['}', '!', '<']).find(|(stop, _)| {
                rest[*stop..].starts_with(close) || rest[*stop..].starts_with("</")
            });
            match stop {
                Some((stop, "<")) => {
                    at += stop + 1;
                    continue;
                }
                Some((stop, _)) => at + stop + close.len(),
                // この後ろにも、`close` はない。
                None => {
                    at += 2;
                    let next = source[at..].find("<?");
                    at = next.map_or(source.len(), |next| at + next);
                    continue;
                }
            }
        };
        masked.push_str(&source[copied..at]);
        masked.extend(std::iter::repeat_n(char::from(MASK), end - at));
        (at, copied) = (end, end);
    }
    if copied == 0 {
        return Cow::Borrowed(source);
    }
    masked.push_str(&source[copied..]);
    Cow::Owned(masked)
}
