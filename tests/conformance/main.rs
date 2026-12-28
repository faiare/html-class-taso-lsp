//! LSP 3.18 への準拠。仕様の metaModel から作った入力を実行ファイルに送り、答えを仕様と照合する。
//!
//! 届いたメッセージの照合は `Client` がすべて行うので、ここではおもに、送る側の網羅と、型で表せない
//! 決まりを確かめる。照合は `tests/server.rs` のすべてのやり取りにも働く。
//!
//! 確かめていないもの:
//! - 単独の `\r` を行の終わりとすること。わざと従っていない（`src/server/position.rs`）。
//! - 読めないメッセージへの、番号が `null` の応答。`lsp-server` の型では送れない。
//! - 知らせに書かれた文字コードが UTF-8 でないときの誤り。`lsp-server` は `Content-Type` を読まない。

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::PathBuf;

use serde_json::{Value, json};

use client::rules::check_use;
use client::{Client, at, project, uri};
use taso_lsp_testing::{samples, spec};

#[allow(dead_code, reason = "一部の項目だけを使う")]
#[path = "../client/mod.rs"]
mod client;

const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const NOT_INITIALIZED: i64 = -32002;
const REQUEST_CANCELLED: i64 = -32800;

/// 宣言できる機能をすべて宣言する相手。
fn everything() -> Value {
    let mut capabilities = samples::of("ClientCapabilities", "file:///").swap_remove(0);
    // 名前は仕様で決まっていて、型からは作れない。
    capabilities["textDocument"]["completion"]["completionItem"]["resolveSupport"] =
        json!({"properties": ["documentation", "detail"]});
    capabilities
}

const CODE: &str = "<style>
.card { color: red }
</style>
<p class=\"card \">
";

fn sample(name: &str) -> (PathBuf, PathBuf) {
    let files = [("page.html", CODE), ("main.css", ".title { color: blue }")];
    let root = project(&format!("conformance_{name}"), &files);
    let path = root.join("page.html");
    (root, path)
}

/// `CODE` の、クラス名の後ろの空白の位置。
const INSIDE: (usize, usize) = (3, 15);

fn asks(client: &mut Client, method: &str, params: &Value) -> Value {
    let id = client.send(method, params);
    client.response(id)
}

fn params_of(message: &Value, uri: &str) -> Vec<Value> {
    match message["params"]["name"].as_str() {
        Some(name) => samples::of(name, uri),
        None => vec![Value::Null],
    }
}

/// 機能ごとの決まりに反するものを、見つけられること。型の照合は `taso-lsp-testing` が確かめている。
#[test]
fn the_rules_of_features_reject_mistakes() {
    let range = |start: u32, end: u32| {
        json!({
            "start": {"line": 0, "character": start}, "end": {"line": 0, "character": end},
        })
    };
    let edit = |start, end| json!({"range": range(start, end), "newText": ""});
    let nothing = json!({});
    for (method, params, result) in [
        (
            "textDocument/hover",
            json!({}),
            json!({"contents": {"kind": "markdown", "value": ""}}),
        ),
        (
            "textDocument/definition",
            json!({}),
            json!([{
                "targetUri": "file:///a", "targetRange": range(0, 1),
                "targetSelectionRange": range(0, 1),
            }]),
        ),
        (
            "textDocument/completion",
            json!({"position": {"line": 0, "character": 3}}),
            json!([{"label": "a", "textEdit": edit(0, 2)}]),
        ),
        (
            "textDocument/completion",
            json!({"position": {"line": 0, "character": 1}}),
            json!({"isIncomplete": false, "itemDefaults": {}, "items": []}),
        ),
    ] {
        let response = json!({"id": 1, "result": result});
        let checked = spec::check_response(method, &params, &response, &nothing, check_use);
        assert!(checked.is_err(), "{method}: {result}");
    }
}

/// 3.18 のどの項目を書いた `initialize` も受け取れること。
#[test]
fn every_form_of_initialize_is_accepted() {
    let (root, _) = sample("initialize");
    let all = samples::of("InitializeParams", &uri(&root));
    assert!(all.len() > 2);
    std::thread::scope(|scope| {
        for params in all {
            scope.spawn(move || {
                let mut client = Client::start();
                let answer = asks(&mut client, "initialize", &params);
                assert!(answer.get("error").is_none(), "{answer}: {params}");
                client.notify("initialized", &json!({}));
                client.finish();
            });
        }
    });
}

/// 宣言した要求には必ず答え、ほかは `MethodNotFound` で断る。
#[test]
fn announced_requests_are_answered_and_others_are_refused() {
    let (root, path) = sample("requests");
    let mut client = Client::start();
    let announced = client.initialize(&root, &everything())["capabilities"].clone();
    client.did_open(&path, CODE);
    let mut answered = BTreeSet::new();
    for request in spec::sent_by_clients("requests") {
        let method = request["method"].as_str().unwrap();
        if ["initialize", "shutdown"].contains(&method) {
            continue;
        }
        let provider = request["serverCapability"].as_str();
        let is_announced = provider.is_some_and(|path| spec::is_supported(&announced, path));
        for params in params_of(request, &uri(&path)) {
            let answer = asks(&mut client, method, &params);
            let code = &answer["error"]["code"];
            if is_announced {
                assert_ne!(*code, METHOD_NOT_FOUND, "{method}");
                assert_ne!(*code, INVALID_PARAMS, "{answer}: {params}");
                answered.insert(method);
            } else {
                assert_eq!(*code, METHOD_NOT_FOUND, "{method}: {answer}");
            }
        }
    }
    let expected = [
        "textDocument/completion",
        "textDocument/definition",
        "textDocument/hover",
    ];
    assert!(answered.iter().eq(&expected), "{answered:?}");

    let answer = asks(&mut client, "$/unknown", &json!({}));
    assert_eq!(answer["error"]["code"], METHOD_NOT_FOUND);
}

