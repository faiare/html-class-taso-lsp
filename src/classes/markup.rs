//! HTML と、HTML に式を埋め込む書き方（Vue・Svelte・PHP・Blade）のタグ。
//!
//! 埋め込んだ JavaScript は [`script`](super::script) が、PHP は [`php`](super::php) が読む。Astro の本文は、
//! 式の中にもタグを書けるので、[`script`](super::script) が読む。

use super::php::{self, Island, Islands};
use super::script::{self, Dialect, Part};
use super::values::{Edge, cut};
use super::{ClassList, Escape, Shape};
use crate::language::Host;
use crate::text::TextRange;

pub fn lists(source: &str, host: Host, found: &mut Vec<ClassList>) {
    let mut reader = Reader {
        source,
        bytes: source.as_bytes(),
        host,
        at: 0,
        islands: Islands::default(),
        quotes: Quotes::default(),
        lacks_mustache: false,
        templates: 0,
        found,
    };
    while reader.at < source.len() {
        reader.text();
    }
}

/// Astro の、初めの `---` の間と、本文。
pub fn astro(source: &str, found: &mut Vec<ClassList>) {
    let mut body = 0;
    let trimmed = source.trim_start_matches('\u{feff}').trim_start();
    if let Some(inner) = trimmed.strip_prefix("---") {
        let start = source.len() - inner.len();
        // 閉じる `---` は、行の初めに書く。
        let mut lines = inner.match_indices('\n').map(|(at, _)| start + at + 1);
        let end = lines.find(|line| {
            source[*line..]
                .trim_start_matches([' ', '\t'])
                .starts_with("---")
        });
        let end = end.unwrap_or(source.len());
        script::scan(&source[..end], start, Part::Code, Dialect::SCRIPT, found);
        let rest = source[end..].trim_start().trim_start_matches('-');
        body = source.len() - rest.len();
    }
    let dialect = Dialect {
        is_astro: true,
        ..Dialect::JSX
    };
    script::scan(source, body, Part::Document, dialect, found);
}

/// 後ろに閉じる引用符がないと分かったもの。探し直さない。
#[derive(Default)]
pub struct Quotes {
    missing: [bool; 2],
}

impl Quotes {
    fn is_missing(&mut self, quote: u8) -> &mut bool {
        &mut self.missing[usize::from(quote == b'\'')]
    }

    fn find(&mut self, source: &str, start: usize, quote: u8) -> Option<usize> {
        let is_missing = self.is_missing(quote);
        if *is_missing {
            return None;
        }
        let close = source[start..].find(char::from(quote));
        *is_missing = close.is_none();
        close.map(|length| start + length)
    }
}

/// 属性の値。
pub struct Value {
    pub range: TextRange,
    /// 値の後ろ。
    pub next: usize,
}

/// `at` の引用符から始まる、式を含まない値。
pub fn quoted(source: &str, at: usize, quotes: &mut Quotes) -> Value {
    let close = quotes.find(source, at + 1, source.as_bytes()[at]);
    value(source, at + 1, close, &[])
}

/// `start` から `close` の引用符までの値。
///
/// `class="a>⏎<p class="b">` のように、次の属性の引用符で閉じているものは、閉じ忘れとみなして、行か
/// タグの終わりまでにする。
fn value(source: &str, start: usize, close: Option<usize>, holes: &[TextRange]) -> Value {
    let range = TextRange::at(start, close.unwrap_or(source.len()) - start);
    let is_closed = close.is_some_and(|close| {
        source.as_bytes()[close - 1] != b'='
            || close == start
            || line_end(source, range, holes) == range.end
    });
    if let Some(close) = close.filter(|_| is_closed) {
        return Value {
            range,
            next: close + 1,
        };
    }
    let end = line_end(source, range, holes);
    Value {
        range: TextRange::new(range.start, end),
        next: end as usize,
    }
}

