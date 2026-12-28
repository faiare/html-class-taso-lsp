//! LSP の位置と、ソースの範囲（[`TextRange`]）の変換。
//!
//! 数え方は [`taso_lsp_base::position`] が決める。ここでは、範囲の型だけを合わせる。

use lsp_types::{Position, PositionEncodingKind, Range, TextDocumentContentChangeEvent};
use serde_json::Value;
use taso_lsp_base::position as base;
use taso_lsp_base::text::Text;
use taso_lsp_base::transport::Marked;

use crate::text::TextRange;

/// 列の数え方。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Encoding(base::Encoding);

impl Encoding {
    /// `accepted` は、相手の宣言した `positionEncodings`。
    pub fn choose(accepted: &Value) -> Self {
        Self(base::Encoding::choose(accepted))
    }

    pub fn kind(self) -> PositionEncodingKind {
        self.0.kind()
    }

    /// 行や列が足りなければ行末か末尾に、文字の途中ならその文字の先頭に丸める。
    pub fn offset(self, text: &str, position: Position) -> usize {
        self.0.offset(text, position)
    }

    /// [`Self::offset`] を、ソースの範囲と比べられる形にしたもの。
    pub fn at(self, text: &str, position: Position) -> u32 {
        u32::try_from(self.offset(text, position)).unwrap_or(u32::MAX)
    }

    pub fn range(self, source: &[u8], range: TextRange) -> Range {
        self.0.range(source, bytes(range))
    }

    /// 1 つのソースの、多くの範囲をまとめて変換する。
    pub fn positions(
        self,
        source: &[u8],
        ranges: impl IntoIterator<Item = TextRange>,
    ) -> Positions {
        let ends = ranges.into_iter().map(bytes);
        let ends = ends.flat_map(|range| [range.start, range.end]);
        Positions(base::Positions::new(self.0, source, ends))
    }

    /// `didChange` の変更を、順に当てる。`marked` は、その知らせと一緒に読んだもの。
    pub fn apply(
        self,
        text: &mut Text,
        changes: &[TextDocumentContentChangeEvent],
        marked: &Marked,
    ) {
        text.apply(self.0, changes, marked);
    }
}

/// [`Encoding::positions`] に渡した範囲の、変換したもの。
pub struct Positions(base::Positions);

impl Positions {
    pub fn range(&self, range: TextRange) -> Range {
        self.0.range(bytes(range))
    }
}

fn bytes(range: TextRange) -> std::ops::Range<usize> {
    range.start as usize..range.end as usize
}
