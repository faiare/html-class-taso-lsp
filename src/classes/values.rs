//! 式の、どの文字列がクラス名になるか。
//!
//! 構文木を作らず、読んだ順に記号を受け取って決める。クラス名になりうる文字列をためておき、後ろの記号で、
//! 条件や比較の一部だったと分かれば捨てる。JavaScript と PHP の読み取りが使う。

use super::{ClassList, Shape};
use crate::text::TextRange;

/// 式の値の使われ方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// クラスと関わらないか、分からない。
    None,
    /// クラス名。オブジェクトなら、キーがクラス名。
    Class,
    /// `tv` の、クラス名か、`{ スロット: クラス名 }`。
    Slotted,
    /// `cva` の 1 つ目の引数。クラス名か、設定。
    Base,
    /// `cva` と `tv` の設定。`tv` なら `slots`。
    Config {
        slots: bool,
    },
    /// `{ スロット: クラス名 }`。
    Slots,
    /// `variants` の値。
    Variants {
        slots: bool,
    },
    /// `variants` の中の、1 つのバリアントの値。
    Options {
        slots: bool,
    },
    /// `compoundVariants` と `compoundSlots` の値。
    Compounds {
        slots: bool,
    },
    Compound {
        slots: bool,
    },
}

impl Role {
    fn leaf(slots: bool) -> Self {
        if slots { Self::Slotted } else { Self::Class }
    }

    /// 文字列がクラス名か。
    fn takes_text(self) -> bool {
        matches!(self, Self::Class | Self::Slotted | Self::Base)
    }

    /// 配列の要素。
    pub fn element(self) -> Self {
        match self {
            Self::Class | Self::Slotted | Self::Base => Self::Class,
            Self::Compounds { slots } => Self::Compound { slots },
            _ => Self::None,
        }
    }

    /// オブジェクトの `key` の値。
    fn field(self, key: &str) -> Self {
        match self {
            Self::Class | Self::Slotted | Self::Slots => Self::Class,
            Self::Base => Self::Config { slots: false }.field(key),
            Self::Config { slots } => match key {
                "base" => Self::leaf(slots),
                "slots" if slots => Self::Slots,
                "variants" => Self::Variants { slots },
                "compoundVariants" => Self::Compounds { slots },
                "compoundSlots" if slots => Self::Compounds { slots },
                _ => Self::None,
            },
            Self::Variants { slots } => Self::Options { slots },
            Self::Options { slots } => Self::leaf(slots),
            Self::Compound { slots } if matches!(key, "class" | "className") => Self::leaf(slots),
            Self::Compound { .. } | Self::Compounds { .. } | Self::None => Self::None,
        }
    }
}

/// 引数にクラス名を書く関数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Function {
    Join,
    Cva,
    Tv,
}

impl Function {
    pub fn of(name: &str) -> Option<Self> {
        Some(match name {
            "clsx" | "classnames" | "classNames" | "cx" | "cn" | "twMerge" | "twJoin" => Self::Join,
            "cva" => Self::Cva,
            "tv" => Self::Tv,
            _ => return None,
        })
    }

    fn argument(self, index: usize) -> Role {
        match (self, index) {
            (Self::Join, _) => Role::Class,
            (Self::Cva, 0) => Role::Base,
            (Self::Cva, 1) => Role::Config { slots: false },
            (Self::Tv, 0) => Role::Config { slots: true },
            _ => Role::None,
        }
    }
}

/// 式を囲むもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    /// 式の全体。閉じると、残ったものがクラス名に決まる。
    Root,
    Arguments(Function),
    /// 文字列に埋め込んだ式。周りの文字列と一緒に決まる。
    Hole,
    /// `(…)`。
    Group,
    Array,
    /// JavaScript のオブジェクト。
    Object,
    /// PHP の配列。`=>` があれば、オブジェクトと同じ。
    PhpArray,
    /// PHP の `match (…) {…}`。`=>` の後ろだけが値。
    Match,
}

/// 開いている括弧の数の上限。同じ文字列を、括弧ごとに見直し続けない。
const MAX_DEPTH: usize = 64;

/// クラス名になりうる文字列。
struct Pending {
    list: ClassList,
    /// オブジェクトの、キーでなく値に書かれたもの。`{…}[key]` のときだけクラス名になる。
    is_value: bool,
}

