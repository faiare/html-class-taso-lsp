//! 実行ファイルと話して、機能がつながっていることを確かめる。

use std::fs;

use serde_json::json;

use client::{Client, place, project, uri, write_file};

#[allow(dead_code, reason = "一部だけを使う")]
mod client;

/// `needle` の終わりの位置。
fn after(text: &str, needle: &str) -> (usize, usize) {
    let (line, column) = place(text, needle);
    (line, column + needle.encode_utf16().count())
}

#[test]
fn classes_of_stylesheets_are_completed_explained_and_found() {
    let page = "<style>.card-own { color: red }</style>\n<p class=\"card-ti\">card</p>\n";
    let css = "/* あ */ .card-title,\n.other { color: blue }\n";
    let root = project("classes", &[("page.html", page), ("css/main.css", css)]);
    let path = root.join("page.html");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, page);
    let labels = client.completed(&path, after(page, "\"card-"));
    assert_eq!(labels.unwrap(), ["card-own", "card-title"]);
    // クラス名の外には、答えない。
    assert_eq!(client.completed(&path, after(page, ">card")), None);

    let page = page.replace("card-ti", "card-title");
    client.did_change(&path, &json!([{"text": page}]));
    let place = after(&page, "class=\"card");
    assert_eq!(client.defined(&path, place), [("main.css".to_owned(), 0)]);
    assert_eq!(
        client.hover(&path, place),
        css["/* あ */ ".len()..].trim_end()
    );
    client.finish();
}

#[test]
fn edited_and_deleted_stylesheets_are_followed() {
    let page = "<p class=''>";
    let root = project("followed", &[("page.html", page), ("a.css", ".one {}")]);
    let (path, css) = (root.join("page.html"), root.join("a.css"));
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, page);
    let inside = after(page, "'");
    assert_eq!(client.completed(&path, inside).unwrap(), ["one"]);
    // 保存していない編集も使う。
    client.did_open_as("css", &css, ".two {}");
    assert_eq!(client.completed(&path, inside).unwrap(), ["two"]);
    client.did_close(&css);
    assert_eq!(client.completed(&path, inside).unwrap(), ["one"]);
    write_file(&css, ".three {}");
    client.file_changed(&css, 2);
    assert_eq!(client.completed(&path, inside).unwrap(), ["three"]);
    fs::remove_file(&css).unwrap();
    client.file_changed(&css, 3);
    assert_eq!(client.completed(&path, inside).unwrap(), [""; 0]);
    client.finish();
}

#[test]
fn folders_are_added_and_removed() {
    let page = "<p class=''>";
    let root = project(
        "folders",
        &[
            ("a/page.html", page),
            ("a/a.css", ".a {}"),
            ("b/b.css", ".b {}"),
        ],
    );
    let path = root.join("a/page.html");
    let mut client = Client::open(
        &root.join("b"),
        &json!({"workspace": {"workspaceFolders": true}}),
    );
    client.did_open(&path, page);
    let inside = after(page, "'");
    assert_eq!(client.completed(&path, inside).unwrap(), [""; 0]);
    let folder = json!({"uri": uri(&root.join("a")), "name": "a"});
    client.notify(
        "workspace/didChangeWorkspaceFolders",
        &json!({"event": {"added": [folder], "removed": []}}),
    );
    assert_eq!(client.completed(&path, inside).unwrap(), ["a"]);
    client.finish();
}
