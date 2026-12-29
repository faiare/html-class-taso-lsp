//! `class` の値と、`@apply` の中の候補。

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::classes::{ClassList, Escape, Shape};
use crate::index::Index;
use crate::language::Language;
use crate::page::{Page, Use};
use crate::tailwind::{Catalog, MAX_NAME};
use crate::text::{TextRange, is_hidden};

/// 一度に返す候補の数の上限。Tailwind の一覧は、2 万を超える。
pub const MAX_ITEMS: usize = 200;
/// そのうち、バリアントに空けておく数。クラスが多くても、`hover:` などを出せるようにする。
const MAX_VARIANTS: usize = 50;
/// 合うものがこれだけ溜まるたびに、先の [`MAX_ITEMS`] 個に絞る。
const MAX_FOUND: usize = 4 * MAX_ITEMS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemKind {
    /// スタイルシートのクラス。
    Class,
    /// Tailwind のクラス。
    Utility,
    /// Tailwind の、後ろに `:` を付けて重ねるもの。
    Variant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    /// 見せる名前。
    pub label: String,
    /// 書く文字列。
    pub text: String,
    /// 何のクラスか。宣言しているファイルの名前か、Tailwind の版。
    pub origin: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// 書き換える範囲。
    pub range: TextRange,
    /// 勧める順。
    pub items: Vec<Item>,
    /// 続きを打つと、ほかの候補が出うるか。
    pub is_incomplete: bool,
}

/// 打たれた文字との合い方。小さいほど、先に出す。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Whole,
    Start,
    /// 大文字と小文字だけが違う。
    AlmostStart,
    /// `-` などの区切りの後ろ。
    Part,
    Inside,
}

impl Fit {
    fn of(name: &str, typed: &str) -> Option<Self> {
        if typed.is_empty() {
            // 負の値は、`-` を打つまでは後ろに回す。
            let is_negative = name.starts_with('-');
            return Some(if is_negative { Self::Part } else { Self::Start });
        }
        if name.starts_with(typed) {
            let is_whole = name.len() == typed.len();
            return Some(if is_whole { Self::Whole } else { Self::Start });
        }
        let name = name.as_bytes();
        let (first, rest) = typed.as_bytes().split_first()?;
        let last = name.len().checked_sub(typed.len())?;
        // 2 万を超える名前を見るので、まず 1 文字だけを比べる。
        let at = (0..=last).find(|&at| {
            name[at].eq_ignore_ascii_case(first)
                && name[at + 1..at + typed.len()].eq_ignore_ascii_case(rest)
        })?;
        Some(match at.checked_sub(1).map(|before| name[before]) {
            None => Self::AlmostStart,
            Some(before) if before.is_ascii_punctuation() => Self::Part,
            Some(_) => Self::Inside,
        })
    }
}

struct Candidate<'a> {
    fit: Fit,
    kind: ItemKind,
    /// 書き換える範囲に書くもの。
    name: Cow<'a, str>,
    origin: Origin<'a>,
}

#[derive(Clone, Copy)]
enum Origin<'a> {
    /// 同じファイルの `<style>`。
    Own,
    File(&'a Path),
    Tailwind(&'a Catalog),
}

impl Candidate<'_> {
    fn order(&self, other: &Self) -> Ordering {
        let key = |one: &Self| (one.fit, one.kind);
        let order = key(self).cmp(&key(other));
        order.then_with(|| natural(&self.name, &other.name))
    }
}

