//! スタイルシートの規則と文の読み取り。
//!
//! 変数・関数・mixin は計算しない。次のものは、書かれた所だけでは決まらないので、名前を出さない。
//!
//! - 式を含む名前（`.a-#{$n}`・`.a-@{n}`）と、それを親にする `&-b`
//! - mixin・関数・`@utility`・Less の変数に入れた規則の、いちばん外側の `&-b`。親は、呼ぶ側で決まる
//! - クラスの規則を Less の mixin として呼んだとき（`.a();`）に、呼んだ側にできる `&-b`
//!
//! CSS の `&-b` は、クラスの名前を延ばさない（仕様では、`-b` という要素の名前）ので、展開しない。
//!
//! `@include x { … }` と `.x({ … });` の中の `&` は、外側の `&` と同じとみなす。メディアの条件で囲むだけの
//! mixin がほとんどで、中身を読まずに見分ける手がかりがない。

use std::ops::Range;

use super::lexer::{Lexer, is_name};
use super::{Applied, Class, Import, Sheet};
use crate::language::Syntax;
use crate::text::TextRange;

/// `&` の表す親の、1 つの規則での数の上限。超えたものは展開しない。
const MAX_PARENTS: usize = 128;
/// 展開した名前の、バイトでの長さの上限。
const MAX_EXPANDED_NAME: usize = 256;
/// クラスの、ファイル全体での数の上限。書かれた長さの、何倍ものメモリを使う。
const MAX_CLASSES: usize = 1 << 18;
/// 親を写すか展開する回数の、ファイル全体での上限。
const MAX_EXPANSIONS: usize = 1 << 18;

pub fn read(source: &str, syntax: Syntax) -> (Sheet, Vec<Applied>) {
    let mut reader = Reader {
        lexer: Lexer { source, syntax },
        at: 0,
        sheet: Sheet::default(),
        applied: Vec::new(),
        blocks: Vec::new(),
        parents: Vec::new(),
        depth: 0,
        expansions: 0,
    };
    reader.run();
    (reader.sheet, reader.applied)
}

struct Reader<'a> {
    lexer: Lexer<'a>,
    at: usize,
    sheet: Sheet,
    applied: Vec<Applied>,
    /// 開いている `{`。
    blocks: Vec<Open>,
    /// 開いているブロックの `&` の表すクラスの、`sheet.classes` での番号。それぞれの最後のクラスだけを
    /// 持つ。`&-b` で変わるのは、そこだけ。
    parents: Vec<u32>,
    /// Less の、閉じていない `(` の数。引数の `;` は、文を区切らない。
    depth: usize,
    expansions: usize,
}

/// 開いているブロック。
struct Open {
    /// 中を読まないか。`@keyframes` と、カスタムプロパティの値。
    is_opaque: bool,
    /// 宣言したクラスの、`sheet.classes` での範囲。
    classes: Range<usize>,
    /// `&` の表すものの、`parents` での範囲。
    parents: Range<usize>,
    /// 開く前の `parents` の長さと `depth`。
    before: (usize, usize),
}

/// 1 つのセレクターの最後の、`&` に続けて書いたときに名前が延びるもの。
enum Tail {
    /// `sheet.classes` での範囲。クラスで終わらなければ空。
    Classes(Range<usize>),
    /// 外側の `&` と同じ。
    Parents,
}

/// ブロックの中の `&`。
enum Scope {
    Opaque,
    /// 外側と同じ。
    Same,
    /// 分からない。
    Unknown,
    /// セレクターの表すもの。
    Selector,
}

