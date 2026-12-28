//! JavaScript と TypeScript の字句を読み、クラス名の書かれた文字列とテンプレートを見つける。
//!
//! 構文木は作らない。文字列・コメント・正規表現・JSX の文の中の記号に惑わされないために要ることだけを、
//! 前の字句と括弧の対応から決める。どの文字列がクラス名かは、[`Values`] が決める。戻って読み直すことはなく、
//! 時間は長さに比例する。書きかけで決めかねる所は、行の終わりなどで立て直す。
//!
//! Astro の本文も、式とタグが互いに入れ子になるので、JSX としてここで読む。

use std::collections::HashMap;
use std::mem;

use super::php::Islands;
use super::values::{Container, Edge, Function, Role, Values};
use super::{ClassList, Escape, Shape, markup};
use crate::text::TextRange;

/// ソースの書き方。
#[derive(Clone, Copy, Debug)]
pub struct Dialect {
    pub has_jsx: bool,
    pub is_astro: bool,
    /// PHP のファイルの中で、PHP のタグや `{{ }}` が混ざるか。
    pub has_php: bool,
    pub escape: Escape,
}

impl Dialect {
    pub const SCRIPT: Self = Self {
        has_jsx: false,
        is_astro: false,
        has_php: false,
        escape: Escape::Script,
    };
    pub const JSX: Self = Self {
        has_jsx: true,
        ..Self::SCRIPT
    };
}

/// 読むもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// 文の並び。
    Code,
    /// クラス名を値とする式。
    Class,
    /// `{…}`。閉じた所で終わる。
    Braces { is_class: bool },
    /// Astro の本文。
    Document,
}

pub struct Scanned {
    pub end: usize,
    /// `Braces` のクラス名。前後の文字とつながっているかを、呼び出し側で確かめる。
    pub rest: Vec<ClassList>,
}

/// `source` の `start` から後ろを読む。
pub fn scan(
    source: &str,
    start: usize,
    part: Part,
    dialect: Dialect,
    found: &mut Vec<ClassList>,
) -> Scanned {
    let mut scanner = Scanner {
        source,
        bytes: source.as_bytes(),
        start,
        at: start,
        dialect,
        frames: Vec::new(),
        values: Values::new(source, found),
        last: Last::Nothing,
        function: None,
        not_regex_until: 0,
        regex_failures: 0,
        type_failures: 0,
        closing: None,
        islands: Islands::default(),
        missing_quotes: markup::Quotes::default(),
    };
    scanner.begin(part);
    while scanner.at < scanner.bytes.len() {
        match scanner.frames.last() {
            Some((Frame::Template { .. }, _)) => scanner.template(),
            Some((Frame::Tag(_), _)) => scanner.tag(),
            Some((Frame::Element(_) | Frame::Document, _)) => scanner.children(),
            Some((Frame::Value, _)) => {
                scanner.pop();
            }
            Some(_) => scanner.code(),
            None => break,
        }
    }
    scanner.finish();
    Scanned {
        end: scanner.at,
        rest: scanner.values.into_rest(),
    }
}

/// 対になる括弧をたどる深さの上限。書きかけのコードを立て直すためのもので、正しいコードには関わらない。
const LOOK_BACK: usize = 64;

/// 型引数の長さの上限。`a < b` を型引数と疑って、先まで読み続けない。
const TYPE_ARGUMENTS: usize = 1024;

/// 型引数に見えなかった `<` の数の上限。これを超えるのは、`<a<a<a` のような壊れたものだけ。
const MAX_TYPE_FAILURES: usize = 256;

/// 正規表現に見えて、閉じていなかった `/` の数の上限。超えたら、同じ行を何度も探さない。
const MAX_REGEX_FAILURES: usize = 32;

/// 開いている括弧など。
enum Frame {
    /// 文の並び。
    Code,
    /// 値の 1 つだけ。
    Value,
    /// `is_condition` は、`if (…)` のように、閉じた後に文が続くもの。
    Paren {
        is_condition: bool,
        is_function: bool,
    },
    Bracket,
    /// `is_block` でないものは、オブジェクト。
    Brace {
        is_block: bool,
    },
    Template {
        start: usize,
        /// クラス名なら、これまでの `${…}`。
        holes: Option<Vec<TextRange>>,
    },
    /// `${`。値は始まり。
    Hole(usize),
    /// JSX の開くタグ。値は名前。`<>` なら空。
    Tag(TextRange),
    /// JSX の、開くタグと閉じるタグの間。
    Element(TextRange),
    /// Astro の本文。
    Document,
    /// JSX などの中の `{…}`。
    Container,
}