/// カーソル `offset` での候補。クラス名を書く所でなければ `None`。
#[must_use]
pub fn complete(index: &Index, path: &Path, page: &Page, offset: u32) -> Option<Found> {
    let (list, used_for) = page.list_at(offset)?;
    let word = list.word_at(&page.source, offset)?;
    let catalogs = index.catalogs_for(path);
    let written = TextRange::new(word.start, offset).of(&page.source);
    // `hover:p` なら、`hover:` は残して `p` から後ろを書き換える。
    let variants = variants_end(written);
    let is_important = !catalogs.is_empty() && written[variants..].starts_with('!');
    let start = variants + usize::from(is_important);
    let mut range = TextRange::new(word.start + u32::try_from(start).ok()?, word.end);
    // v4 は `p-4!` とも書く。
    let after = TextRange::new(offset, word.end).of(&page.source);
    let is_marked = after.ends_with('!') && catalogs.iter().any(|catalog| !catalog.is_v3());
    let end = if is_marked { "!" } else { "" };
    range.end -= u32::from(is_marked);

    let before = list.escape.unescape(&written[..start]);
    let variants = list.escape.unescape(&written[..variants]);
    let typed = list.escape.unescape(&written[start..]);
    let is_applied = matches!(used_for, Use::Apply(_));
    let words = list.words(&page.source);
    let others = words.iter().filter(|other| other.range != word);
    // もう書かれたもののうち、ここに書くと同じになるもの。
    let used = others.filter_map(|word| word.name.strip_prefix(&*before)?.strip_suffix(end));
    let mut used: HashSet<Cow<str>> = used.map(Cow::Borrowed).collect();
    if is_applied {
        // 自分や外側の規則のクラスは、`@apply` すると循環する。同じ名前の Tailwind のクラスも同じ。
        let own = index.usable(path, page, used_for).map(|(_, class)| class);
        let around = own.filter(|class| class.rule.contains(offset));
        let around = around.filter_map(|class| class.name.strip_prefix(&*before));
        used.extend(around.map(Cow::Borrowed));
    }

    let mut names = Names {
        list: &list,
        is_applied,
        typed: &typed,
        seen: used,
        found: Vec::new(),
        is_cut: false,
    };
    let own_origin = match page.language {
        Language::Host(_) => Origin::Own,
        Language::Style(_) => Origin::File(path),
    };
    for (declared, class) in index.usable(path, page, used_for) {
        let origin = declared.map_or(own_origin, Origin::File);
        // Tailwind の生成した CSS には、`hover:p-4` という名前のクラスもある。
        if let Some(name) = class.name.strip_prefix(&*before) {
            names.add(ItemKind::Class, name, origin);
            names.trim();
        }
    }
    let mut stacked = Names {
        list: &list,
        is_applied,
        typed: &typed,
        seen: HashSet::new(),
        found: Vec::new(),
        is_cut: false,
    };
    for catalog in &catalogs {
        let origin = Origin::Tailwind(catalog);
        if let Some(prefix) = missing_prefix(catalog, &variants) {
            // 接頭辞は、いちばん前にだけ書ける。
            if before.is_empty() {
                stacked.add_owned(ItemKind::Variant, format!("{prefix}:"), origin);
            }
            continue;
        }
        for name in &catalog.classes {
            names.add(ItemKind::Utility, name, origin);
            names.trim();
        }
        for name in modified(catalog, &typed) {
            names.add_owned(ItemKind::Utility, name, origin);
        }
        // `!` は、バリアントの後ろのクラスに付ける。
        if !is_important && !is_marked {
            for name in catalog.variants.iter().flat_map(|variant| variant.names()) {
                stacked.add_owned(ItemKind::Variant, name + ":", origin);
            }
        }
    }

    // `p` に `group-hover:` を出しても、探しているものではない。
    stacked
        .found
        .retain(|candidate| candidate.fit < Fit::Inside);
    let count = names.found.len() + stacked.found.len();
    let mut found = first(stacked.found, MAX_VARIANTS);
    let left = MAX_ITEMS - found.len();
    found.append(&mut first(names.found, left));
    found.sort_by(Candidate::order);
    let is_cut = names.is_cut || found.len() < count;
    let mut shown: HashMap<&Path, String> = HashMap::new();
    let items = found.into_iter().map(|candidate| Item {
        kind: candidate.kind,
        text: list.write(&page.source, &candidate.name).into_owned(),
        origin: match candidate.origin {
            Origin::Own => "<style>".into(),
            Origin::File(path) => shown
                .entry(path)
                .or_insert_with(|| index.shown_name(path))
                .clone(),
            Origin::Tailwind(catalog) => format!("Tailwind CSS {}", catalog.version),
        },
        label: match candidate.kind {
            // 宣言されたままの名前。
            ItemKind::Class => format!("{before}{}", candidate.name),
            _ => candidate.name.into_owned(),
        },
    });
    Some(Found {
        range,
        items: items.collect(),
        is_incomplete: is_cut || index.is_extracting(path),
    })
}