/// どの知らせも、読めないことがなく、応答も返さない。
#[test]
fn every_notification_is_read() {
    let (root, path) = sample("notifications");
    let mut client = Client::open(&root, &everything());
    let mut sent = 0;
    for notification in spec::sent_by_clients("notifications") {
        let method = notification["method"].as_str().unwrap();
        if method == "exit" {
            continue;
        }
        for params in params_of(notification, &uri(&path)) {
            client.notify(method, &params);
            sent += 1;
        }
    }
    assert!(sent > 100, "{sent}");
    client.notify("$/unknown", &json!({"a": 1}));
    // 応答が返れば、`Client` が待っていないものとして失敗する。
    client.did_open(&path, "");
    client.did_change(&path, &json!([{"text": CODE}]));
    assert!(client.completed(&path, INSIDE).is_some());
    let errors = client.finish();
    assert!(!errors.contains("cannot read"), "{errors}");
    assert!(!errors.contains("unreadable"), "{errors}");
}

/// 仕様の「Server lifecycle」。
#[test]
fn the_session_follows_the_lifecycle() {
    let (root, path) = sample("lifecycle");
    let mut client = Client::start();
    for request in spec::sent_by_clients("requests") {
        let method = request["method"].as_str().unwrap();
        if method != "initialize" {
            let params = params_of(request, &uri(&path)).swap_remove(0);
            let answer = asks(&mut client, method, &params);
            assert_eq!(answer["error"]["code"], NOT_INITIALIZED, "{method}");
        }
    }
    // `initialize` の前の知らせは捨てる。
    client.did_open(&path, CODE);
    client.initialize(&root, &json!({}));
    assert_eq!(client.completed(&path, INSIDE), None);
    client.did_open(&path, CODE);

    // `initialize` は 1 度だけ。断っても、話は続けられる。
    let asked = at(&path, INSIDE.0, INSIDE.1);
    let again = json!({"processId": null, "rootUri": null, "capabilities": {}});
    let id = client.send("textDocument/completion", &asked);
    client.send_as(&json!("again"), "initialize", &again);
    assert!(client.response(id).get("result").is_some());
    let refused = client.response_to(&json!("again"));
    assert_eq!(refused["error"]["code"], INVALID_REQUEST);
    assert!(client.completed(&path, INSIDE).is_some());

    client.request("shutdown", &Value::Null);
    let answer = asks(&mut client, "textDocument/completion", &asked);
    assert_eq!(answer["error"]["code"], INVALID_REQUEST);
    client.notify("exit", &Value::Null);
    assert_eq!(client.exit_code(), Some(0));

    // `initialize` がなくても `exit` で終わる。`shutdown` がなければ 1。
    let mut client = Client::start();
    client.notify("exit", &Value::Null);
    assert_eq!(client.exit_code(), Some(1));
}

/// 番号は整数でも文字列でもよく、`1` と `"1"` は別のもの。
#[test]
fn ids_are_returned_as_they_were_sent() {
    let (root, path) = sample("ids");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, CODE);
    let asked = at(&path, INSIDE.0, INSIDE.1);
    let ids = [
        json!(1000),
        json!("1000"),
        json!(-1),
        json!(""),
        json!("あ"),
    ];
    for id in &ids {
        client.send_as(id, "textDocument/completion", &asked);
    }
    let mut left = ids.to_vec();
    while !left.is_empty() {
        let answer = client.receive();
        assert!(answer.get("result").is_some(), "{answer}");
        let at = left.iter().position(|id| *id == answer["id"]).unwrap();
        left.remove(at);
    }

    // 取り消しは、文字列の番号でもできる。取り消されても、必ず応える。
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, CODE);
    client.send_as(&json!("7"), "textDocument/completion", &asked);
    client.notify("$/cancelRequest", &json!({"id": 7}));
    client.notify("$/cancelRequest", &json!({"id": "7"}));
    let answer = client.receive();
    assert_eq!(answer["id"], "7");
    let is_answered = answer.get("result").is_some();
    assert!(
        is_answered || answer["error"]["code"] == REQUEST_CANCELLED,
        "{answer}"
    );
}

/// 仕様の「Header Part」。
#[test]
fn headers_are_read_as_specified() {
    let (root, path) = sample("headers");
    let mut client = Client::open(&root, &json!({}));
    for (n, header) in [
        "Content-Length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n",
        // 前の版の書き方。
        "Content-Type: application/vscode-jsonrpc; charset=utf8\r\nContent-Length: {}\r\n\r\n",
        // HTTP と同じく、名前の大文字と小文字は区別しない。
        "content-length: {}\r\n\r\n",
    ]
    .into_iter()
    .enumerate()
    {
        // 長さは、文字でなくバイトで数える。
        let text = format!("<!-- あ😀 -->\n<style>.c{n} {{}}</style><p class=''>");
        let opened = json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
            "textDocument": {"uri": uri(&path), "languageId": "html", "version": n, "text": text},
        }})
        .to_string();
        let header = header.replace("{}", &opened.len().to_string());
        let message = [header.as_bytes(), opened.as_bytes()].concat();
        // 途中で切れて届いても読める。
        for part in message.chunks(7) {
            client.input.write_all(part).unwrap();
            client.input.flush().unwrap();
        }
        let column = text.lines().nth(1).unwrap().len() - 2;
        let expected = vec![format!("c{n}"), "title".to_owned()];
        assert_eq!(client.completed(&path, (1, column)), Some(expected));
    }
}