/// 前の字句。次の `/` が正規表現か割り算か、`<` がタグか比較か、`{` が文の並びかオブジェクトかを決める。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    /// 文の始まり。
    Nothing,
    /// 値の終わり。
    Operand,
    /// 値の前に書くもの。
    Operator,
    /// `=>`・`else`・`do`。
    BeforeBlock,
    /// `.`。次の単語は、キーワードでない。
    Dot,
    /// `if`・`for`・`while`・`with`。
    Condition,
    /// `function`。次の単語は、宣言する名前。
    Function,
}

struct Scanner<'a, 'f> {
    source: &'a str,
    bytes: &'a [u8],
    start: usize,
    at: usize,
    dialect: Dialect,
    /// `true` は、`values` にも開いた囲みがあるもの。
    frames: Vec<(Frame, bool)>,
    values: Values<'a, 'f>,
    last: Last,
    /// 前の単語が、引数にクラス名を書く関数の名前なら、それ。
    function: Option<Function>,
    /// この位置まで、閉じる `/` がないと分かっている。
    not_regex_until: usize,
    regex_failures: usize,
    type_failures: usize,
    /// 閉じるタグの名前と、その最後の位置。要るときに作る。
    closing: Option<HashMap<&'a str, usize>>,
    islands: Islands,
    missing_quotes: markup::Quotes,
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || !byte.is_ascii()
}

/// JSX の名前に使える文字。
fn is_tag_name(byte: u8) -> bool {
    is_word(byte) || matches!(byte, b'.' | b':' | b'-')
}

/// 呼び出しても、クラス名の並びのままのメソッド。
fn keeps_classes(method: &str) -> bool {
    matches!(
        method,
        "trim" | "trimStart" | "trimEnd" | "join" | "filter" | "flat" | "split" | "concat"
    )
}

/// 文の始まりにしか書かないキーワード。
fn starts_statement(word: &str) -> bool {
    matches!(
        word,
        "const" | "var" | "return" | "export" | "if" | "for" | "while" | "switch" | "throw" | "try"
    )
}

impl<'a, 'f> Scanner<'a, 'f> {
    fn begin(&mut self, part: Part) {
        let (frame, has_values) = match part {
            Part::Code => (Frame::Code, false),
            Part::Class => (Frame::Code, self.values.open(Container::Root, Role::Class)),
            Part::Braces { is_class } => (
                Frame::Container,
                is_class && self.values.open(Container::Hole, Role::Class),
            ),
            Part::Document => (Frame::Document, false),
        };
        self.frames.push((frame, has_values));
        match part {
            Part::Code if self.rest().starts_with(b"#!") => self.skip_line(),
            Part::Class => self.last = Last::Operator,
            Part::Braces { .. } => {
                self.operator(1);
                // Svelte の `{#if`・`{:else`・`{/if}`・`{@html`。
                if matches!(self.peek(0), Some(b'#' | b':' | b'/' | b'@'))
                    && self.peek(1).is_some_and(|next| next.is_ascii_alphabetic())
                {
                    self.at += 1;
                    self.skip_while(is_word);
                }
            }
            _ => {}
        }
    }

