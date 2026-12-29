//! クラスの宣言されている所。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::classes::Word;
use crate::index::Index;
use crate::page::{Page, Use};
use crate::styles::Class;
use crate::text::TextRange;

/// 挙げる宣言の数の上限。
const MAX_PLACES: usize = 100;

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
    /// 同じファイルの `<style>` のもの、近くのファイルのもの、読み込まれているだけのファイルのものの順。
    /// 1 つの規則に何度も現れるものは、初めの 1 つだけ。
    pub places: Vec<Place>,
    /// [`MAX_PLACES`] を超えて、挙げなかった数。
    pub omitted: usize,
}

/// カーソル `offset` のクラスの名前と、何のために書いたか。
#[must_use]
pub fn word_at(page: &Page, offset: u32) -> Option<(Word<'_>, Use<'_>)> {
    let (list, used_for) = page.list_at(offset)?;
    let words = list.words(&page.source);
    let word = words.into_iter().find(|word| word.range.touches(offset))?;
    Some((word, used_for))
}

/// カーソル `offset` のクラスの宣言。クラス名の上でないか、宣言がなければ `None`。
#[must_use]
pub fn declarations(index: &Index, path: &Path, page: &Page, offset: u32) -> Option<Pointed> {
    let (word, used_for) = word_at(page, offset)?;
    let is_same = |class: &Class| *class.name == *word.name;
    let mut rules = HashSet::new();
    let found = index
        .usable(path, page, used_for)
        .map(|(declared, class)| (declared.unwrap_or(path), class))
        .filter(|(_, class)| is_same(class))
        .filter(|(path, class)| rules.insert((*path, class.rule)));
    let mut places = Vec::new();
    let mut omitted = 0;
    for (path, class) in found {
        if places.len() == MAX_PLACES {
            omitted += 1;
            continue;
        }
        places.push(Place {
            path: path.to_owned(),
            range: class.range,
            rule: class.rule,
        });
    }
    (!places.is_empty()).then_some(Pointed {
        range: word.range,
        places,
        omitted,
    })
}