/// 打たれた文字に合う候補を集める。同じ名前は、先のものだけを残す。
struct Names<'a> {
    list: &'a ClassList,
    /// `@apply` の中か。
    is_applied: bool,
    typed: &'a str,
    seen: HashSet<Cow<'a, str>>,
    /// 絞った後は、`found[MAX_ITEMS - 1]` が、残したもののうちのいちばん後ろ。
    found: Vec<Candidate<'a>>,
    /// [`Self::trim`] で絞ったか。
    is_cut: bool,
}

impl<'a> Names<'a> {
    /// 溜まりすぎたら、先の [`MAX_ITEMS`] 個だけを残す。
    ///
    /// 何万もの候補をすべて溜めると、補完のたびに大きな領域を取り、macOS の malloc がそれを抱え込む。
    fn trim(&mut self) {
        if self.found.len() >= MAX_FOUND {
            self.found
                .select_nth_unstable_by(MAX_ITEMS - 1, Candidate::order);
            self.found.truncate(MAX_ITEMS);
            self.is_cut = true;
        }
    }

    /// 絞って残したものの、どれよりも後ろか。捨てた名前がまた現れても、必ずここに当たる。
    fn is_beyond(&self, fit: Fit, kind: ItemKind, name: &str) -> bool {
        self.is_cut && {
            let last = &self.found[MAX_ITEMS - 1];
            let order = (fit, kind).cmp(&(last.fit, last.kind));
            order.then_with(|| natural(name, &last.name)).is_gt()
        }
    }

    fn add(&mut self, kind: ItemKind, name: &'a str, origin: Origin<'a>) {
        if let Some(fit) = self.fit(name)
            && !self.is_beyond(fit, kind, name)
            && self.seen.insert(Cow::Borrowed(name))
        {
            let name = Cow::Borrowed(name);
            self.found.push(Candidate {
                fit,
                kind,
                name,
                origin,
            });
        }
    }

    /// その場で作った名前。
    fn add_owned(&mut self, kind: ItemKind, name: String, origin: Origin<'a>) {
        if let Some(fit) = self.fit(&name)
            && !self.seen.contains(&*name)
        {
            let name: Cow<str> = Cow::Owned(name);
            self.seen.insert(name.clone());
            self.found.push(Candidate {
                fit,
                kind,
                name,
                origin,
            });
        }
    }

    fn fit(&self, name: &str) -> Option<Fit> {
        if name.is_empty() || name.len() > MAX_NAME {
            return None;
        }
        let is_writable =
            || is_writable(self.list, name) && (!self.is_applied || is_applicable(name));
        Fit::of(name, self.typed).filter(|_| is_writable())
    }
}

/// テンプレート言語が、属性の値や文字列の中でも、式か文の始まりとみなすもの。
const TEMPLATE_MARKS: [&str; 5] = ["{{", "{!!", "{%", "<%", "<?"];

/// 1 つの名前として書けて、書いた所でコードにならないか。
fn is_plain(name: &str) -> bool {
    // 2 万を超える名前を見るので、ほとんどの名前は、ここで済ませる。
    let is_usual = |byte: &u8| byte.is_ascii_graphic() && !b"{<@".contains(byte);
    if name.as_bytes().iter().all(is_usual) {
        return true;
    }
    let is_odd = |character: char| character.is_whitespace() || is_hidden(character);
    let has_mark = TEMPLATE_MARKS.iter().any(|mark| name.contains(mark));
    !name.contains(is_odd) && !has_mark && !has_directive(name)
}

