//! 文書についての要求の、読み取りと答え。
//!
//! 機能を足すときは、[`Kind`] に種類を、[`read`] に読み取りを、[`Query::answer`] に答えを足し、
//! `capabilities.rs` で知らせる。答えの中身は、機能ごとのファイルに書く。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lsp_server::{ErrorCode, ResponseError};
use lsp_types::request::{Completion, GotoDefinition, HoverRequest, Request};
use lsp_types::{Position, TextDocumentPositionParams, Uri};
use serde_json::Value;
use taso_lsp_base::text::Text;

use super::position::Encoding;
use super::{completion, definition, hover, uri};
use crate::index::Index;
use crate::language::Language;
use crate::locale::Locale;
use crate::page::Page;
use crate::project;
use crate::tailwind::Question;

/// 開いているファイル。
#[derive(Clone)]
pub struct Document {
    /// 相手の書いたままの URI。
    pub uri: Uri,
    /// 相手の付けた版。
    pub version: i32,
    /// `page` の読んだ内容と、その中の片側だけの文字。編集は、これに当てる。
    pub text: Arc<Text>,
    pub page: Arc<Page>,
}

/// ある時点の状態。変わらないので、別のスレッドに渡せる。
#[derive(Clone, Default)]
pub struct Snapshot {
    pub index: Arc<Index>,
    /// 名前は [`uri::opened`] で決める。
    pub documents: Arc<HashMap<PathBuf, Document>>,
}

impl Snapshot {
    /// 文書の名前。扱わない文書なら `None`。
    pub fn path(&self, uri: &Uri) -> Option<PathBuf> {
        let path = uri::name(uri, |name| self.documents.contains_key(name))?;
        Language::of(&path).is_some().then_some(path)
    }

    /// 開いている文書の内容。
    pub fn page(&self, path: &Path) -> Option<Arc<Page>> {
        Some(self.documents.get(path)?.page.clone())
    }

    /// ファイルの中身。開いている文書は、ディスクでなくその内容を返す。
    pub fn text(&self, path: &Path) -> Option<Arc<str>> {
        match self.documents.get(path) {
            Some(document) => Some(document.page.source.clone()),
            None => project::read(path).map(Into::into),
        }
    }

    /// 文書の、相手に伝える URI。開いていれば、相手の書いたままのもの。
    pub fn uri(&self, path: &Path) -> Option<Uri> {
        match self.documents.get(path) {
            Some(document) => Some(document.uri.clone()),
            None => uri::from_path(path),
        }
    }

    /// 開いている文書の、クラス名を書く位置か。
    fn is_inside(&self, path: &Path, position: Position, encoding: Encoding) -> bool {
        self.page(path).is_some_and(|page| {
            let offset = encoding.at(&page.source, position);
            page.list_at(offset).is_some()
        })
    }
}

/// 相手の受け取れるもの。`initialize` で決まる。
#[derive(Clone, Copy)]
pub struct Client {
    /// 利用者に見せる文の言語。
    pub locale: Locale,
    pub encoding: Encoding,
    /// 定義を `LocationLink` で受け取る。
    pub definition_links: bool,
    /// ホバーを Markdown で受け取る。
    pub markdown: bool,
    /// 補完の候補の右に、何のクラスかを見せられる。
    pub label_details: bool,
}

impl Kind {
    fn position(self) -> Position {
        let (Self::Completion(position) | Self::Definition(position) | Self::Hover(position)) =
            self;
        position
    }
}

impl Client {
    /// `params` は、`initialize` のパラメーターの、届いたままの形。
    pub fn new(params: &Value) -> Self {
        let capabilities = &params["capabilities"];
        let document = &capabilities["textDocument"];
        Self {
            locale: locale(params),
            encoding: Encoding::choose(&capabilities["general"]["positionEncodings"]),
            definition_links: document["definition"]["linkSupport"] == true,
            // 形式は、相手の望む順に並んでいる。
            markdown: document["hover"]["contentFormat"][0] == "markdown",
            label_details: document["completion"]["completionItem"]["labelDetailsSupport"] == true,
        }
    }
}

/// `initialize` のパラメーターに書かれた、相手の画面の言語。
pub fn locale(params: &Value) -> Locale {
    params["locale"]
        .as_str()
        .map(Locale::of)
        .unwrap_or_default()
}

/// 尋ねられたこと。
#[derive(Clone, Copy)]
pub enum Kind {
    Completion(Position),
    Definition(Position),
    Hover(Position),
}

#[derive(Clone)]
pub struct Query {
    pub kind: Kind,
    /// 尋ねられた文書。
    pub path: PathBuf,
}

/// 要求を読んだ結果。
pub enum Asked {
    Query(Query),
    /// 調べるまでもなく決まった答え。扱わない文書など。
    Known(Value),
}

/// 要求を読む。扱わない要求なら `None`。
pub fn read(
    method: &str,
    params: Value,
    snapshot: &Snapshot,
) -> Option<Result<Asked, ResponseError>> {
    let kind = match method {
        Completion::METHOD => Kind::Completion,
        GotoDefinition::METHOD => Kind::Definition,
        HoverRequest::METHOD => Kind::Hover,
        _ => return None,
    };
    // 位置だけを使い、ほかの項目は読まない。
    let params: TextDocumentPositionParams = match serde_json::from_value(params) {
        Ok(params) => params,
        Err(cause) => return Some(Err(error(ErrorCode::InvalidParams, &cause.to_string()))),
    };
    let path = snapshot.path(&params.text_document.uri);
    let path = path.filter(|path| snapshot.documents.contains_key(path));
    Some(Ok(match path {
        Some(path) => Asked::Query(Query {
            kind: kind(params.position),
            path,
        }),
        None => Asked::Known(Value::Null),
    }))
}

pub fn error(code: ErrorCode, message: &str) -> ResponseError {
    ResponseError {
        code: code as i32,
        message: message.into(),
        data: None,
    }
}

/// 結果の JSON。別のスレッドで文字列にしておき、メインループを待たせない。
pub struct Answer(pub String);

/// 答えを作った結果。
pub enum Outcome {
    Ready(Answer),
    /// 索引を待つ。
    Waits,
    /// Tailwind に尋ねてから、仕上げる。
    Asks(Question, Box<hover::Draft>),
}

impl From<Value> for Answer {
    fn from(value: Value) -> Self {
        Self(value.to_string())
    }
}

impl Query {
    /// 答えを作る。索引が要るのに `has_index` でなければ [`Outcome::Waits`]。
    ///
    /// `cancelled` が立っていれば、答えは捨てられるので、作らない。
    pub fn answer(
        &self,
        snapshot: &Snapshot,
        client: Client,
        has_index: bool,
        cancelled: &AtomicBool,
    ) -> Outcome {
        let path = &self.path;
        let is_cancelled = cancelled.load(Ordering::Relaxed);
        let found = if is_cancelled
            || !snapshot.is_inside(path, self.kind.position(), client.encoding)
        {
            Value::Null
        } else if !has_index {
            return Outcome::Waits;
        } else {
            match self.kind {
                Kind::Completion(position) => completion::answer(snapshot, path, position, client),
                Kind::Definition(position) => definition::answer(snapshot, path, position, client),
                Kind::Hover(position) => match hover::draft(snapshot, path, position, client) {
                    None => Value::Null,
                    Some(mut draft) => match draft.question() {
                        Some(question) => return Outcome::Asks(question, Box::new(draft)),
                        None => draft.finish(None),
                    },
                },
            }
        };
        Outcome::Ready(found.into())
    }
}
