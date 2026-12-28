//! 1 つのファイルの内容と、そこから分かること。

use std::sync::{Arc, OnceLock};

use crate::classes::{self, ClassList, Escape, Shape};
use crate::language::Language;
use crate::styles::{self, Class};

/// クラス名を、何のために書くか。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// `class` の値など。
    Class,
    /// スタイルシートの `@apply`。
    Apply,
}

/// 開いている文書の内容。変わらない。
#[derive(Debug)]
pub struct Page {
    pub source: Arc<str>,
    pub language: Language,
    lists: OnceLock<Vec<ClassList>>,
    applied: OnceLock<Vec<ClassList>>,
    own: OnceLock<Vec<Class>>,
}

impl Page {
    #[must_use]
    pub fn new(source: impl Into<Arc<str>>, language: Language) -> Self {
        Self {
            source: source.into(),
            language,
            lists: OnceLock::new(),
            applied: OnceLock::new(),
            own: OnceLock::new(),
        }
    }

    /// `class` の値などの範囲。初めて尋ねられたときに読む。
    pub fn lists(&self) -> &[ClassList] {
        self.lists.get_or_init(|| match self.language {
            Language::Host(host) => classes::lists(&self.source, host),
            Language::Style(_) => Vec::new(),
        })
    }

    /// `@apply` の範囲。
    fn applied(&self) -> &[ClassList] {
        self.applied.get_or_init(|| {
            let found = match self.language {
                Language::Host(host) => styles::embedded_applied(&self.source, host),
                Language::Style(syntax) => styles::applied(&self.source, syntax),
            };
            let lists = found.into_iter().map(|applied| ClassList {
                range: applied.range,
                holes: applied.holes,
                shape: Shape::List,
                escape: Escape::None,
            });
            lists.collect()
        })
    }

    /// このファイルの中で宣言したクラス。`<style>` のものは、このファイルの中だけで使える。
    pub fn own_classes(&self) -> &[Class] {
        self.own.get_or_init(|| match self.language {
            Language::Host(host) => styles::embedded(&self.source, host),
            Language::Style(syntax) => styles::read(&self.source, syntax).classes,
        })
    }

    /// カーソル `offset` のある、クラス名の範囲。
    #[must_use]
    pub fn list_at(&self, offset: u32) -> Option<(&ClassList, Use)> {
        let class = classes::at(self.lists(), offset).map(|list| (list, Use::Class));
        class.or_else(|| Some((classes::at(self.applied(), offset)?, Use::Apply)))
    }
}