/// Blade の `@if(…)` などを含むか。`@max-(…)` は当たらない。
fn has_directive(name: &str) -> bool {
    name.split('@').skip(1).any(|rest| {
        let is_part = |character: char| character.is_alphanumeric() || "_:".contains(character);
        let after = rest.trim_start_matches(is_part);
        after.len() < rest.len() && after.starts_with('(')
    })
}

/// `list` の中に `name` を書けるか。引用符のない所には、書けない文字がある。
fn is_writable(list: &ClassList, name: &str) -> bool {
    if !is_plain(name) {
        return false;
    }
    match (list.shape, list.escape) {
        // `{ name: … }` の `name`。
        (Shape::Name, Escape::Script | Escape::ScriptInHtml) => {
            let is_part = |character: char| character.is_alphanumeric() || "_$".contains(character);
            name.chars().all(is_part) && !name.starts_with(|first: char| first.is_numeric())
        }
        // Svelte の `class:name`。
        (Shape::Name, Escape::None) => !name.contains(['=', '/', '>', '"', '\'', '{']),
        // Svelte の属性の値では、`{` だけで式が始まる。
        (_, Escape::None | Escape::Html | Escape::HtmlUnquoted) => !name.contains('{'),
        _ => true,
    }
}

/// `@apply` に書いても、スタイルシートの意味を変えないか。`\` で書き換えたものは、Tailwind が見つけない。
fn is_applicable(name: &str) -> bool {
    let mut quote = None;
    for byte in name.bytes() {
        match (byte, quote) {
            (b'"' | b'\'', None) => quote = Some(byte),
            (_, Some(open)) if byte == open => quote = None,
            (b';' | b'}' | b'\\', None) => return false,
            _ => {}
        }
    }
    quote.is_none() && !name.contains("/*")
}

/// 先の `count` 個。順は決まっていない。
fn first(mut found: Vec<Candidate>, count: usize) -> Vec<Candidate> {
    if count < found.len() {
        found.select_nth_unstable_by(count, Candidate::order);
        found.truncate(count);
    }
    found
}

/// `typed` が `bg-red-500/` などなら、`/` の後ろの値を付けた名前。
fn modified<'a>(catalog: &'a Catalog, typed: &str) -> impl Iterator<Item = String> + use<'a> {
    let base = typed.rsplit_once('/').map(|(base, _)| base);
    let at = base.and_then(|base| {
        let at = catalog.classes.iter().position(|name| **name == *base)?;
        u32::try_from(at).ok()
    });
    let base = base.unwrap_or_default().to_owned();
    let groups = catalog.modifiers.iter();
    let groups =
        groups.filter(move |group| at.is_some_and(|at| group.classes.binary_search(&at).is_ok()));
    let values = groups.flat_map(|group| &group.values);
    values.map(move |value| format!("{base}/{value}"))
}

/// 書かれた `name` が、`catalog` の一覧にあるか。バリアント・`!`・`/` の後ろの値は除いて比べる。
///
/// 一覧にない有効なクラスもある（`p-[3px]` など）。
#[must_use]
pub fn is_listed(catalog: &Catalog, name: &str) -> bool {
    let (variants, rest) = name.split_at(variants_end(name));
    if missing_prefix(catalog, variants).is_some() {
        return false;
    }
    let rest = rest.strip_prefix('!').unwrap_or(rest);
    let after = rest.strip_suffix('!').filter(|_| !catalog.is_v3());
    let rest = after.unwrap_or(rest);
    // `w-1/2` は、これで 1 つの名前。
    let base = rest.rsplit_once('/').map(|(base, _)| base);
    let mut classes = catalog.classes.iter();
    classes.any(|class| **class == *rest || base == Some(&**class))
}