impl AsMut<ClassList> for Pending {
    fn as_mut(&mut self) -> &mut ClassList {
        &mut self.list
    }
}

impl AsMut<ClassList> for ClassList {
    fn as_mut(&mut self) -> &mut ClassList {
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Known,
    /// 比較などの中。次の `&&`・`?`・`,` などまで、文字列はクラス名でない。
    Unknown,
    /// `as` の後ろの型。前に書かれたものは、クラス名のまま。
    Type,
}

/// 直前の項。後ろに `[…]` や `.name` が続いたときの読み方を決める。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Base {
    Other,
    Array,
    /// キーと値の両方が、まだ残っている。
    Object,
    /// `.trim` のような、呼び出せば中身の変わらないもの。
    Method,
}

/// オブジェクトの、読んでいる所。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Key,
    /// 値は、ためたものの中での始まり。
    Value(usize),
    Spread,
}

/// 開いている式。`start` から `piece` は、ためたものの中での始まりで、後のものほど内側。
struct Open {
    container: Container,
    /// 囲みの全体の使われ方。
    whole: Role,
    /// 今の所の使われ方。
    role: Role,
    part: Part,
    has_value: bool,
    start: usize,
    /// `,`・`?`・`:` から。
    branch: usize,
    /// `||`・`??` から。
    alternative: usize,
    /// `&&` から。
    operand: usize,
    /// `+` から。
    piece: usize,
    state: State,
    follows_plus: bool,
    questions: u32,
    base: Base,
    /// 項が 1 つだけか。
    is_single: bool,
}

pub struct Values<'a, 'f> {
    source: &'a str,
    pending: Vec<Pending>,
    open: Vec<Open>,
    pub found: &'f mut Vec<ClassList>,
}

impl<'a, 'f> Values<'a, 'f> {
    pub fn new(source: &'a str, found: &'f mut Vec<ClassList>) -> Self {
        Self {
            source,
            pending: Vec::new(),
            open: Vec::new(),
            found,
        }
    }

    /// 囲みを開く。中を読む意味がないか、深すぎれば、開かずに `false`。
    pub fn open(&mut self, container: Container, role: Role) -> bool {
        let role = match container {
            Container::Arguments(function) => function.argument(0),
            _ => role,
        };
        if role == Role::None || self.open.len() >= MAX_DEPTH {
            return false;
        }
        let start = self.pending.len();
        self.open.push(Open {
            container,
            whole: role,
            role,
            part: Part::Key,
            has_value: container == Container::Object,
            start,
            branch: start,
            alternative: start,
            operand: start,
            piece: start,
            state: State::Known,
            follows_plus: false,
            questions: 0,
            base: Base::Other,
            is_single: true,
        });
        true
    }

    /// いちばん内側の囲みを閉じる。残ったものの始まりを返す。
    pub fn close(&mut self) -> usize {
        let Some(open) = self.open.last() else {
            return self.pending.len();
        };
        let (container, start) = (open.container, open.start);
        // `({…})[key]` の、キーと値のどちらを使うかは、まだ決めない。
        let is_wrapped = container == Container::Group && open.is_single;
        let mut base = if is_wrapped { open.base } else { Base::Other };
        if !is_wrapped {
            self.settle();
        }
        self.end_entry();
        let open = self.open.pop();
        match container {
            Container::Root | Container::Arguments(_) => {
                let lists = self.pending.drain(start..);
                self.found.extend(lists.map(|pending| pending.list));
            }
            Container::Match => self.select(start, true),
            Container::Array => base = Base::Array,
            Container::Object | Container::PhpArray => {
                let open = open.as_ref();
                let is_class = open.is_some_and(|open| open.whole == Role::Class);
                let has_value = open.is_some_and(|open| open.has_value);
                base = match (is_class, has_value) {
                    (true, true) => Base::Object,
                    (true, false) => Base::Array,
                    (false, _) => Base::Other,
                };
            }
            Container::Hole | Container::Group => {}
        }
        if let Some(parent) = self.open.last_mut() {
            parent.base = base;
        }
        start
    }