/// `range` の中の、式の外の、初めの改行か、括弧の外の `>` の位置。なければ `range` の終わり。
pub fn line_end(source: &str, range: TextRange, holes: &[TextRange]) -> u32 {
    let mut holes = holes.iter().peekable();
    let mut depth = 0_usize;
    let mut at = range.start;
    while at < range.end {
        if let Some(hole) = holes.next_if(|hole| hole.start <= at) {
            at = at.max(hole.end);
            continue;
        }
        match source.as_bytes()[at as usize] {
            b'\n' | b'\r' => return at,
            b'>' if depth == 0 => return at,
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        at += 1;
    }
    range.end
}

/// `at` の `<!` から始まる、コメントか宣言の後ろ。
pub fn declaration_end(source: &str, at: usize) -> usize {
    let rest = &source[at..];
    let length = if rest.starts_with("<!--") {
        // `<!-->` も閉じている。
        rest[2..].find("-->").map(|end| end + 5)
    } else {
        rest.find('>').map(|end| end + 1)
    };
    length.map_or(source.len(), |length| at + length)
}

/// `start` から後ろの、`</name` の始まり。なければ終わり。
pub fn raw_end(source: &str, start: usize, name: &str, mut islands: Option<&mut Islands>) -> usize {
    let bytes = source.as_bytes();
    let mut at = start;
    while let Some(next) = source[at..].find('<') {
        at += next;
        let island = islands.as_mut().and_then(|islands| islands.at(source, at));
        if let Some(island) = island {
            at = island.end;
            continue;
        }
        let after = &bytes[at + 1..];
        let closes = after.first() == Some(&b'/')
            && after
                .get(1..=name.len())
                .is_some_and(|b| b.eq_ignore_ascii_case(name.as_bytes()))
            && after
                .get(name.len() + 1)
                .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'>' | b'/'));
        if closes {
            return at;
        }
        at += 1;
    }
    source.len()
}

/// 属性の種類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Attribute {
    Class,
    /// 値が、クラス名を値とする JavaScript の式。
    BoundClass,
    /// 値が JavaScript。
    Bound,
    Other,
}

/// 中を読む前に要る、タグの属性。
#[derive(Default)]
struct Tag<'a> {
    language: Option<&'a str>,
    kind: Option<&'a str>,
    closes_itself: bool,
}

struct Reader<'a, 'f> {
    source: &'a str,
    bytes: &'a [u8],
    host: Host,
    at: usize,
    islands: Islands,
    quotes: Quotes,
    /// 後ろに `}}` がないと分かっている。
    lacks_mustache: bool,
    /// Vue の、開いている `<template>` の数。
    templates: usize,
    found: &'f mut Vec<ClassList>,
}