/// 重ねた `variants` の初めに要る、v4 の接頭辞。書かれているか、要らなければ `None`。
fn missing_prefix<'a>(catalog: &'a Catalog, variants: &str) -> Option<&'a str> {
    let prefix = catalog.prefix.as_deref()?;
    let rest = variants.strip_prefix(prefix);
    let is_written = rest.is_some_and(|rest| rest.starts_with(':'));
    (!is_written).then_some(prefix)
}

/// 重ねたバリアントの終わり。なければ 0。`[&:hover]` の中の `:` では区切らない。
fn variants_end(written: &str) -> usize {
    let mut depth = 0_usize;
    let mut end = 0;
    for (at, byte) in written.bytes().enumerate() {
        match byte {
            b'[' | b'(' => depth += 1,
            b']' | b')' => depth = depth.saturating_sub(1),
            b':' if depth == 0 => end = at + 1,
            _ => {}
        }
    }
    end
}

/// 数を、数の大きさで比べる。`p-2` は `p-10` の前。
fn natural(one: &str, other: &str) -> Ordering {
    fn digits(text: &[u8]) -> (&[u8], &[u8]) {
        let is_other = |byte: &u8| !byte.is_ascii_digit();
        text.split_at(text.iter().position(is_other).unwrap_or(text.len()))
    }
    let (mut left, mut right) = (one.as_bytes(), other.as_bytes());
    while let ([first, ..], [second, ..]) = (left, right) {
        if first.is_ascii_digit() && second.is_ascii_digit() {
            let ((one, rest), (other, others)) = (digits(left), digits(right));
            let value = |digits: &[u8]| digits.iter().position(|byte| *byte != b'0');
            let trimmed = |digits| value(digits).map_or(&[][..], |at| &digits[at..]);
            let (one, other) = (trimmed(one), trimmed(other));
            let order = one.len().cmp(&other.len()).then_with(|| one.cmp(other));
            if order.is_ne() {
                return order;
            }
            (left, right) = (rest, others);
        } else if first != second {
            return first.cmp(second);
        } else {
            (left, right) = (&left[1..], &right[1..]);
        }
    }
    // 残りの長さか、`01` と `1` の違い。
    let order = left.len().cmp(&right.len());
    order.then_with(|| one.cmp(other))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_compared_by_value() {
        let sorted = [
            "", "-m-1", "p-0", "p-0.5", "p-1", "p-1.5", "p-1/2", "p-2", "p-02", "p-10", "p-px",
            "pb-1",
        ];
        for (at, one) in sorted.iter().enumerate() {
            for (other_at, other) in sorted.iter().enumerate() {
                let same = ["p-2", "p-02"];
                if !(same.contains(one) && same.contains(other)) {
                    assert_eq!(natural(one, other), at.cmp(&other_at), "{one} {other}");
                }
            }
        }
        assert_ne!(natural("p-2", "p-02"), Ordering::Equal);
    }

    #[test]
    fn names_that_become_code_are_not_plain() {
        for name in [
            "p-4",
            "[&>p]:a",
            "@max-(--x)",
            "@container",
            "あ",
            "a{b",
            "a<b",
            "w-$x",
        ] {
            assert!(is_plain(name), "{name}");
        }
        for name in [
            "a b",
            "a\nb",
            "a\u{a0}b",
            "a\u{1b}[31m",
            "a\u{202e}b",
            "a{{b}}",
            "a{!!b!!}",
            "a{%b%}",
            "<?=b?>",
            "<%b%>",
            "@php(b)",
            "a@if(b)",
        ] {
            assert!(!is_plain(name), "{name}");
        }
    }

    #[test]
    fn colons_in_brackets_do_not_end_variants() {
        for (written, end) in [
            ("p-4", 0),
            ("hover:", 6),
            ("hover:p", 6),
            ("[&:hover]:p", 10),
            ("data-[a:b]:md:p", 14),
            ("[&:ho", 0),
            ("]:p", 2),
        ] {
            assert_eq!(variants_end(written), end, "{written}");
        }
    }
}