    /// 閉じていないものを、分かる所まで読んだとみなす。
    fn finish(&mut self) {
        while let Some((frame, _)) = self.frames.last_mut() {
            if let Frame::Template { start, holes } = frame {
                let (start, holes) = (*start, holes.take());
                self.frames.pop();
                if let Some(mut holes) = holes {
                    // どこまで書くつもりかは分からないので、初めの行だけを読む。
                    let range = TextRange::new(
                        u32::try_from(start).unwrap_or(u32::MAX),
                        u32::try_from(self.bytes.len()).unwrap_or(u32::MAX),
                    );
                    let end = markup::line_end(self.source, range, &holes);
                    let range = unclosed(self.source, TextRange::new(range.start, end));
                    holes.retain(|hole| range.contains_range(*hole));
                    self.add(range, holes);
                }
            } else {
                self.pop();
            }
        }
    }

    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }

    fn peek(&self, ahead: usize) -> Option<u8> {
        self.bytes.get(self.at + ahead).copied()
    }

    /// 終わりを越えない。
    fn skip(&mut self, count: usize) {
        self.at = (self.at + count).min(self.bytes.len());
    }

    fn skip_while(&mut self, matches: impl Fn(u8) -> bool) {
        while self.peek(0).is_some_and(&matches) {
            self.at += 1;
        }
    }

    fn skip_line(&mut self) {
        self.skip_while(|byte| byte != b'\n' && byte != b'\r');
    }

    fn word(&mut self, matches: impl Fn(u8) -> bool) -> TextRange {
        let start = self.at;
        self.skip_while(matches);
        TextRange::at(start, self.at - start)
    }

    /// 空白かコメントなら読み飛ばす。
    fn trivia(&mut self) -> bool {
        match self.rest() {
            [byte, ..] if byte.is_ascii_whitespace() => {
                self.skip_while(|byte| byte.is_ascii_whitespace());
            }
            [b'/', b'/', ..] => self.skip_line(),
            [b'/', b'*', ..] => {
                self.at += 2;
                while !self.rest().is_empty() && !self.rest().starts_with(b"*/") {
                    self.at += 1;
                }
                self.skip(2);
            }
            _ => return false,
        }
        true
    }

    /// 空白とコメントの後の文字。
    fn next_character(&mut self) -> Option<u8> {
        let before = self.at;
        while self.trivia() {}
        let next = self.peek(0);
        self.at = before;
        next
    }

    // 囲み。

    /// 今の囲みの中を読む意味があるなら、`values`。
    fn values(&mut self) -> Option<&mut Values<'a, 'f>> {
        let has_values = self
            .frames
            .last()
            .is_some_and(|(_, has_values)| *has_values);
        has_values.then_some(&mut self.values)
    }

    fn with(&mut self, act: impl FnOnce(&mut Values<'a, 'f>)) {
        if let Some(values) = self.values() {
            act(values);
        }
    }

    fn is_key(&mut self) -> bool {
        self.values().is_some_and(|values| values.is_key())
    }

    fn pop(&mut self) -> Option<Frame> {
        let (frame, has_values) = self.frames.pop()?;
        if has_values {
            self.values.close();
        }
        Some(frame)
    }

    /// 文の区切りが、クラス名を書く括弧の中にあれば、閉じ忘れとみなして、外に出る。
    fn abandon(&mut self) {
        let inner = self.frames.iter().rev().take(LOOK_BACK);
        let mut count = 0;
        for (depth, (frame, has_values)) in inner.enumerate() {
            match frame {
                Frame::Paren {
                    is_condition: false,
                    ..
                }
                | Frame::Bracket
                | Frame::Brace { is_block: false } => {
                    if *has_values {
                        count = depth + 1;
                    }
                }
                _ => break,
            }
        }
        for _ in 0..count {
            self.pop();
        }
    }

    // 式と文。

    fn code(&mut self) {
        if self.trivia() {
            return;
        }
        let function = self.function.take();
        let Some(byte) = self.peek(0) else {
            return;
        };
        if self.dialect.has_php
            && matches!(byte, b'<' | b'{')
            && let Some(island) = self.islands.at(self.source, self.at)
        {
            self.at = island.end;
            return self.operand();
        }
        let next = self.peek(1);
        let is_operand = self.last == Last::Operand;
        match byte {
            b'0'..=b'9' => self.number(),
            _ if is_word(byte) => self.name(),
            b'"' | b'\'' => self.string(byte),
            b'`' => self.open_template(),
            b'/' => self.slash(),
            b'<' => self.less_than(function),
            b'.' if self.rest().starts_with(b"...") => {
                if self.is_key() {
                    self.values.spread();
                }
                self.operator(3);
            }
            b'.' if next.is_some_and(|next| next.is_ascii_digit()) => self.number(),
            b'.' => {
                self.at += 1;
                self.last = Last::Dot;
            }
            b'(' => self.open_paren(function),
            b'[' => self.open_bracket(),
            b'{' => self.open_brace(),
            b')' | b']' | b'}' => self.close(byte),
            b';' => {
                self.abandon();
                self.at += 1;
                self.last = Last::Nothing;
            }
            b',' => {
                self.with(Values::comma);
                self.operator(1);
            }
            b':' => {
                self.with(Values::colon);
                self.operator(1);
            }
            b'?' if next == Some(b'.') && !self.peek(2).is_some_and(|b| b.is_ascii_digit()) => {
                self.at += 2;
                self.last = Last::Dot;
            }
            b'?' if next == Some(b'?') => {
                self.with(Values::or);
                self.operator(2);
            }
            b'?' => {
                let is_optional = matches!(next, Some(b':' | b',' | b')'));
                self.with(|values| values.question(is_optional));
                self.operator(1);
            }
            b'|' if next == Some(b'|') => {
                self.with(Values::or);
                self.operator(2);
            }
            b'&' if next == Some(b'&') => {
                self.with(Values::and);
                self.operator(2);
            }
            // `a++ / b` と `++a` のどちらでも、前と変わらない。
            b'+' | b'-' if next == Some(byte) => {
                self.with(|values| values.operator(byte));
                self.at += 2;
            }
            b'+' if is_operand && next != Some(b'=') => {
                self.with(Values::plus);
                self.operator(1);
            }
            // `a!` は、値の終わりのまま。
            b'!' if is_operand && next != Some(b'=') => self.at += 1,
            b'=' if next == Some(b'>') => {
                self.with(Values::arrow);
                self.at += 2;
                self.last = Last::BeforeBlock;
            }
            _ => {
                self.with(|values| values.operator(byte));
                self.operator(1);
            }
        }
    }

    fn operator(&mut self, length: usize) {
        self.skip(length);
        self.last = Last::Operator;
    }

    /// クラス名でない項を読んだ。
    fn operand(&mut self) {
        self.last = Last::Operand;
        self.with(Values::operand);
    }

    /// 次に、値を書く所か。
    fn expects_operand(&self) -> bool {
        !matches!(
            self.last,
            Last::Operand | Last::Dot | Last::Condition | Last::Function
        )
    }

    fn list(&self, range: TextRange, holes: Vec<TextRange>, shape: Shape) -> ClassList {
        ClassList {
            range,
            holes,
            shape,
            escape: self.dialect.escape,
        }
    }

    fn add(&mut self, range: TextRange, holes: Vec<TextRange>) {
        let list = self.list(range, holes, Shape::List);
        self.with(|values| values.text(list));
    }

    fn number(&mut self) {
        self.skip_while(|byte| is_word(byte) || byte == b'.');
        if self.is_key() {
            self.values.key(None, "");
            self.last = Last::Operand;
        } else {
            self.operand();
        }
    }

    fn name(&mut self) {
        let range = self.word(is_word);
        let word = range.of(self.source);
        let last = mem::replace(&mut self.last, Last::Operand);
        if last == Last::Dot {
            let keeps = keeps_classes(word) && (word != "join" || self.joins_with_space());
            return self.with(|values| values.member(keeps));
        }
        let mut is_key = self.is_key();
        if starts_statement(word)
            && (!is_key || !matches!(self.next_character(), Some(b':' | b',' | b'}' | b'(')))
            && !self.values().is_some_and(|values| values.is_type())
        {
            self.abandon();
            is_key = false;
        }
        if is_key {
            let list = self.list(range, Vec::new(), Shape::Name);
            return self.values.key(Some(list), word);
        }
        if last == Last::Operand && matches!(word, "as" | "satisfies") {
            return self.with(Values::typed);
        }
        self.last = match word {
            "if" | "for" | "while" | "with" => Last::Condition,
            // `for await (…)`。
            "await" if last == Last::Condition => Last::Condition,
            "else" | "do" => Last::BeforeBlock,
            "function" => Last::Function,
            "await" | "case" | "default" | "delete" | "extends" | "in" | "instanceof" | "new"
            | "return" | "throw" | "typeof" | "void" | "yield" => Last::Operator,
            // `of` という名前の関数もある。
            "of" if last == Last::Operand => Last::Operator,
            _ => Last::Operand,
        };
        if self.last == Last::Operator {
            self.with(|values| values.operator(b'='));
        } else {
            self.with(Values::operand);
        }
        if last != Last::Function {
            self.function = Function::of(word);
        }
    }

    /// `join` の後ろの引数が、空白だけの文字列か。
    fn joins_with_space(&self) -> bool {
        let is_space = |byte: &&u8| byte.is_ascii_whitespace();
        let mut rest = self.rest().iter().skip_while(is_space);
        if rest.next() != Some(&b'(') {
            return false;
        }
        let mut rest = rest.skip_while(is_space);
        let quote = rest.next();
        let Some(b' ') = quote
            .filter(|quote| matches!(quote, b'"' | b'\'' | b'`'))
            .and_then(|_| rest.next())
        else {
            return false;
        };
        rest.find(|byte| !is_space(byte)) == quote
    }

    /// 閉じていない文字列は、行の終わりまで。
    fn string(&mut self, quote: u8) {
        self.at += 1;
        let start = self.at;
        self.last = Last::Operand;
        let mut holes = Vec::new();
        let mut is_closed = true;
        let range = loop {
            match self.peek(0) {
                Some(b'\\') => {
                    // `\` と改行で、次の行に続けられる。
                    let is_crlf = self.rest()[1..].starts_with(b"\r\n");
                    self.skip(if is_crlf { 3 } else { 2 });
                }
                None | Some(b'\n' | b'\r') => {
                    is_closed = false;
                    let range = TextRange::at(start, self.at - start);
                    break unclosed(self.source, range);
                }
                Some(byte) if byte == quote => {
                    self.at += 1;
                    break TextRange::at(start, self.at - 1 - start);
                }
                Some(b'<' | b'{') if self.dialect.has_php => {
                    match self.islands.at(self.source, self.at) {
                        Some(island) => {
                            holes.push(TextRange::at(self.at, island.end - self.at));
                            self.at = island.end;
                        }
                        None => self.at += 1,
                    }
                }
                Some(_) => self.at += 1,
            }
        };
        if self.is_key() {
            let list = self.list(range, holes, Shape::List);
            self.values.key(Some(list), range.of(self.source));
        } else {
            self.add(range, holes);
            if !is_closed && self.values().is_some() {
                self.values.seal();
                // 後ろに残った `)}>` は、式の終わりとして読む。
                self.at = range.end as usize;
            }
        }
    }

    fn slash(&mut self) {
        if !self.expects_operand() || self.at < self.not_regex_until {
            self.with(|values| values.operator(b'/'));
            return self.operator(1);
        }
        let start = self.at;
        self.at += 1;
        let mut is_class = false;
        loop {
            match self.peek(0) {
                None | Some(b'\n' | b'\r') => {
                    // 正規表現でない。`[` の中のまま終わったときは、後ろに本物の正規表現があるかも
                    // しれないので、失敗が重なるまでは、次の `/` でも探す。
                    self.regex_failures += 1;
                    if !is_class || self.regex_failures > MAX_REGEX_FAILURES {
                        self.not_regex_until = self.at;
                    }
                    self.at = start;
                    return self.operator(1);
                }
                Some(b'\\') if !matches!(self.peek(1), Some(b'\n' | b'\r')) => self.skip(2),
                Some(byte) => {
                    self.at += 1;
                    match byte {
                        b'[' => is_class = true,
                        b']' => is_class = false,
                        b'/' if !is_class => break,
                        _ => {}
                    }
                }
            }
        }
        self.skip_while(is_word);
        self.operand();
    }

    // 括弧。

    /// 括弧の前の字句が、呼び出すものか、中を指すものか。
    fn follows_operand(&self) -> bool {
        matches!(self.last, Last::Operand | Last::Dot | Last::Function)
    }

    fn open_paren(&mut self, function: Option<Function>) {
        let is_condition = self.last == Last::Condition;
        let is_call = self.follows_operand();
        let is_key = self.is_key();
        let has_values = match (function, self.values()) {
            (_, Some(values)) if is_key => {
                values.method();
                false
            }
            (Some(function), values) => {
                if let Some(values) = values {
                    values.call();
                }
                self.values.open(Container::Arguments(function), Role::None)
            }
            (None, Some(values)) if is_call => {
                values.call();
                false
            }
            (None, Some(values)) => {
                let role = values.role();
                values.open(Container::Group, role)
            }
            (None, None) => false,
        };
        let frame = Frame::Paren {
            is_condition,
            is_function: function.is_some(),
        };
        self.frames.push((frame, has_values));
        self.operator(1);
    }

    fn open_bracket(&mut self) {
        let is_index = self.follows_operand();
        let is_key = self.is_key();
        let has_values = self.values().is_some_and(|values| {
            if is_key {
                let role = values.computed_key();
                values.open(Container::Hole, role)
            } else if is_index {
                values.index();
                false
            } else {
                let role = values.role().element();
                values.open(Container::Array, role)
            }
        });
        self.frames.push((Frame::Bracket, has_values));
        self.operator(1);
    }

    fn open_brace(&mut self) {
        let is_block = !matches!(self.last, Last::Operator | Last::Dot);
        let is_key = self.is_key();
        let has_values = !is_key
            && self.values().is_some_and(|values| {
                let role = values.role();
                values.operand();
                !is_block && values.open(Container::Object, role)
            });
        self.frames.push((Frame::Brace { is_block }, has_values));
        self.operator(1);
        if is_block {
            self.last = Last::Nothing;
        }
    }

    /// `)`・`]`・`}`。
    fn close(&mut self, byte: u8) {
        self.at += 1;
        let is_pair = |frame: &Frame| match frame {
            Frame::Paren { .. } => byte == b')',
            Frame::Bracket => byte == b']',
            Frame::Brace { .. } | Frame::Hole(_) | Frame::Container => byte == b'}',
            _ => false,
        };
        // `( }` のような書きかけでは、間の括弧を閉じたものとみなす。`)` は、`{` を越えて閉じない。
        let mut inner = self.frames.iter().enumerate().rev().take(LOOK_BACK);
        let open = inner.find(|(_, (frame, _))| {
            is_pair(frame) || !matches!(frame, Frame::Paren { .. } | Frame::Bracket)
        });
        self.last = Last::Operand;
        let Some((open, _)) = open.filter(|(_, (frame, _))| is_pair(frame)) else {
            return;
        };
        while self.frames.len() > open + 1 {
            self.pop();
        }
        let is_followed_by_brace = byte == b')' && self.next_character() == Some(b'{');
        match self.frames.last() {
            Some((Frame::Hole(start), has_values)) => {
                let (start, has_values) = (*start, *has_values);
                return self.close_hole(start, has_values);
            }
            // `cn(…) {…}` は、メソッドの宣言。
            Some((
                Frame::Paren {
                    is_function: true, ..
                },
                true,
            )) if is_followed_by_brace => self.values.discard(),
            _ => {}
        }
        if let Some(
            Frame::Paren {
                is_condition: true, ..
            }
            | Frame::Brace { is_block: true },
        ) = self.pop()
        {
            self.last = Last::Nothing;
        }
    }

    // テンプレート。

    fn open_template(&mut self) {
        // `` tag`…` `` の中身は、関数しだい。
        let is_tagged = self.follows_operand();
        if is_tagged {
            self.with(Values::call);
        }
        let is_class = !is_tagged && self.values().is_some_and(|values| values.takes_text());
        self.at += 1;
        // 中の式の囲みは、外側の式の囲みのすぐ内側になる。
        let frame = Frame::Template {
            start: self.at,
            holes: is_class.then(Vec::new),
        };
        self.frames.push((frame, false));
    }

    fn template(&mut self) {
        self.skip_while(|byte| !matches!(byte, b'\\' | b'`' | b'$'));
        match self.peek(0) {
            Some(b'\\') => self.skip(2),
            Some(b'$') if self.peek(1) == Some(b'{') => {
                let is_class = matches!(
                    self.frames.last(),
                    Some((Frame::Template { holes: Some(_), .. }, _))
                );
                let has_values = is_class && self.values.open(Container::Hole, Role::Class);
                self.frames.push((Frame::Hole(self.at), has_values));
                self.function = None;
                self.operator(2);
            }
            Some(b'`') => {
                let end = self.at;
                self.at += 1;
                self.last = Last::Operand;
                if let Some((Frame::Template { start, holes }, _)) = self.frames.pop() {
                    match holes {
                        Some(holes) => self.add(TextRange::at(start, end - start), holes),
                        None => self.with(Values::operand),
                    }
                }
            }
            _ => self.skip(1),
        }
    }

    /// `${…}` の `}` の後ろ。
    fn close_hole(&mut self, start: usize, has_values: bool) {
        self.frames.pop();
        if has_values {
            let first = self.values.close();
            if is_joined(start.checked_sub(1).map(|at| self.bytes[at]), b'`') {
                self.values.cut(first, Edge::Start);
            }
            if is_joined(self.peek(0), b'`') {
                self.values.cut(first, Edge::End);
            }
        }
        if let Some((
            Frame::Template {
                holes: Some(holes), ..
            },
            _,
        )) = self.frames.last_mut()
        {
            holes.push(TextRange::at(start, self.at - start));
        }
    }

    // 型引数と JSX。

    fn less_than(&mut self, function: Option<Function>) {
        let is_type = self.values().is_some_and(|values| values.is_type());
        if (function.is_some() || is_type)
            && let Some(end) = self.type_arguments()
        {
            let start = mem::replace(&mut self.at, end);
            if is_type || self.next_character() == Some(b'(') {
                self.function = function;
                return;
            }
            self.at = start;
        }
        // `1<<g` の 2 つ目は、タグではない。
        let is_shift = self.peek(1) == Some(b'<');
        let has_jsx = self.dialect.has_jsx && !is_shift;
        if !(has_jsx && self.expects_operand() && self.open_tag()) {
            self.with(|values| values.operator(b'<'));
            self.operator(if is_shift { 2 } else { 1 });
        }
    }

    /// `<` から、対になる `>` の後ろまで。型引数に見えなければ `None`。
    fn type_arguments(&mut self) -> Option<usize> {
        if self.type_failures >= MAX_TYPE_FAILURES {
            return None;
        }
        let rest = self.rest();
        let length = type_arguments(&rest[..rest.len().min(TYPE_ARGUMENTS)]);
        self.type_failures += usize::from(length.is_none());
        length.map(|length| self.at + length)
    }

    /// `<` が JSX のタグなら、名前まで読む。違えば、何も進めない。
    fn open_tag(&mut self) -> bool {
        let start = self.at;
        self.at += 1;
        let name = self.word(is_tag_name);
        if !name.is_empty() || self.peek(0) != Some(b'>') {
            let text = name.of(self.source);
            let next = self.next_character();
            let after = self.source.get(self.at..).unwrap_or_default();
            // `<T,>(x: T)`・`<T extends A>(…)`・`<const T>(…)` は、型引数の宣言。
            let is_type = matches!(next, Some(b',' | b'='))
                || text == "const"
                || after.trim_start().starts_with("extends ");
            if is_type || text.bytes().next().is_none_or(|byte| byte.is_ascii_digit()) {
                self.at = start;
                return false;
            }
        }
        self.with(Values::operand);
        self.frames.push((Frame::Tag(name), false));
        true
    }

    /// 開くタグの、名前の後ろ。属性に見えないものがあれば、タグではなかったとみなして、そこから式として読む。
    fn tag(&mut self) {
        if self.trivia() {
            return;
        }
        let Some(&(Frame::Tag(name), _)) = self.frames.last() else {
            return;
        };
        match self.rest() {
            [b'/', b'>', ..] => {
                self.at += 2;
                self.frames.pop();
                self.last = Last::Operand;
            }
            [b'>', ..] => {
                self.at += 1;
                self.frames.pop();
                self.last = Last::Operator;
                if self.dialect.is_astro && self.raw(name.of(self.source)) {
                    self.last = Last::Operand;
                } else if self.is_closed_later(name) {
                    // 閉じるタグがなければ、`<T>(x: T) => T` のような型か、書きかけ。
                    self.frames.push((Frame::Element(name), false));
                }
            }
            [b'{', ..] => {
                self.frames.push((Frame::Container, false));
                self.operator(1);
            }
            // `<Select<Item> …>`。
            [b'<', ..] => match self.type_arguments() {
                Some(end) => self.at = end,
                None => self.leave_tag(),
            },
            [byte, ..] if self.is_attribute_name(*byte) => self.attribute(),
            _ => self.leave_tag(),
        }
    }

    fn is_attribute_name(&self, byte: u8) -> bool {
        // Astro では、`@click` なども書ける。
        is_tag_name(byte)
            || self.dialect.is_astro
                && !byte.is_ascii_whitespace()
                && !matches!(byte, b'>' | b'/' | b'=' | b'{' | b'"' | b'\'' | b'`' | b'<')
    }

    fn attribute(&mut self) {
        let start = self.at;
        while self
            .peek(0)
            .is_some_and(|byte| self.is_attribute_name(byte))
        {
            self.at += 1;
        }
        let name = &self.source[start..self.at];
        let is_class = matches!(name, "class" | "className" | "class:list");
        while self.trivia() {}
        if self.peek(0) != Some(b'=') {
            return;
        }
        self.at += 1;
        while self.trivia() {}
        let Some(byte) = self.peek(0) else {
            return;
        };
        match byte {
            b'"' | b'\'' => {
                // エスケープはなく、複数の行に書ける。
                let value = markup::quoted(self.source, self.at, &mut self.missing_quotes);
                self.at = value.next;
                if is_class {
                    self.values.found.push(ClassList {
                        range: value.range,
                        holes: Vec::new(),
                        shape: Shape::List,
                        escape: Escape::Html,
                    });
                }
            }
            b'{' => {
                let has_values = is_class && self.values.open(Container::Root, Role::Class);
                self.frames.push((Frame::Container, has_values));
                self.operator(1);
            }
            b'`' if self.dialect.is_astro => {
                let has_values = is_class && self.values.open(Container::Root, Role::Class);
                self.frames.push((Frame::Value, has_values));
                self.last = Last::Operator;
                self.open_template();
            }
            b'<' if !self.dialect.is_astro => {
                if !self.open_tag() {
                    self.leave_tag();
                }
            }
            _ if self.dialect.is_astro => {
                let range = self.word(|byte| !byte.is_ascii_whitespace() && byte != b'>');
                if is_class {
                    self.values.found.push(ClassList {
                        range,
                        holes: Vec::new(),
                        shape: Shape::Name,
                        escape: Escape::HtmlUnquoted,
                    });
                }
            }
            _ => {}
        }
    }

    fn leave_tag(&mut self) {
        self.frames.pop();
        self.last = Last::Operator;
    }

    /// Astro の、中が HTML でないタグ。`<script>` は、中を読む。
    fn raw(&mut self, name: &str) -> bool {
        if !matches!(name, "script" | "style" | "textarea" | "title") {
            return false;
        }
        let start = self.at;
        self.at = markup::raw_end(self.source, start, name, None);
        if name == "script" {
            // Astro の `<script>` は、JSX のない TypeScript。
            let source = &self.source[..self.at];
            scan(
                source,
                start,
                Part::Code,
                Dialect::SCRIPT,
                self.values.found,
            );
        }
        true
    }

    fn is_closed_later(&mut self, name: TextRange) -> bool {
        let source = self.source;
        let closing = self.closing.get_or_insert_with(|| {
            let start = self.start;
            let tags = source[start..].match_indices("</");
            let tags = tags.map(|(at, _)| start + at);
            // 同じ名前なら、後のものが残る。
            tags.map(|at| (closing_name(&source[at + 2..]), at))
                .collect()
        });
        let last = closing.get(name.of(source));
        last.is_some_and(|last| *last >= self.at)
    }

    /// JSX の文。引用符や `//` に意味はない。
    fn children(&mut self) {
        self.skip_while(|byte| byte != b'<' && byte != b'{');
        match self.rest() {
            [b'{', ..] => {
                self.frames.push((Frame::Container, false));
                self.operator(1);
            }
            [b'<', b'/', ..] => {
                self.at += 2;
                let name = closing_name(&self.source[self.at..]);
                self.skip_while(|byte| byte != b'>');
                self.skip(1);
                let source = self.source;
                let inner = self.frames.iter().enumerate().rev().take(LOOK_BACK);
                let mut elements = inner.map_while(|(at, (frame, _))| match frame {
                    Frame::Element(name) => Some((at, name.of(source))),
                    _ => None,
                });
                // 閉じていない内側の要素は、一緒に閉じたものとみなす。
                if let Some((open, _)) = elements.find(|(_, open)| *open == name) {
                    self.frames.truncate(open);
                    self.last = Last::Operand;
                }
            }
            [b'<', b'!', ..] if self.dialect.is_astro => {
                self.at = markup::declaration_end(self.source, self.at);
            }
            [b'<', ..] if !self.open_tag() => self.at += 1,
            _ => {}
        }
    }
}

