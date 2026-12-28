//! `initialize` への答え。相手が宣言していない機能は書かない。

use lsp_types::TextDocumentSyncKind;
use serde_json::{Value, json};

use super::query::Client;
use super::{completion, folders};

/// `has_folders` は、作業フォルダーを相手が扱うか。
///
/// `lsp-types` の型は、使わない機能の書き出しまで実行ファイルに入るので、JSON を組み立てる。
pub fn initialize_result(client: Client, has_folders: bool) -> Value {
    let mut capabilities = json!({
        "positionEncoding": client.encoding.kind(),
        "textDocumentSync": {
            "openClose": true,
            "change": TextDocumentSyncKind::INCREMENTAL,
        },
        "completionProvider": completion::options(),
        "definitionProvider": true,
        "hoverProvider": true,
    });
    if has_folders {
        capabilities["workspace"] = json!({ "workspaceFolders": folders::options() });
    }
    json!({
        "capabilities": capabilities,
        "serverInfo": {
            "name": env!("CARGO_PKG_NAME"),
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}
