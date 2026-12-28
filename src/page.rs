//! 1 つのファイルの内容と、そこから分かること。

use std::sync::{Arc, OnceLock};

use crate::classes::{self, ClassList};
use crate::language::Language;
use crate::styles::{self, Class};

/// 開いている文書の内容。変わらない。
#[derive(Debug)]
pub struct Page {
    pub source: Arc<str>,
    pub language: Language,
    lists: OnceLock<Vec<ClassList>>,
    own: OnceLock<Vec<Class>>,
}

impl Page {
    #[must_use]
    pub fn new(source: impl Into<Arc<str>>, language: Language) -> Self {
        Self {
            source: source.into(),
            language,
            lists: OnceLock::new(),
            own: OnceLock::new(),
        }
    }

    /// クラス名の書かれた範囲。初めて尋ねられたときに読む。
    pub fn lists(&self) -> &[ClassList] {
        self.lists.get_or_init(|| match self.language {
            Language::Host(host) => classes::lists(&self.source, host),
            Language::Style(_) => Vec::new(),
        })
    }

    /// `<style>` の宣言するクラス。このファイルの中だけで使える。
    pub fn own_classes(&self) -> &[Class] {
        self.own.get_or_init(|| match self.language {
            Language::Host(host) => styles::embedded(&self.source, host),
            Language::Style(_) => Vec::new(),
        })
    }

    /// カーソル `offset` のある、クラス名の範囲。
    #[must_use]
    pub fn list_at(&self, offset: u32) -> Option<&ClassList> {
        classes::at(self.lists(), offset)
    }
}