    /// いちばん内側の囲みの中にためたものを捨てる。
    pub fn discard(&mut self) {
        if let Some(open) = self.open.last() {
            let start = open.start;
            self.pending.truncate(start);
            self.restart(start);
        }
    }

    /// 決まらずに残ったもの。
    pub fn into_rest(self) -> Vec<ClassList> {
        let rest = self.pending.into_iter();
        rest.map(|pending| pending.list).collect()
    }

    /// `start` から後ろの、端の単語が前後とつながっているものを切る。
    pub fn cut(&mut self, start: usize, edge: Edge) {
        cut(self.source, &mut self.pending, start, edge);
    }

    // 今の所。

    /// 文字列を書けば、クラス名になる所か。
    pub fn takes_text(&self) -> bool {
        self.role().takes_text()
    }

    pub fn role(&self) -> Role {
        let open = self.open.last();
        let open = open.filter(|open| open.state == State::Known && !self.is_key());
        open.map_or(Role::None, |open| open.role)
    }

    /// JavaScript のオブジェクトの、キーを書く所か。
    pub fn is_key(&self) -> bool {
        let open = self.open.last();
        open.is_some_and(|open| open.container == Container::Object && open.part == Part::Key)
    }

    pub fn is_type(&self) -> bool {
        let open = self.open.last();
        open.is_some_and(|open| open.state == State::Type)
    }

    // 項。

    pub fn text(&mut self, list: ClassList) {
        if self.takes_text() {
            self.pending.push(Pending {
                list,
                is_value: false,
            });
        }
        self.operand();
    }

    /// 文字列でない項。
    pub fn operand(&mut self) {
        if let Some(open) = self.known() {
            open.base = Base::Other;
        }
    }

    /// `.name`。`keeps` は、呼び出しても、クラス名の並びのままか。
    pub fn member(&mut self, keeps: bool) {
        let Some(open) = self.known() else {
            return;
        };
        let piece = open.piece;
        if keeps && open.base != Base::Object {
            open.base = Base::Method;
        } else {
            open.base = Base::Other;
            self.pending.truncate(piece);
        }
    }

    /// 項の後ろの `(`。
    pub fn call(&mut self) {
        let Some(open) = self.known() else {
            return;
        };
        let piece = open.piece;
        let base = std::mem::replace(&mut open.base, Base::Other);
        if base != Base::Method {
            self.pending.truncate(piece);
        }
    }

    /// 項の後ろの `[`。
    pub fn index(&mut self) {
        let Some(open) = self.known() else {
            return;
        };
        let piece = open.piece;
        match std::mem::replace(&mut open.base, Base::Other) {
            Base::Object => self.select(piece, true),
            Base::Array => {}
            Base::Other | Base::Method => self.pending.truncate(piece),
        }
    }

    /// 項の後ろの `as`。
    pub fn typed(&mut self) {
        if let Some(open) = self.known() {
            open.state = State::Type;
        }
    }

    /// 閉じ忘れた文字列の後。続く字句は、式の続きとは限らないので、ここまでのものを捨てないようにする。
    pub fn seal(&mut self) {
        self.settle();
        self.restart(self.pending.len());
    }

    // オブジェクトのキー。

    /// `list` は、名前か文字列のキー。`text` は、その書かれたもの。数なら `None`。
    pub fn key(&mut self, list: Option<ClassList>, text: &str) {
        let Some(open) = self.open.last_mut() else {
            return;
        };
        open.role = open.whole.field(text);
        // `get name` の `get` のような、前の単語はキーでない。
        let (piece, is_class) = (open.piece, open.whole == Role::Class);
        self.pending.truncate(piece);
        if let Some(list) = list.filter(|_| is_class) {
            self.pending.push(Pending {
                list,
                is_value: false,
            });
        }
    }

    /// `[…]:` のキーの使われ方。
    pub fn computed_key(&mut self) -> Role {
        self.key(None, "");
        let open = self.open.last();
        let is_class = open.is_some_and(|open| open.whole == Role::Class);
        if is_class { Role::Class } else { Role::None }
    }

    /// `name(…) {…}`。
    pub fn method(&mut self) {
        self.key(None, "");
    }

    /// オブジェクトの中の `...`。
    pub fn spread(&mut self) {
        if let Some(open) = self.open.last_mut() {
            open.part = Part::Spread;
            open.role = open.whole;
        }
    }

