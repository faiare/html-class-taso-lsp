//! 開いている文書の内容と、その中のクラス名の書かれた範囲と、宣言したクラス。

use std::sync::{Arc, OnceLock};

use crate::classes::{self, ClassList, Escape, Shape};
use crate::language::Language;
use crate::styles::{self, Applied, Class, Sheet, Style};

/// クラス名を、何のために書くか。
#[derive(Clone, Copy, Debug)]
pub enum Use<'a> {
    /// `class` の値など。
    Class,
    /// 中の `@apply`。
    Apply(&'a Style),
}

/// 開いている文書の内容。変わらない。
#[derive(Debug)]
pub struct Page {
    pub source: Arc<str>,
    pub language: Language,
    lists: OnceLock<Vec<ClassList>>,
    styles: OnceLock<Vec<Style>>,
}

impl Page {
    #[must_use]
    pub fn new(source: impl Into<Arc<str>>, language: Language) -> Self {
        Self {
            source: source.into(),
            language,
            lists: OnceLock::new(),
            styles: OnceLock::new(),
        }
    }

    /// `class` の値などの範囲。初めて尋ねられたときに読む。
    pub fn lists(&self) -> &[ClassList] {
        self.lists.get_or_init(|| match self.language {
            Language::Host(host) => classes::lists(&self.source, host),
            Language::Style(_) => Vec::new(),
        })
    }

    /// 中のスタイルシート。スタイルシートなら、全体の 1 つ。索引を作るときと合わせて、1 度だけ読む。
    pub fn styles(&self) -> &[Style] {
        self.styles.get_or_init(|| match self.language {
            Language::Host(host) => styles::embedded(&self.source, host),
            Language::Style(syntax) => vec![Style::whole(&self.source, syntax)],
        })
    }

    /// スタイルシートの要約。ほかの言語のファイルなら空。
    #[must_use]
    pub fn sheet(&self) -> Arc<Sheet> {
        match (self.language, self.styles()) {
            (Language::Style(_), [style]) => style.sheet.clone(),
            _ => Arc::default(),
        }
    }

    /// `used_for` に書ける、このファイルの中で宣言したクラス。
    ///
    /// `<style>` は 1 つずつ別のスタイルシートになるので、`@apply` に書けるのは、同じ `<style>` のものだけ。
    pub fn own_classes<'a>(&'a self, used_for: Use<'a>) -> impl Iterator<Item = &'a Class> {
        let styles = match (used_for, self.language) {
            (Use::Apply(style), _) => std::slice::from_ref(style),
            (Use::Class, Language::Host(_)) => self.styles(),
            // 索引にある。
            (Use::Class, Language::Style(_)) => &[],
        };
        let is_apply = matches!(used_for, Use::Apply(_));
        let styles = styles.iter();
        let styles = styles.filter(move |style| is_apply || !style.block.is_module);
        styles.flat_map(|style| &style.sheet.classes)
    }

    /// カーソル `offset` のある、クラス名の範囲。
    #[must_use]
    pub fn list_at(&self, offset: u32) -> Option<(ClassList, Use<'_>)> {
        if let Some(list) = classes::at(self.lists(), offset) {
            return Some((list.clone(), Use::Class));
        }
        if !self.may_be_applied(offset) {
            return None;
        }
        let is_near = |style: &&Style| style.block.range.touches(offset);
        self.styles().iter().filter(is_near).find_map(|style| {
            let applied = style.applied.iter();
            let mut lists = applied.filter(|one| one.range.touches(offset)).map(list);
            let list = lists.find(|list| list.touches(offset))?;
            Some((list, Use::Apply(style)))
        })
    }

    /// 打つたびに尋ねられるので、`@apply` の外では、できるだけ全体を読まない。
    fn may_be_applied(&self, offset: u32) -> bool {
        match self.language {
            _ if self.styles.get().is_some() => true,
            Language::Style(syntax) => styles::may_be_applied(&self.source, syntax, offset),
            Language::Host(_) => {
                let before = self.source.get(..offset as usize);
                before.is_some_and(|before| before.contains("@apply"))
            }
        }
    }
}

fn list(applied: &Applied) -> ClassList {
    ClassList {
        range: applied.range,
        holes: applied.holes.clone(),
        shape: Shape::List,
        escape: Escape::None,
    }
}