/// `rest` の初めの `<` から、対になる `>` の後ろまでの長さ。
fn type_arguments(rest: &[u8]) -> Option<usize> {
    let mut depth = 0_usize;
    let mut at = 0;
    while let Some(byte) = rest.get(at) {
        match byte {
            b'<' | b'(' | b'[' | b'{' => depth += 1,
            b'=' if rest.get(at + 1) == Some(&b'>') => at += 1,
            b'>' | b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return (*byte == b'>').then_some(at + 1);
                }
            }
            b'"' | b'\'' => {
                let inner = rest[at + 1..].iter();
                at += 1 + inner.take_while(|inner| *inner != byte).count();
            }
            b';' if depth == 1 => return None,
            b'`' => return None,
            _ => {}
        }
        at += 1;
    }
    None
}

/// `</` の後ろの名前。`</>` なら空。
fn closing_name(after: &str) -> &str {
    let after = after.trim_start();
    let end = after.bytes().position(|byte| !is_tag_name(byte));
    &after[..end.unwrap_or(after.len())]
}

/// 式の隣の文字が、空白でも囲みの `quote` でもないか。式の値が、1 つの名前の一部になる。
fn is_joined(byte: Option<u8>, quote: u8) -> bool {
    byte.is_some_and(|byte| byte != quote && !byte.is_ascii_whitespace())
}

/// 閉じていない文字列の `range` から、後ろに残った `)}>` などを除く。文字列の中の括弧と対になるものは残す。
fn unclosed(source: &str, range: TextRange) -> TextRange {
    let text = range.of(source);
    let trailing = |byte: &u8| matches!(byte, b')' | b']' | b'}' | b'>' | b';' | b',');
    let start = text.len() - text.bytes().rev().take_while(trailing).count();
    let mut open: Vec<u8> = Vec::new();
    for byte in text[..start].bytes() {
        match byte {
            b'(' => open.push(b')'),
            b'[' => open.push(b']'),
            b'{' => open.push(b'}'),
            _ => {
                open.pop_if(|open| *open == byte);
            }
        }
    }
    let kept = text[start..].bytes().take_while(|byte| match byte {
        b'>' | b';' | b',' => !open.is_empty(),
        _ => open.pop_if(|open| open == byte).is_some(),
    });
    TextRange::at(range.start as usize, start + kept.count())
}