    /// PHP の配列と `match` の `=>`。ほかの `=>` なら `false`。
    pub fn double_arrow(&mut self) -> bool {
        let is_entry = self.open.last().is_some_and(|open| {
            matches!(open.container, Container::PhpArray | Container::Match)
                && open.part == Part::Key
        });
        if is_entry {
            self.settle();
            let now = self.pending.len();
            self.restart(now);
            if let Some(open) = self.open.last_mut() {
                open.part = Part::Value(now);
                open.has_value = true;
            }
        }
        is_entry
    }

    // 記号。

    pub fn comma(&mut self) {
        self.settle();
        self.end_entry();
        let Some(open) = self.open.last_mut() else {
            return;
        };
        open.questions = 0;
        open.is_single = false;
        match open.container {
            Container::Arguments(function) => {
                // `cva` の 2 つ目までしか、使わない。
                let index = match (function, open.role) {
                    (Function::Cva, Role::Base) => 1,
                    (Function::Join, _) => 0,
                    _ => usize::MAX,
                };
                open.role = function.argument(index);
            }
            // `(a, b)` の値は `b`。
            Container::Root | Container::Hole | Container::Group => {
                let start = open.start;
                self.pending.truncate(start);
            }
            _ => {}
        }
        self.restart(self.pending.len());
    }

    pub fn or(&mut self) {
        self.settle();
        let now = self.pending.len();
        if let Some(open) = self.open.last_mut() {
            open.alternative = now;
            open.operand = now;
        }
        self.restart_piece(now);
    }

    /// 左は条件。
    pub fn and(&mut self) {
        let Some(open) = self.open.last_mut() else {
            return;
        };
        let start = open.alternative;
        open.operand = start;
        self.pending.truncate(start);
        self.restart_piece(start);
    }

    /// `is_optional` は、`(a?: string)` のような、省ける引数の印。
    pub fn question(&mut self, is_optional: bool) {
        if is_optional {
            return self.unknown();
        }
        let Some(open) = self.open.last_mut() else {
            return;
        };
        open.questions += 1;
        let start = open.branch;
        self.pending.truncate(start);
        self.restart(start);
    }

    pub fn colon(&mut self) {
        let now = self.pending.len();
        let is_key = self.is_key();
        let Some(open) = self.open.last_mut() else {
            return;
        };
        if is_key {
            open.part = Part::Value(now);
        } else if open.questions > 0 {
            open.questions -= 1;
            self.settle();
        } else {
            // 引数の型。
            return self.unknown();
        }
        self.restart(self.pending.len());
    }

    /// `=>`。前に書かれたものは、引数。
    pub fn arrow(&mut self) {
        let Some(open) = self.open.last().filter(|open| open.state != State::Type) else {
            return;
        };
        let start = open.branch;
        self.pending.truncate(start);
        self.restart(start);
    }

    /// つなぐ記号。JavaScript の `+` と、PHP の `.`。
    pub fn plus(&mut self) {
        let Some(open) = self.known() else {
            return;
        };
        let piece = open.piece;
        self.settle();
        self.cut(piece, Edge::End);
        let now = self.pending.len();
        self.restart_piece(now);
        if let Some(open) = self.open.last_mut() {
            open.follows_plus = true;
        }
    }

    /// ほかの記号。
    pub fn operator(&mut self, byte: u8) {
        // `as A | B` の `|` は、型の一部。
        if !(self.is_type() && matches!(byte, b'|' | b'&' | b'<' | b'>' | b'-' | b'*')) {
            self.unknown();
        }
    }

    fn unknown(&mut self) {
        let Some(open) = self.open.last_mut() else {
            return;
        };
        let start = open.operand;
        self.pending.truncate(start);
        self.restart_piece(start);
        if let Some(open) = self.open.last_mut() {
            open.state = State::Unknown;
        }
    }

    fn known(&mut self) -> Option<&mut Open> {
        let open = self.open.last_mut();
        open.filter(|open| open.state == State::Known)
    }