impl Reader<'_> {
    fn run(&mut self) {
        let source = self.lexer.source;
        let is_less = self.lexer.syntax == Syntax::Less;
        self.at = if source.starts_with('\u{feff}') { 3 } else { 0 };
        let mut start = self.at;
        // Less の、引数を区切っているとみなした最後の `;` の後ろ。
        let mut separated = start;
        // `\#` の後ろの `{` は、式の始まりではない。
        let mut escaped = 0;
        while let Some(byte) = self.lexer.byte(self.at) {
            match byte {
                b'{' => {
                    let mark = self.at.checked_sub(1).filter(|mark| *mark >= escaped);
                    let hole = mark.and_then(|mark| self.lexer.hole(mark));
                    if let Some(end) = hole.filter(|end| *end > self.at) {
                        self.at = end;
                        continue;
                    }
                    let before = source[start..self.at].trim_ascii_end();
                    if self.depth == 0 {
                        self.open(start, false);
                    } else if before.ends_with(['(', ',', ';', ':']) {
                        self.open(start, true);
                    } else {
                        // `(` の閉じ忘れ。
                        self.depth = 0;
                        self.open(start.max(separated), false);
                    }
                    self.at += 1;
                    start = self.at;
                }
                b'}' => {
                    self.statement(start);
                    self.at += 1;
                    self.close();
                    start = self.at;
                }
                b';' if self.depth > 0 => {
                    self.at += 1;
                    separated = self.at;
                }
                b';' => {
                    self.statement(start);
                    self.at += 1;
                    start = self.at;
                }
                b'"' | b'\'' => self.at = self.lexer.string(self.at),
                b'/' => self.at = self.lexer.comment(self.at).unwrap_or(self.at + 1),
                b'`' => self.at = self.lexer.script(self.at).unwrap_or(self.at + 1),
                b'\\' => {
                    self.at += 2;
                    escaped = self.at;
                }
                b'(' => {
                    if let Some(end) = self.lexer.url_end(self.at) {
                        self.at = end;
                    } else {
                        self.at += 1;
                        self.depth += usize::from(is_less);
                    }
                }
                b')' => {
                    self.at += 1;
                    self.depth = self.depth.saturating_sub(1);
                }
                _ => {
                    let rest = source.as_bytes()[self.at..].iter();
                    self.at += rest
                        .take_while(|byte| !IS_SPECIAL[usize::from(**byte)])
                        .count();
                }
            }
        }
        self.at = source.len();
        self.statement(start);
        while !self.blocks.is_empty() {
            self.close();
        }
    }

    fn is_opaque(&self) -> bool {
        self.blocks.last().is_some_and(|block| block.is_opaque)
    }

    /// `&` の表すものの、`parents` での範囲。
    fn current_parents(&self) -> Range<usize> {
        self.blocks
            .last()
            .map_or(0..0, |block| block.parents.clone())
    }

    /// `start` からここまでを前置きとする `{` を開く。`is_argument` なら、Less の mixin に渡すもの。
    fn open(&mut self, start: usize, is_argument: bool) {
        let first = self.sheet.classes.len();
        let before = (self.parents.len(), std::mem::take(&mut self.depth));
        let scope = if self.is_opaque() {
            Scope::Opaque
        } else if is_argument {
            Scope::Same
        } else {
            self.prelude(start)
        };
        let parents = match scope {
            Scope::Opaque | Scope::Unknown => 0..0,
            Scope::Same => self.current_parents(),
            Scope::Selector => before.0..self.parents.len(),
        };
        self.blocks.push(Open {
            is_opaque: matches!(scope, Scope::Opaque),
            classes: first..self.sheet.classes.len(),
            parents,
            before,
        });
    }

    /// 最後のブロックを閉じる。ここまでを、宣言したクラスの規則とする。
    fn close(&mut self) {
        let Some(block) = self.blocks.pop() else {
            self.depth = 0;
            return;
        };
        let end = u32::try_from(self.at).unwrap_or(u32::MAX);
        for class in &mut self.sheet.classes[block.classes] {
            class.rule.end = end;
        }
        self.parents.truncate(block.before.0);
        self.depth = block.before.1;
    }

    /// `start` からここまでの、`{` の前に書かれたものを読む。
    fn prelude(&mut self, start: usize) -> Scope {
        let (source, end) = (self.lexer.source, self.at);
        let syntax = self.lexer.syntax;
        let mut start = self.lexer.trivia(start, end);
        // `;` のない文の次の行に、規則が書かれている。
        while let Some(line) = self.unfinished(start) {
            self.statement_in(start, line);
            start = self.lexer.trivia(line, end);
        }
        let text = &source[start..end];
        if text.starts_with('@') && self.lexer.hole(start).is_none() {
            let (word, after) = self.at_word(start);
            let rest = self.lexer.trivia(after, end);
            let is = |name: &str| word.eq_ignore_ascii_case(name);
            if ends_with_keyframes(word) {
                return Scope::Opaque;
            }
            if syntax == Syntax::Scss && is("at-root") {
                if rest == end || source[rest..].starts_with('(') {
                    return Scope::Same;
                }
                self.selector(rest, start, self.current_parents());
                return Scope::Selector;
            }
            if is("scope") {
                let length = self.parents.len();
                self.selector(rest, start, 0..0);
                self.parents.truncate(length);
                return Scope::Same;
            }
            let is_variable = syntax == Syntax::Less && source[rest..end].starts_with(':');
            if is_variable || is("mixin") || is("function") || is("utility") {
                return Scope::Unknown;
            }
            return Scope::Same;
        }
        if self.declared_value(start).is_some() {
            return if text.starts_with("--") {
                Scope::Opaque
            } else {
                // SCSS の `font: { family: … }`。
                Scope::Same
            };
        }
        if syntax == Syntax::Less && self.is_mixin(start) {
            return Scope::Unknown;
        }
        self.selector(start, start, self.current_parents());
        Scope::Selector
    }

    /// `start` の `@` に続く名前と、その終わり。
    fn at_word(&self, start: usize) -> (&str, usize) {
        let bytes = self.lexer.source.as_bytes()[start + 1..].iter();
        let end = start + 1 + bytes.take_while(|byte| is_name(**byte)).count();
        (&self.lexer.source[start + 1..end], end)
    }

    /// `start` から始まるものが、`名前: 値` の形なら、値の始まり。`a:hover` は当たらない。
    fn declared_value(&self, start: usize) -> Option<usize> {
        let is_variable = self.lexer.byte(start) == Some(b'$');
        let name = start + usize::from(is_variable);
        let colon = self.lexer.name(name).end;
        if colon == name || colon >= self.at || self.lexer.byte(colon) != Some(b':') {
            return None;
        }
        let value = colon + 1;
        let is_spaced = |byte: u8| byte.is_ascii_whitespace();
        let is_custom = self.lexer.source[start..].starts_with("--");
        let is_declared = is_custom
            || is_variable
            || value == self.at
            || self.lexer.byte(value).is_some_and(is_spaced);
        is_declared.then_some(value)
    }

    /// `start` から始まるものが、`;` を忘れた文なら、次の行の始まり。
    fn unfinished(&self, start: usize) -> Option<usize> {
        let value = if self.lexer.byte(start) == Some(b'@') {
            let (word, after) = self.at_word(start);
            if word == "apply" {
                return self.unfinished_apply(after);
            }
            let words = ["import", "use", "forward", "charset"];
            let mut words = words.iter();
            let is_variable =
                self.lexer.syntax == Syntax::Less && self.lexer.byte(after) == Some(b':');
            if is_variable {
                after + 1
            } else if words.any(|known| word.eq_ignore_ascii_case(known)) {
                after
            } else {
                return None;
            }
        } else {
            self.declared_value(start)?
        };
        // `--x:` の次の行の `{` は、その値。
        let value = self.lexer.trivia(value, self.at);
        let line = self.next_line(value)?;
        (self.lexer.trivia(line, self.at) < self.at).then_some(line)
    }

    /// `;` を忘れた `@apply` の、`start` から続く名前の後ろの行の始まり。
    ///
    /// 複数行に書いたものは、どこからが次の規則かが決まらない。名前だけの行を続きとみなす。
    /// 要素の名前だけの行（`ul` の次の行に `li.a {`）も当たり、規則の始まりが `li.a` からになる。
    fn unfinished_apply(&self, start: usize) -> Option<usize> {
        let mut line = self.next_line(start)?;
        loop {
            let first = self.lexer.trivia(line, self.at);
            if self.is_statement(first) || self.declared_value(first).is_some() {
                return Some(line);
            }
            let Some(next) = self.next_line(first) else {
                return Some(line);
            };
            if !are_applicable(&self.lexer.source[first..next]) {
                return Some(line);
            }
            line = next;
        }
    }

    /// `at` からの、コメントや式の外の改行の後ろ。
    fn next_line(&self, mut at: usize) -> Option<usize> {
        while at < self.at {
            if self.lexer.byte(at) == Some(b'\n') {
                return Some(at + 1);
            }
            at = self.lexer.step(at);
        }
        None
    }

    /// `at` の `@` が、文の始まりか。`@container` や `@md:p-4` は、Tailwind のクラス。
    fn is_statement(&self, at: usize) -> bool {
        if at >= self.at || self.lexer.byte(at) != Some(b'@') {
            return false;
        }
        let (word, after) = self.at_word(at);
        let is_space = |at: usize| {
            let byte = self.lexer.byte(at);
            byte.is_none_or(|byte| byte.is_ascii_whitespace())
        };
        let is_variable = self.lexer.byte(after) == Some(b':') && is_space(after + 1);
        !word.is_empty()
            && !word.starts_with("container")
            && (after >= self.at || is_space(after) || is_variable)
    }

    /// Less の、`.name(…)` の形の定義か。
    fn is_mixin(&self, start: usize) -> bool {
        if !matches!(self.lexer.byte(start), Some(b'.' | b'#')) {
            return false;
        }
        let name = self.lexer.name(start + 1);
        let next = self.lexer.trivia(name.end, self.at);
        next < self.at && self.lexer.byte(next) == Some(b'(')
    }

    /// `start` からここまでの、`{` のない文を読む。
    fn statement(&mut self, start: usize) {
        if !self.is_opaque() {
            self.statement_in(self.lexer.trivia(start, self.at), self.at);
        }
    }

    /// `@import` などの読み込むファイルと、`@apply` の範囲を加える。
    fn statement_in(&mut self, start: usize, end: usize) {
        if start >= end || self.lexer.byte(start) != Some(b'@') {
            return;
        }
        let (word, mut at) = self.at_word(start);
        if word == "apply" {
            // `;` を忘れて、もう 1 つ続けたもの。
            while let Some(next) = self.apply(at, end) {
                let (word, after) = self.at_word(next);
                if word != "apply" {
                    return;
                }
                at = after;
            }
            return;
        }
        let syntax = self.lexer.syntax;
        let is_import = word.eq_ignore_ascii_case("import");
        if !is_import && !(syntax == Syntax::Scss && matches!(word, "use" | "forward")) {
            return;
        }
        // 読み込むものを書ける所か。後ろには、メディアの条件などが続く。
        let mut expects = true;
        loop {
            at = self.lexer.trivia(at, end);
            if at >= end {
                return;
            }
            let byte = self.lexer.byte(at);
            if let Some(b'"' | b'\'') = byte {
                let after = self.lexer.string(at);
                if expects {
                    self.import(at, after);
                }
                (at, expects) = (after, false);
            } else if let Some((from, to, after)) = self.lexer.bare_url(at) {
                if expects {
                    self.add_import(from, to);
                }
                (at, expects) = (after, false);
            } else if expects && self.starts_url(at) {
                // 引用符のある `url("…")`。中の文字列を、次に読む。
                at += "url(".len();
            } else if byte == Some(b'(') {
                // Less の `(reference)` などは、読み込むものの前に書く。
                at = self.lexer.parentheses(at, end);
                expects &= syntax == Syntax::Less;
            } else {
                expects = byte == Some(b',') && syntax == Syntax::Scss && is_import;
                at = self.lexer.step(at);
            }
        }
    }

    /// `@apply` の後ろの `start..end` を加える。`;` を忘れたときは、次の宣言の前までで、
    /// それが `@` から始まるなら、その位置を返す。
    fn apply(&mut self, start: usize, mut end: usize) -> Option<usize> {
        let is_space = |byte: u8| byte.is_ascii_whitespace();
        if start >= end || !self.lexer.byte(start).is_some_and(is_space) {
            return None;
        }
        let mut next = None;
        let first = start + 1;
        let mut holes = Vec::new();
        let mut at = start;
        while at < end {
            let hole = self.lexer.comment(at).or_else(|| self.lexer.hole(at));
            if let Some(after) = hole {
                let after = after.min(end);
                holes.push(TextRange::at(at, after - at));
                at = after;
                continue;
            }
            if self.lexer.byte(at) == Some(b'\n') {
                let space = self.lexer.source.as_bytes()[at..end].iter();
                let line = at + space.take_while(|byte| is_space(**byte)).count();
                let is_statement = line < end && self.is_statement(line);
                if is_statement || line < end && self.declared_value(line).is_some() {
                    end = at.max(first);
                    next = is_statement.then_some(line);
                    break;
                }
                at = line;
                continue;
            }
            at = self.lexer.step(at);
        }
        self.applied.push(Applied {
            range: TextRange::at(first, end - first),
            holes,
        });
        next
    }

    fn starts_url(&self, at: usize) -> bool {
        let word = self.lexer.source.as_bytes().get(at..at + 4);
        word.is_some_and(|word| word.eq_ignore_ascii_case(b"url("))
    }

    /// `start..end` の、引用符で囲んだもの。閉じていなければ加えない。
    fn import(&mut self, start: usize, end: usize) {
        let text = &self.lexer.source[start..end];
        if text.len() >= 2 && text.as_bytes()[0] == text.as_bytes()[text.len() - 1] {
            self.add_import(start + 1, end - 1);
        }
    }

    /// 式を含むものは、行き先が決まらないので加えない。
    fn add_import(&mut self, start: usize, end: usize) {
        let has_hole = (start..end).any(|at| self.lexer.hole(at).is_some());
        if start < end && !has_hole {
            let range = TextRange::at(start, end - start);
            let target = range.of(self.lexer.source).into();
            self.sheet.imports.push(Import { target, range });
        }
    }

    /// `start` からここまでのセレクターの中のクラスを加え、中の `&` の表すものを `parents` に積む。
    fn selector(&mut self, start: usize, rule: usize, parents: Range<usize>) {
        let end = self.at;
        let first_parent = self.parents.len();
        let is_css = self.lexer.syntax == Syntax::Css;
        let is_less = self.lexer.syntax == Syntax::Less;
        let rule = TextRange::at(rule, end - rule);
        let mut depth = 0_usize;
        let mut tail = Tail::Classes(0..0);
        let mut at = start;
        while at < end {
            let Some(byte) = self.lexer.byte(at) else {
                break;
            };
            let mut next = None;
            match byte {
                b'.' => {
                    at += 1;
                    let first = self.sheet.classes.len();
                    let is_named = self.lexer.starts_name(at) || self.lexer.hole(at).is_some();
                    if is_named || self.lexer.byte(at) == Some(b'-') {
                        let name = self.lexer.name(at);
                        if let Some(text) = name.text.filter(|_| is_named) {
                            let range = TextRange::at(at, name.end - at);
                            self.add_class(text.into(), range, rule);
                        }
                        at = name.end;
                    }
                    next = Some(Tail::Classes(first..self.sheet.classes.len()));
                }
                b'&' if !is_css => {
                    at += 1;
                    let name = self.lexer.name(at);
                    next = Some(if name.end == at {
                        Tail::Parents
                    } else {
                        let range = TextRange::at(at, name.end - at);
                        let first = self.sheet.classes.len();
                        if let Some(suffix) = name.text {
                            self.expand(parents.clone(), &suffix, range, rule);
                        }
                        at = name.end;
                        Tail::Classes(first..self.sheet.classes.len())
                    });
                }
                b'[' => {
                    while at < end && self.lexer.byte(at) != Some(b']') {
                        at = self.lexer.step(at);
                    }
                    at += 1;
                    next = Some(Tail::Classes(0..0));
                }
                b':' if is_less && self.lexer.source[at..].starts_with(":extend(") => {
                    // 後ろに何も足さず、中のクラスも宣言しない。
                    at = self.lexer.parentheses(at + ":extend".len(), end);
                }
                b',' if depth == 0 => {
                    self.add_parents(first_parent, &tail, parents.clone());
                    tail = Tail::Classes(0..0);
                    at += 1;
                }
                b'>' | b'+' | b'~' => at += 1,
                b'(' | b')' => {
                    depth = if byte == b'(' {
                        depth + 1
                    } else {
                        depth.saturating_sub(1)
                    };
                    at += 1;
                    if depth == 0 || byte == b'(' && depth == 1 {
                        tail = Tail::Classes(0..0);
                    }
                }
                _ if byte.is_ascii_whitespace() => {
                    at = self.lexer.trivia(at, end);
                    if is_less && depth == 0 && self.is_guard(at) {
                        break;
                    }
                }
                _ => {
                    if let Some(after) = self.lexer.comment(at) {
                        at = after;
                        continue;
                    }
                    let name = self.lexer.name(at).end;
                    at = if name > at { name } else { self.lexer.step(at) };
                    next = Some(Tail::Classes(0..0));
                }
            }
            if let Some(next) = next.filter(|_| depth == 0) {
                tail = next;
            }
        }
        self.add_parents(first_parent, &tail, parents);
    }

    /// Less の、セレクターの後ろの条件（`when (…)`）か。
    fn is_guard(&self, at: usize) -> bool {
        let rest = self.lexer.source[at..].strip_prefix("when");
        rest.is_some_and(|rest| {
            rest.starts_with(|next: char| next == '(' || next.is_ascii_whitespace())
        })
    }

    fn add_class(&mut self, name: Box<str>, range: TextRange, rule: TextRange) {
        if self.sheet.classes.len() < MAX_CLASSES {
            self.sheet.classes.push(Class { name, range, rule });
        }
    }

    /// 親のそれぞれに `suffix` を続けた名前を加える。
    fn expand(&mut self, parents: Range<usize>, suffix: &str, range: TextRange, rule: TextRange) {
        for parent in parents {
            let parent = &self.sheet.classes[self.parents[parent] as usize].name;
            if self.expansions >= MAX_EXPANSIONS {
                return;
            }
            self.expansions += 1;
            if parent.len() + suffix.len() <= MAX_EXPANDED_NAME {
                let name = format!("{parent}{suffix}").into();
                self.add_class(name, range, rule);
            }
        }
    }

    /// `tail` を、`first` から始まる新しい親に加える。同じ名前は 1 つにする。
    fn add_parents(&mut self, first: usize, tail: &Tail, parents: Range<usize>) {
        if self.lexer.syntax == Syntax::Css {
            return;
        }
        let count = match tail {
            Tail::Classes(classes) => classes.len(),
            Tail::Parents => parents.len(),
        };
        for at in 0..count {
            if self.expansions >= MAX_EXPANSIONS || self.parents.len() - first >= MAX_PARENTS {
                return;
            }
            self.expansions += usize::from(matches!(tail, Tail::Parents));
            let class = match tail {
                Tail::Classes(classes) => u32::try_from(classes.start + at).unwrap_or(u32::MAX),
                Tail::Parents => self.parents[parents.start + at],
            };
            let name = |class: u32| &self.sheet.classes[class as usize].name;
            let mut known = self.parents[first..].iter();
            if !known.any(|known| name(*known) == name(class)) {
                self.parents.push(class);
            }
        }
    }
}