impl<'a> Reader<'a, '_> {
    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }

    fn skip_while(&mut self, matches: impl Fn(u8) -> bool) {
        let rest = self.rest().iter();
        self.at += rest.take_while(|byte| matches(**byte)).count();
    }

    /// 今の位置の PHP。
    fn island(&mut self) -> Option<Island> {
        let is_open = self.host == Host::Php && matches!(self.rest(), [b'<' | b'{', ..]);
        let island = is_open.then(|| self.islands.at(self.source, self.at));
        island.flatten()
    }

    /// タグの外。
    fn text(&mut self) {
        let host = self.host;
        self.skip_while(|byte| match byte {
            b'<' => false,
            b'{' => host == Host::Html,
            b'@' => host != Host::Php,
            _ => true,
        });
        if let Some(island) = self.island() {
            self.at = island.end;
            return;
        }
        match self.rest() {
            [b'<', b'!', ..] => self.at = declaration_end(self.source, self.at),
            [b'<', b'/', ..] => {
                self.at += 2;
                let name = self.name();
                if name == "template" {
                    self.templates = self.templates.saturating_sub(1);
                }
            }
            [b'<', next, ..] if next.is_ascii_alphabetic() => {
                self.at += 1;
                self.tag();
            }
            [b'{', b'{', ..] if host == Host::Vue => self.mustache(),
            [b'{', ..] if host == Host::Svelte => {
                self.braces(false);
            }
            [b'@', ..] => {
                let directive = self.islands.directive(self.source, self.at);
                self.at = directive.map_or(self.at + 1, |directive| directive.end);
            }
            _ => self.at += 1,
        }
        self.at = self.at.min(self.source.len());
    }

    /// Vue の `{{ … }}`。
    fn mustache(&mut self) {
        let start = self.at + 2;
        self.at = start;
        if self.lacks_mustache {
            return;
        }
        match self.source[start..].find("}}") {
            Some(length) => {
                self.script(TextRange::at(start, length), Part::Code);
                self.at = start + length + 2;
            }
            None => self.lacks_mustache = true,
        }
    }

    /// Vue の、属性の値などの式。
    fn script(&mut self, range: TextRange, part: Part) {
        let dialect = Dialect {
            escape: Escape::ScriptInHtml,
            ..Dialect::SCRIPT
        };
        let source = &self.source[..range.end as usize];
        script::scan(source, range.start as usize, part, dialect, self.found);
    }

    /// Svelte の `{…}`。クラス名は、前後とのつながりを確かめてから加えるように返す。
    fn braces(&mut self, is_class: bool) -> Vec<ClassList> {
        let part = Part::Braces { is_class };
        let scanned = script::scan(self.source, self.at, part, Dialect::SCRIPT, self.found);
        self.at = scanned.end;
        scanned.rest
    }

    /// タグか属性の名前。
    fn name(&mut self) -> &'a str {
        let start = self.at;
        while let Some(byte) = self.rest().first() {
            let is_end = byte.is_ascii_whitespace()
                || matches!(byte, b'>' | b'/' | b'"' | b'\'')
                || *byte == b'=' && self.at > start
                || *byte == b'{' && self.host == Host::Svelte
                || self.island().is_some();
            if is_end {
                break;
            }
            self.at += 1;
        }
        &self.source[start..self.at]
    }

    /// タグの、`<` の後ろ。
    fn tag(&mut self) {
        let name = self.name();
        let mut tag = Tag::default();
        while let Some(&byte) = self.rest().first() {
            if byte == b'>' {
                self.at += 1;
                return self.content(name, &tag);
            }
            tag.closes_itself = byte == b'/';
            if byte.is_ascii_whitespace() || matches!(byte, b'/' | b'"' | b'\'') {
                self.at += 1;
            } else if let Some(island) = self.island() {
                self.at = island.end;
            } else if byte == b'{' && self.host == Host::Svelte {
                self.braces(false);
            } else if byte != b'@' || self.host != Host::Php || !self.directive() {
                self.attribute(&mut tag);
            }
        }
    }

    /// タグの中の Blade の指示。違えば、何も進めずに `false`。
    fn directive(&mut self) -> bool {
        let Some(directive) = self.islands.directive(self.source, self.at) else {
            return false;
        };
        self.at = directive.end;
        if directive.name == "class"
            && let Some(arguments) = directive.arguments
        {
            let lists = php::expression(self.source, arguments);
            self.found.extend(lists);
        }
        true
    }

    fn attribute(&mut self, tag: &mut Tag<'a>) {
        let start = self.at;
        let name = self.name();
        if name.is_empty() {
            self.at += 1;
            return;
        }
        let is_svelte = self.host == Host::Svelte;
        if is_svelte && let Some(directive) = name.strip_prefix("class:") {
            let range = TextRange::at(start + "class:".len(), directive.len());
            self.add(range, Vec::new(), Shape::Name, Escape::None);
        }
        let is_space = |byte: u8| byte.is_ascii_whitespace();
        self.skip_while(is_space);
        if self.rest().first() != Some(&b'=') {
            return;
        }
        self.at += 1;
        let kind = self.kind(name);
        let after = self.at;
        self.skip_while(is_space);
        let range = match self.rest().first() {
            Some(quote @ (b'"' | b'\'')) => self.quoted(*quote, kind),
            // `class=⏎<p>` は、書きかけ。
            Some(b'<') if self.island().is_none() => {
                self.at = after;
                self.unquoted(kind)
            }
            _ => self.unquoted(kind),
        };
        let written = range.of(self.source);
        match name {
            "lang" => tag.language = Some(written),
            "type" => tag.kind = Some(written),
            _ => {}
        }
    }

    fn kind(&self, name: &str) -> Attribute {
        let is_vue = self.host == Host::Vue;
        match name {
            _ if name.eq_ignore_ascii_case("class") => Attribute::Class,
            ":class" | "v-bind:class" if is_vue => Attribute::BoundClass,
            _ if is_vue && (name.starts_with([':', '@', '#']) || name.starts_with("v-")) => {
                Attribute::Bound
            }
            _ => Attribute::Other,
        }
    }

    /// 引用符で囲んだ値。中身の範囲を返す。
    fn quoted(&mut self, quote: u8, kind: Attribute) -> TextRange {
        let first = self.found.len();
        let start = self.at + 1;
        let (close, holes) = if matches!(self.host, Host::Svelte | Host::Php) {
            self.at = start;
            // 閉じる引用符がないなら、行の終わりまでしか使わない。
            let is_missing = *self.quotes.is_missing(quote);
            let line = is_missing.then(|| self.source[start..].find('\n'));
            let limit = line
                .flatten()
                .map_or(self.source.len(), |line| start + line);
            let is_quote = match quote {
                b'"' => |byte| byte == b'"',
                _ => |byte| byte == b'\'',
            };
            let holes = self.holes(kind, is_quote, limit);
            let is_closed = self.rest().first() == Some(&quote) && self.at < limit;
            *self.quotes.is_missing(quote) |= !is_closed;
            (is_closed.then_some(self.at), holes)
        } else {
            (self.quotes.find(self.source, start, quote), Vec::new())
        };
        let value = value(self.source, start, close, &holes);
        let range = value.range;
        self.at = value.next;
        // 閉じ忘れなら、後ろの式は、もう一度読む。
        let mut added = self.found.split_off(first);
        added.retain(|list| list.range.start < range.end);
        self.found.append(&mut added);
        self.value(range, holes, kind, Shape::List, Escape::Html);
        range
    }

    /// 引用符のない値。
    fn unquoted(&mut self, kind: Attribute) -> TextRange {
        let start = self.at;
        let is_end = |byte: u8| byte.is_ascii_whitespace() || byte == b'>';
        let holes = self.holes(kind, is_end, self.source.len());
        let range = TextRange::at(start, self.at - start);
        // `class={…}` は、式の中だけがクラス名。
        let is_expression = holes.first() == Some(&range);
        if !is_expression {
            self.value(range, holes, kind, Shape::Name, Escape::HtmlUnquoted);
        }
        range
    }

    fn value(
        &mut self,
        range: TextRange,
        mut holes: Vec<TextRange>,
        kind: Attribute,
        shape: Shape,
        escape: Escape,
    ) {
        match kind {
            Attribute::Class => {
                holes.retain(|hole| range.contains_range(*hole));
                self.add(range, holes, shape, escape);
            }
            Attribute::BoundClass => self.script(range, Part::Class),
            Attribute::Bound => self.script(range, Part::Code),
            Attribute::Other => {}
        }
    }

    fn add(&mut self, range: TextRange, holes: Vec<TextRange>, shape: Shape, escape: Escape) {
        self.found.push(ClassList {
            range,
            holes,
            shape,
            escape,
        });
    }

    /// 値の終わりまで進み、埋め込んだ式の範囲を返す。式の中のクラス名も加える。
    fn holes(&mut self, kind: Attribute, is_end: fn(u8) -> bool, limit: usize) -> Vec<TextRange> {
        let mut holes = Vec::new();
        let first = self.at;
        let is_class = kind == Attribute::Class;
        while self.at < limit && !is_end(self.bytes[self.at]) {
            let start = self.at;
            let mut lists = Vec::new();
            if let Some(island) = self.island() {
                if let Some(shown) = island.shown.filter(|_| is_class) {
                    lists = php::expression(self.source, shown);
                }
                self.at = island.end;
            } else if self.host == Host::Svelte && self.bytes[start] == b'{' {
                lists = self.braces(is_class);
            } else if self.host == Host::Php && self.bytes[start] == b'@' {
                let Some(directive) = self.islands.directive(self.source, start) else {
                    self.at += 1;
                    continue;
                };
                self.at = directive.end;
            } else {
                self.at += 1;
                continue;
            }
            let hole = TextRange::at(start, self.at - start);
            self.cut(&mut lists, first, hole, is_end);
            self.found.extend(lists);
            holes.push(hole);
        }
        holes
    }

    /// 式の中の `lists` から、前後の文字とつながって、1 つの名前の一部になるものを切る。
    fn cut(
        &self,
        lists: &mut Vec<ClassList>,
        first: usize,
        hole: TextRange,
        is_end: fn(u8) -> bool,
    ) {
        let (start, end) = (hole.start as usize, hole.end as usize);
        if start > first && !self.bytes[start - 1].is_ascii_whitespace() {
            cut(self.source, lists, 0, Edge::Start);
        }
        let next = self.bytes.get(end);
        if next.is_some_and(|next| !is_end(*next) && !next.is_ascii_whitespace()) {
            cut(self.source, lists, 0, Edge::End);
        }
    }

    /// 開くタグの後ろ。中が HTML でないものは、閉じるタグまで飛ばす。
    fn content(&mut self, name: &str, tag: &Tag) {
        let is_component = matches!(self.host, Host::Vue | Host::Svelte);
        if is_component && tag.closes_itself {
            return;
        }
        // Vue と Svelte の `<Title>` は、部品。
        let lowercase = name.to_ascii_lowercase();
        let name = if is_component { name } else { &lowercase };
        let is_top = self.host == Host::Vue && self.templates == 0;
        let is_raw = match name {
            "script" | "style" | "textarea" | "title" => true,
            "iframe" | "noembed" | "noframes" | "xmp" => !is_component,
            // Pug などは読まない。
            "template" if is_top => tag.language.is_some_and(|language| language != "html"),
            // `<i18n>` などの、Vue の独自のブロック。
            _ => is_top,
        };
        if !is_raw {
            if name == "template" {
                self.templates += 1;
            }
            return;
        }
        let start = self.at;
        let islands = (self.host == Host::Php).then_some(&mut self.islands);
        self.at = raw_end(self.source, start, name, islands);
        if name == "script" && is_script(tag) {
            let dialect = Dialect {
                // JavaScript には `<T>x` がないので、JSX があるものとして読める。
                has_jsx: !matches!(tag.language, Some("ts" | "typescript")),
                has_php: self.host == Host::Php,
                ..Dialect::SCRIPT
            };
            let source = &self.source[..self.at];
            script::scan(source, start, Part::Code, dialect, self.found);
        }
    }
}

/// `<script>` の中が JavaScript か TypeScript か。JSON やテンプレートも書ける。
fn is_script(tag: &Tag) -> bool {
    tag.kind.is_none_or(|kind| {
        let kind = kind.to_ascii_lowercase();
        let known = [
            "module",
            "javascript",
            "ecmascript",
            "typescript",
            "babel",
            "jsx",
        ];
        kind.is_empty() || known.iter().any(|known| kind.contains(known))
    })
}