    /// 項の終わり。
    fn settle(&mut self) {
        let Some(open) = self.open.last_mut() else {
            return;
        };
        let (piece, follows_plus) = (open.piece, open.follows_plus);
        open.follows_plus = false;
        match std::mem::replace(&mut open.base, Base::Other) {
            Base::Object => self.select(piece, false),
            Base::Method => self.pending.truncate(piece),
            Base::Other | Base::Array => {}
        }
        if follows_plus {
            self.cut(piece, Edge::Start);
        }
    }

    /// `start` から後ろの、オブジェクトのキーか値だけを残す。前にたまったものは見ない。
    fn select(&mut self, start: usize, is_value: bool) {
        let added = self.pending.split_off(start.min(self.pending.len()));
        let kept = added.into_iter().filter(|one| one.is_value == is_value);
        self.pending.extend(kept.map(|one| Pending {
            is_value: false,
            ..one
        }));
    }

    /// オブジェクトの 1 つの組の終わり。
    fn end_entry(&mut self) {
        let Some(open) = self.open.last_mut() else {
            return;
        };
        if let Part::Value(start) = open.part {
            for pending in self.pending.iter_mut().skip(start) {
                pending.is_value = true;
            }
        }
        open.part = Part::Key;
    }

    /// 式の初めに戻る。
    fn restart(&mut self, start: usize) {
        if let Some(open) = self.open.last_mut() {
            open.branch = start;
            open.alternative = start;
            open.operand = start;
        }
        self.restart_piece(start);
    }

    fn restart_piece(&mut self, start: usize) {
        if let Some(open) = self.open.last_mut() {
            open.piece = start;
            open.state = State::Known;
            open.follows_plus = false;
            open.base = Base::Other;
            open.is_single = false;
        }
    }
}

/// 範囲の端。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// `items` の `from` から後ろの、`edge` の側の単語が、ほかの文字とつながっているものを切る。
///
/// `"btn btn-" + size` の `btn-` は、名前の一部しか分からない。空白で区切られた残りだけを残す。
/// 埋め込んだ式の中のものは、外側のものより前にあるとする。
pub fn cut<T: AsMut<ClassList>>(source: &str, items: &mut Vec<T>, from: usize, edge: Edge) {
    let mut kept = Vec::new();
    // 外側のものと、それを切った位置。
    let mut outer: Vec<(TextRange, u32)> = Vec::new();
    for mut item in items.drain(from.min(items.len())..).rev() {
        let list = item.as_mut();
        let range = list.range;
        while outer
            .pop_if(|(outer, _)| !outer.contains_range(range))
            .is_some()
        {}
        let touches = outer.last().is_none_or(|(_, at)| match edge {
            Edge::Start => range.end <= *at,
            Edge::End => range.start >= *at,
        });
        if !touches {
            kept.push(item);
            continue;
        }
        let space = space(list, source, edge);
        let at = space.unwrap_or(match edge {
            Edge::Start => range.end,
            Edge::End => range.start,
        });
        if !list.holes.is_empty() {
            outer.push((range, at));
        }
        if space.is_some() && list.shape == Shape::List {
            match edge {
                Edge::Start => list.range.start = at,
                Edge::End => list.range.end = at,
            }
            let range = list.range;
            list.holes.retain(|hole| range.contains_range(*hole));
            kept.push(item);
        }
    }
    items.extend(kept.into_iter().rev());
}

/// 式の外の、`edge` にいちばん近い空白。`edge` と反対の側の位置を返す。
fn space(list: &ClassList, source: &str, edge: Edge) -> Option<u32> {
    let is_space = |character: char| character.is_ascii_whitespace();
    let part = |index: usize| {
        let start = match index.checked_sub(1) {
            Some(before) => list.holes[before].end,
            None => list.range.start,
        };
        let end = list
            .holes
            .get(index)
            .map_or(list.range.end, |hole| hole.start);
        TextRange::new(start, end)
    };
    let at = |part: TextRange, at: usize| part.start + u32::try_from(at).unwrap_or(u32::MAX);
    let mut parts = 0..=list.holes.len();
    match edge {
        Edge::Start => parts.find_map(|index| {
            let part = part(index);
            Some(at(part, part.of(source).find(is_space)?))
        }),
        Edge::End => parts.rev().find_map(|index| {
            let part = part(index);
            Some(at(part, part.of(source).rfind(is_space)? + 1))
        }),
    }
}