/// [`may_be_applied`] で見る長さの、合計の上限。
const MAX_LOOKED: usize = 1 << 16;

/// `offset` が `@apply` の中でありうるか。中なら、必ず真。
///
/// [`Reader::apply`] の範囲は、`@apply` から、文字列などの外の `;`・`{`・`}` の前まで。前にある
/// `@apply` のどれからも届かなければ、中ではない。コメントの中のものなども区別せずに調べる。
pub fn may_be_applied(source: &str, syntax: Syntax, offset: usize) -> bool {
    const MARK: &str = "@apply";
    let lexer = Lexer { source, syntax };
    let mut looked = 0;
    let mut at = 0;
    while let Some(found) = source.get(at..offset).and_then(|rest| rest.find('@')) {
        at += found;
        if !source[at..].starts_with(MARK) {
            at += 1;
            continue;
        }
        let start = at + MARK.len();
        let mut end = start;
        loop {
            match lexer.byte(end) {
                _ if end >= offset => return true,
                Some(b'}') => break,
                // Less では、閉じていない `(` の後ろの `;` は、文を終わらせない。
                Some(b';') if syntax != Syntax::Less => break,
                Some(b'{') => match lexer.hole(end - 1).filter(|after| *after > end) {
                    Some(after) => end = after,
                    None => break,
                },
                Some(b'(') => end = lexer.url_end(end).unwrap_or(end + 1),
                // [`Reader::run`] と同じく、`(` で見分ける。`curl(` は当たらない。
                Some(b'u' | b'U') => end += 1,
                _ => end = lexer.step(end),
            }
        }
        looked += end - start;
        if looked > MAX_LOOKED {
            return true;
        }
        at = start;
    }
    false
}

