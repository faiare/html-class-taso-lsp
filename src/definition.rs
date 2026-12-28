//! クラスの宣言されている所。

use std::path::{Path, PathBuf};

use crate::index::Index;
use crate::page::Page;
use crate::styles::Class;
use crate::text::TextRange;

/// 宣言の 1 つ。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    /// セレクターの中の名前。
    pub range: TextRange,
    /// 規則の全体。
    pub rule: TextRange,
}

/// 指したクラスと、その宣言。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointed {
    /// `class` の値の中の、書かれた範囲。
    pub range: TextRange,
    /// 同じファイルの `<style>` のものが先。
    pub places: Vec<Place>,
}

/// カーソル `offset` のクラスの宣言。クラス名の上でないか、宣言がなければ `None`。
#[must_use]
pub fn declarations(index: &Index, path: &Path, page: &Page, offset: u32) -> Option<Pointed> {
    let list = page.list_at(offset)?;
    let words = list.words(&page.source);
    let word = words.into_iter().find(|word| word.range.touches(offset))?;
    let place = |path: &Path, class: &Class| Place {
        path: path.to_owned(),
        range: class.range,
        rule: class.rule,
    };
    let is_same = |class: &Class| *class.name == *word.name;
    let own = page.own_classes().iter().filter(|class| is_same(class));
    let own = own.map(|class| place(path, class));
    let shared = index.classes(path).filter(|found| is_same(found.class));
    let shared = shared.map(|found| place(found.path, found.class));
    let places: Vec<_> = own.chain(shared).collect();
    (!places.is_empty()).then_some(Pointed {
        range: word.range,
        places,
    })
}