/// `line` が、`@apply` に書く名前だけでできているか。クラスのセレクターは当たらない。
fn are_applicable(line: &str) -> bool {
    let mut depth = 0_usize;
    let mut before = b' ';
    for byte in line.bytes() {
        let is_part = match byte {
            b'[' => {
                depth += 1;
                true
            }
            b']' => {
                depth = depth.saturating_sub(1);
                true
            }
            _ if depth > 0 => true,
            // `w-1.5`。
            b'.' => before.is_ascii_digit(),
            b'@' | b'*' => before.is_ascii_whitespace() || before == b':',
            _ => {
                is_name(byte)
                    || byte.is_ascii_whitespace()
                    || matches!(byte, b':' | b'/' | b'!' | b'%')
            }
        };
        if !is_part {
            return false;
        }
        before = byte;
    }
    depth == 0
}

/// `@keyframes` と、`-webkit-` などの付いたもの。
fn ends_with_keyframes(word: &str) -> bool {
    let start = word.len().checked_sub("keyframes".len());
    let end = start.and_then(|start| word.get(start..));
    end.is_some_and(|end| end.eq_ignore_ascii_case("keyframes"))
}

/// [`Reader::run`] が見分ける文字。
static IS_SPECIAL: [bool; 256] = {
    let mut table = [false; 256];
    let special = b"{};\"'`/\\()";
    let mut at = 0;
    while at < special.len() {
        table[special[at] as usize] = true;
        at += 1;
    }
    table
};
