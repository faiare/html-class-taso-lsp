//! 実行ファイルと話して、機能がつながっていることを確かめる。

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use client::{Client, at, place, project, uri, write_file};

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
    let rule = css["/* あ */ ".len()..].trim_end();
    assert_eq!(
        client.hover(&path, place),
        format!("/* css/main.css:1 */\n{rule}")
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

#[test]
fn only_what_is_used_is_announced() {
    let root = project("announced", &[]);
    let mut client = Client::start();
    let result = client.initialize(&root, &json!({}));
    assert_eq!(result["serverInfo"]["name"], "html-class-taso-lsp");
    let announced = &result["capabilities"];
    assert_eq!(announced["positionEncoding"], "utf-16");
    assert!(announced["workspace"].get("workspaceFolders").is_none());
    assert!(announced["textDocumentSync"].get("save").is_none());

    let mut client = Client::start();
    let declared = json!({
        "general": {"positionEncodings": ["utf-16", "utf-8"]},
        "workspace": {"workspaceFolders": true},
        "textDocument": {"synchronization": {"didSave": true}},
    });
    let result = client.initialize(&root, &declared);
    let announced = &result["capabilities"];
    assert_eq!(announced["positionEncoding"], "utf-8");
    assert_eq!(announced["textDocumentSync"]["save"], true);
    let folders = &announced["workspace"]["workspaceFolders"];
    assert_eq!(folders["supported"], true);
}

/// 編集した後の位置で、すぐに尋ねる。
#[test]
fn edits_are_applied_in_order() {
    let root = project("edits", &[("a.css", ".one {} .other {}")]);
    let path = root.join("a.html");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, "<!-- あ😀 -->\n<p class=''>\n");
    let range = |line: u32, start: u32, end: u32| {
        json!({
            "start": {"line": line, "character": start}, "end": {"line": line, "character": end},
        })
    };
    client.did_change(
        &path,
        &json!([
            {"range": range(1, 10, 10), "text": "on"},
            {"range": range(0, 5, 8), "text": "b\n\n"},
        ]),
    );
    assert_eq!(client.completed(&path, (3, 12)).unwrap(), ["one"]);
}

/// 絵文字の片側だけを消した途中などで、JavaScript のエディターは、対のないサロゲートを送る。
#[test]
fn unpaired_surrogates_do_not_lose_an_edit() {
    let root = project("surrogates", &[("a.css", ".one {} .two {}")]);
    let path = root.join("a.html");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, "<p title='😀' class='o'>");
    let uri = uri(&path);
    // 絵文字は、列 10 と 11。
    client.write(&format!(
        r#"{{"jsonrpc":"2.0","method":"textDocument/didChange","params":{{"textDocument":{{"uri":"{uri}","version":2}},"contentChanges":[{{"range":{{"start":{{"line":0,"character":10}},"end":{{"line":0,"character":12}}}},"text":"\ud83d"}},{{"range":{{"start":{{"line":0,"character":20}},"end":{{"line":0,"character":21}}}},"text":"t"}}]}}}}"#
    ));
    assert_eq!(client.completed(&path, (0, 21)).unwrap(), ["two"]);
    client.finish();
}

/// ほかの言語に埋め込まれたクラス名を、書かれた所の決まりで読み書きする。
#[test]
fn every_host_language_is_completed_and_followed() {
    let css = ".card { &-title { a: b } }\n.it\\'s-\\&-\\$x { a: b }\n";
    let root = project("hosts", &[("a.scss", css)]);
    let mut client = Client::open(&root, &json!({}));
    for (name, language, source, written) in [
        ("a.html", "html", "<p class=\"$\">", "it&#39;s-&#38;-$x"),
        ("b.html", "html", "<p class=$>", "it&#39;s-&#38;-$x"),
        (
            "a.vue",
            "vue",
            "<template><p :class=\"['$']\"/></template>",
            "it\\&#39;s-&#38;-$x",
        ),
        (
            "b.vue",
            "vue",
            "<template><p :class=\"{ '$': on }\"/></template>",
            "it\\&#39;s-&#38;-$x",
        ),
        ("a.svelte", "svelte", "<p class={['$']}>", "it\\'s-&-$x"),
        ("a.astro", "astro", "<p class:list={['$']}/>", "it\\'s-&-$x"),
        (
            "a.tsx",
            "typescriptreact",
            "<p className={on ? '$' : ''}/>;",
            "it\\'s-&-$x",
        ),
        (
            "b.tsx",
            "typescriptreact",
            "<p className=\"$\"/>;",
            "it&#39;s-&#38;-$x",
        ),
        (
            "a.ts",
            "typescript",
            "cva('', { variants: { size: { sm: '$' } } });",
            "it\\'s-&-$x",
        ),
        (
            "b.ts",
            "typescript",
            "twMerge('a', on && '$');",
            "it\\'s-&-$x",
        ),
        (
            "a.blade.php",
            "blade",
            "<p @class(['$' => $on])>",
            "it\\'s-&-$x",
        ),
        (
            "a.php",
            "php",
            "<p class=\"<?= $on ? '' : '' ?> $\">",
            "it&#39;s-&#38;-$x",
        ),
    ] {
        let path = root.join(name);
        // カーソルは、最後の、引用符か空白か `=` の後ろの `$`。
        let at_mark = source.rfind('$').unwrap();
        let mark = ["'$'", "\"$\"", "=$>", " $\""]
            .iter()
            .find_map(|part| source.find(part));
        let mark = mark.map_or(at_mark, |at| at + 1);
        let (before, after) = (&source[..mark], &source[mark + 1..]);
        client.did_open_as(language, &path, &format!("{before}{after}"));
        let column = before.encode_utf16().count();
        let found = client.request("textDocument/completion", &at(&path, 0, column));
        let items = found["items"]
            .as_array()
            .unwrap_or_else(|| panic!("{name}: {found}"));
        let texts: Vec<_> = items
            .iter()
            .map(|item| &item["textEdit"]["newText"])
            .collect();
        assert_eq!(texts, ["card", "card-title", written], "{name}");
        // 書いたものは、同じクラスに読み戻せる。
        for (text, line) in [("card-title", 0), (written, 1)] {
            client.did_change(&path, &json!([{"text": format!("{before}{text}{after}")}]));
            let place = (0, column + 2);
            assert_eq!(
                client.defined(&path, place),
                [("a.scss".to_owned(), line)],
                "{name}"
            );
        }
        assert!(
            client.hover(&path, (0, column + 2)).contains("a: b"),
            "{name}"
        );
    }
    client.finish();
}

#[test]
fn origins_are_shown_where_the_client_can_show_them() {
    let page = "<p class=''>";
    let root = project("origins", &[("page.html", page), ("css/a.css", ".one {}")]);
    let path = root.join("page.html");
    let labels = json!({"completion": {"completionItem": {"labelDetailsSupport": true}}});
    for (declared, name, expected) in [
        (json!({}), "detail", json!("css/a.css")),
        (
            json!({"textDocument": labels}),
            "labelDetails",
            json!({"description": "css/a.css"}),
        ),
    ] {
        let mut client = Client::open(&root, &declared);
        client.did_open(&path, page);
        let found = client.request("textDocument/completion", &at(&path, 0, 10));
        assert_eq!(found["items"][0][name], expected);
    }
}

#[test]
fn nested_rules_are_shown_in_their_blocks() {
    let page = "<p class='card'>";
    let css = "@media print {\n  .x {}\n  .card {\n    a: b;\n  }\n}\n";
    let others: String = (0..6).map(|at| format!(".card {{ z: {at} }}\n")).collect();
    let root = project(
        "nested",
        &[("page.html", page), ("a.css", css), ("z.css", &others)],
    );
    let path = root.join("page.html");
    let expected = "/* a.css:3 */\n@media print {\n  .card {\n    a: b;\n  }\n}";
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, page);
    let shown = client.hover(&path, (0, 12));
    assert!(shown.starts_with(expected), "{shown}");
    assert!(shown.contains("/* z.css:4 */"), "{shown}");
    assert!(shown.ends_with("\n\nほかに 2 か所"), "{shown}");

    let markdown = json!({"textDocument": {"hover": {"contentFormat": ["markdown"]}}});
    let mut client = Client::start();
    client.initialize_in(Some("en"), &root, &markdown);
    client.did_open(&path, page);
    let shown = client.hover(&path, (0, 12));
    assert!(
        shown.starts_with(&format!("```css\n{expected}\n```\n\n")),
        "{shown}"
    );
    assert!(shown.ends_with("\n\n2 more not shown"), "{shown}");
}

/// 保存していない文書は、どの作業フォルダーの中でもない。
#[test]
fn unsaved_documents_use_their_own_styles() {
    let root = project("unsaved", &[("a.css", ".one {}")]);
    let path = Path::new("untitled:Untitled-1");
    let mut client = Client::open(&root, &json!({}));
    let page = "<style>.own {}</style><p class='own'>";
    client.did_open(path, page);
    let inside = after(page, "class='");
    assert_eq!(client.completed(path, inside).unwrap(), ["own"]);
    let shown = client.hover(path, inside);
    assert!(shown.ends_with(".own {}"), "{shown}");
    let found = client.definition(path, inside);
    assert_eq!(found[0]["uri"], "untitled:Untitled-1");
}

#[test]
fn changes_of_files_are_asked_for_when_the_client_registers_them() {
    let page = "<p class=''>";
    let root = project("watch", &[("page.html", page)]);
    let path = root.join("page.html");
    let declared = json!({"workspace": {"didChangeWatchedFiles": {"dynamicRegistration": true}}});
    for (declared, count) in [(declared, 1), (json!({}), 0)] {
        let mut client = Client::open(&root, &declared);
        client.did_open(&path, page);
        client.completed(&path, after(page, "'"));
        assert_eq!(client.others.len(), count, "{:?}", client.others);
        for sent in &client.others {
            assert_eq!(sent["method"], "client/registerCapability");
            let registration = &sent["params"]["registrations"][0];
            assert_eq!(registration["method"], "workspace/didChangeWatchedFiles");
        }
    }
}

#[test]
fn abandoned_requests_are_answered_once_with_an_error() {
    let page = "<p class=''>";
    let root = project("cancel", &[("a.css", ".one {}")]);
    let path = root.join("page.html");
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&path, page);
    let asked = at(&path, 0, 10);
    for _ in 0..50 {
        let id = client.send("textDocument/completion", &asked);
        client.notify("$/cancelRequest", &json!({"id": id}));
        let answer = client.response(id);
        let is_answered = answer.get("result").is_some();
        assert!(is_answered || answer["error"]["code"] == -32800, "{answer}");
        // 編集すると、前の内容の位置を尋ねた要求には答えられない。
        let id = client.send("textDocument/completion", &asked);
        client.did_change(&path, &json!([{"text": format!("{page}{id}")}]));
        let answer = client.response(id);
        let is_answered = answer.get("result").is_some();
        assert!(is_answered || answer["error"]["code"] == -32801, "{answer}");
    }
    client.finish();
}

#[test]
fn broken_input_does_not_stop_the_server() {
    let page = "<p class=''>";
    let root = project("broken", &[("a.css", ".one {}")]);
    let path = root.join("page.html");
    let mut client = Client::open(&root, &json!({}));
    client.write("{");
    client.write("{\"jsonrpc\": \"2.0\"}");
    client.notify("textDocument/didOpen", &json!({"textDocument": 1}));
    let id = client.send("textDocument/completion", &json!({"textDocument": 1}));
    assert_eq!(client.response(id)["error"]["code"], -32602);
    // 開いていない文書の変更と、扱わない種類のファイル。
    client.did_change(&root.join("none.html"), &json!([{"text": page}]));
    let other = root.join("a.txt");
    client.did_open_as("plaintext", &other, page);
    assert_eq!(client.completed(&other, (0, 10)), None);
    // 長さの読めないメッセージに本文が付いていても、その後ろを読む。
    write!(
        client.input,
        "Content-Length: a\r\n\r\n{{\"method\":\"b\"}}"
    )
    .unwrap();
    client.did_open(&path, page);
    assert_eq!(client.completed(&path, (0, 10)).unwrap(), ["one"]);
    let errors = client.finish();
    assert!(errors.contains("unreadable") && errors.contains("cannot read"));
}

/// 届かない長さを知らされても、落ちずに、入力が閉じたら終わる。
#[test]
fn a_message_that_never_ends_does_not_hold_the_server() {
    let root = project("endless", &[]);
    for length in ["18446744073709551615", "9999999999999999"] {
        let mut client = Client::open(&root, &json!({}));
        write!(client.input, "Content-Length: {length}\r\n\r\n{{}}").unwrap();
        client.close_input();
        assert_eq!(client.exit_code(), Some(1), "{length}");
    }
}

#[test]
fn a_closed_input_ends_the_server() {
    let root = project("closed", &[]);
    for (shuts_down, code) in [(true, 0), (false, 1)] {
        let mut client = Client::open(&root, &json!({}));
        if shuts_down {
            client.request("shutdown", &Value::Null);
        }
        client.close_input();
        assert_eq!(client.exit_code(), Some(code));
    }
}

/// 名前だけを合わせた `tailwindcss`。入口の `--x-名前` をクラスとし、`fail` と書かれていれば落ちる。
const TAILWIND: &str = r"
exports.__unstable__loadDesignSystem = async css => {
  if (css.includes('fail')) throw new Error('failed on purpose');
  const values = new Map(Array.from(css.matchAll(/--x-(\w+): (\w+)/g), ([, name, value]) => [name, value]));
  const explain = name => {
    if (name === 'slow') for (;;) {}
    const free = /^p-\[(.+)\]$/.exec(name)?.[1] ?? values.get(name);
    return free === undefined ? null : `.${name.replace(/\W/g, '\\$&')} {\n  x: ${free};\n}\n`;
  };
  return {
    theme: { prefix: css.includes('prefix(tw)') || css.includes('./app.css') ? 'tw' : null },
    getClassList: () => (css.match(/--x-\w+/g) ?? []).map(name => [name.slice(4), { modifiers: [] }]),
    getVariants: () => [{ name: 'hover', values: [], isArbitrary: false, hasDash: true }],
    candidatesToCss: names => names.map(explain),
  };
};
";

fn with_tailwind(name: &str, entry: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = project(
        name,
        &[
            ("page.html", PAGE),
            ("app.css", entry),
            ("node_modules/tailwindcss/package.json", &version("4.3.5")),
            ("node_modules/tailwindcss/dist/lib.js", TAILWIND),
        ],
    );
    let (page, entry) = (root.join("page.html"), root.join("app.css"));
    (root, page, entry)
}

fn version(version: &str) -> String {
    json!({"name": "tailwindcss", "version": version, "main": "dist/lib.js"}).to_string()
}

const PAGE: &str = "<p class=''>";

/// 抽出が終わった後の候補。
fn settled(client: &mut Client, path: &Path) -> Vec<(String, String)> {
    let limit = Instant::now() + Duration::from_secs(30);
    loop {
        let found = client.request("textDocument/completion", &at(path, 0, 10));
        if found["isIncomplete"] == false {
            let items = found["items"].as_array().unwrap().iter();
            let text = |value: &Value| value.as_str().unwrap().to_owned();
            return items
                .map(|item| (text(&item["label"]), text(&item["detail"])))
                .collect();
        }
        assert!(Instant::now() < limit, "抽出が終わらない: {found}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn labels(client: &mut Client, path: &Path) -> Vec<String> {
    let found = settled(client, path).into_iter();
    found.map(|(label, _)| label).collect()
}

#[test]
fn utilities_follow_the_saved_entry_and_the_installed_version() {
    let entry = "@import \"tailwindcss\";\n@theme { --x-one: 1 }";
    let (root, page, css) = with_tailwind("tailwind", entry);
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&page, PAGE);
    let one = [
        ("one", "Tailwind CSS 4.3.5"),
        ("hover:", "Tailwind CSS 4.3.5"),
    ];
    let one = one.map(|(label, detail)| (label.to_owned(), detail.to_owned()));
    assert_eq!(settled(&mut client, &page), one);

    // 編集の途中は、前に保存した内容の一覧を使う。
    client.did_open_as("css", &css, "@import \"tail");
    assert_eq!(settled(&mut client, &page), one);
    // 保存すると取り直す。続けて届いても、1 度だけ。
    write_file(&css, &entry.replace("one", "two"));
    for _ in 0..5 {
        client.file_changed(&css, 2);
    }
    client.notify(
        "textDocument/didSave",
        &json!({"textDocument": {"uri": uri(&css)}}),
    );
    assert_eq!(labels(&mut client, &page), ["two", "hover:"]);

    let manifest = root.join("node_modules/tailwindcss/package.json");
    write_file(&manifest, &version("4.4.0"));
    client.file_changed(&manifest, 2);
    assert_eq!(settled(&mut client, &page)[0].1, "Tailwind CSS 4.4.0");
    let errors = client.finish();
    assert_eq!(errors.matches("read 1 classes").count(), 3, "{errors}");
}

/// 接頭辞は初めにだけ書き、ほかから読み込まれるだけのファイルは入口にしない。
#[test]
fn prefixes_come_from_the_file_that_imports_the_others() {
    let part = "@import \"tailwindcss\" prefix(tw);\n@theme { --x-one: 1 }";
    let (root, page, _) = with_tailwind("prefix", part);
    write_file(
        &root.join("main.css"),
        "@import \"./app.css\";\n@theme { --x-two: 2 }",
    );
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&page, PAGE);
    assert_eq!(labels(&mut client, &page), ["tw:"]);
    client.did_change(&page, &json!([{"text": "<p class='tw:hover:'>"}]));
    let found = client.completed(&page, (0, 19)).unwrap();
    assert_eq!(found, ["two", "hover:"]);
    // 読み込む側がなくなれば、入口になる。
    fs::remove_file(root.join("main.css")).unwrap();
    client.file_changed(&root.join("main.css"), 3);
    client.did_change(&page, &json!([{"text": PAGE}]));
    assert_eq!(labels(&mut client, &page), ["tw:"]);
    client.did_change(&page, &json!([{"text": "<p class='tw:'>"}]));
    assert_eq!(client.completed(&page, (0, 13)).unwrap(), ["one", "hover:"]);
    let errors = client.finish();
    assert!(errors.contains("app.css"), "{errors}");
}

/// まだ索引にないものや、使うファイルの分からない入口への変更も、見落とさない。
#[test]
fn changes_during_the_first_reading_are_followed() {
    let entry = "@import \"tailwindcss\";\n@theme { --x-one: 1 }";
    for delay in [0, 1, 2, 5, 10, 20, 50] {
        let (root, page, css) = with_tailwind("early", entry);
        let deleted = root.join("deleted.css");
        write_file(&deleted, ".deleted {}");
        let mut client = Client::open(&root, &json!({}));
        client.did_open(&page, PAGE);
        thread::sleep(Duration::from_millis(delay));
        fs::remove_file(&deleted).unwrap();
        client.file_changed(&deleted, 3);
        write_file(&css, &entry.replace("one", "two"));
        client.file_changed(&css, 2);
        let manifest = root.join("node_modules/tailwindcss/package.json");
        write_file(&manifest, &version("4.4.0"));
        client.file_changed(&manifest, 2);
        let expected = [
            ("two", "Tailwind CSS 4.4.0"),
            ("hover:", "Tailwind CSS 4.4.0"),
        ];
        let expected = expected.map(|(label, detail)| (label.to_owned(), detail.to_owned()));
        assert_eq!(settled(&mut client, &page), expected, "{delay}");
    }
}

/// 失敗しても前の一覧を使い、関わりのない変更では試し直さない。
#[test]
fn failures_are_not_repeated_until_something_is_fixed() {
    let entry = "@import \"tailwindcss\";\n@config \"./theme.js\";\n@theme { --x-one: 1 }";
    let (root, page, css) = with_tailwind("failing", entry);
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&page, PAGE);
    assert_eq!(labels(&mut client, &page), ["one", "hover:"]);
    write_file(&css, &format!("{entry}/* fail */"));
    client.file_changed(&css, 2);
    assert_eq!(labels(&mut client, &page), ["one", "hover:"]);

    for name in ["src/app.ts", "src/other.css", "data.json"] {
        write_file(&root.join(name), "");
        client.file_changed(&root.join(name), 1);
        assert_eq!(labels(&mut client, &page), ["one", "hover:"]);
    }
    thread::sleep(Duration::from_millis(500));
    // 入口に書かれたファイルなら、直したのかもしれない。
    write_file(&root.join("theme.js"), "");
    client.file_changed(&root.join("theme.js"), 1);
    assert_eq!(labels(&mut client, &page), ["one", "hover:"]);
    write_file(&css, &entry.replace("one", "fixed"));
    client.file_changed(&css, 2);
    assert_eq!(labels(&mut client, &page), ["fixed", "hover:"]);
    let errors = client.finish();
    assert_eq!(errors.matches("cannot use").count(), 2, "{errors}");
    assert_eq!(errors.matches("read 1 classes").count(), 2, "{errors}");
}

/// v3 の `@apply` には、同じスタイルシートのクラスも書ける。
#[test]
fn applied_classes_are_answered_in_stylesheets() {
    let sheet = ".btn { color: red }\n.a { @apply btn; }\n";
    let package = r#"{ "name": "tailwindcss", "version": "3.4.19" }"#;
    let context = "exports.createContext = config => ({ getClassList: () => config.classes, getVariants: () => [] })";
    let root = project(
        "apply",
        &[
            ("a.css", sheet),
            (
                "tailwind.config.js",
                "module.exports = { classes: ['btn-x'] }",
            ),
            ("node_modules/tailwindcss/package.json", package),
            (
                "node_modules/tailwindcss/resolveConfig.js",
                "module.exports = x => x",
            ),
            (
                "node_modules/tailwindcss/lib/lib/setupContextUtils.js",
                context,
            ),
        ],
    );
    let path = root.join("a.css");
    let mut client = Client::open(&root, &json!({}));
    client.did_open_as("css", &path, sheet);
    let place = at(&path, 1, 14);
    let limit = Instant::now() + Duration::from_secs(20);
    loop {
        let found = client.request("textDocument/completion", &place);
        let items = found["items"].as_array().unwrap();
        if items.iter().any(|item| item["label"] == "btn-x") {
            break;
        }
        assert!(Instant::now() < limit, "{found}");
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(client.defined(&path, (1, 14)), [("a.css".to_owned(), 0)]);
    let shown = client.hover(&path, (1, 14));
    assert!(shown.contains("color: red"), "{shown}");
    // セレクターの上では、答えない。
    assert_eq!(
        client.request("textDocument/hover", &at(&path, 0, 2)),
        Value::Null
    );
    client.finish();
}

const MARKDOWN: &str = "markdown";

/// ホバーを `format` で受け取り、抽出を待った相手。
fn hovering(root: &Path, page: &Path, source: &str, format: &str) -> Client {
    let capabilities = json!({"textDocument": {"hover": {"contentFormat": [format]}}});
    let mut client = Client::open(root, &capabilities);
    client.did_open(page, source);
    settled(&mut client, page);
    client
}

fn hovered(client: &mut Client, path: &Path, (line, column): (usize, usize)) -> Value {
    client.request("textDocument/hover", &at(path, line, column))
}

#[test]
fn utilities_are_shown_after_the_rules_of_stylesheets() {
    let entry = "@import \"tailwindcss\";\n@theme { --x-one: 1; --x-two: 2 }";
    let (root, page, _) = with_tailwind("hover", entry);
    write_file(&root.join("own.css"), ".one { color: red }\n.own {}\n");
    let source = "<p class='one two own p-[3px] none'>";
    write_file(&page, source);
    let own = "/* own.css:1 */\n.one { color: red }";
    let one = "/* Tailwind CSS 4.3.5 (app.css) */\n.one {\n  x: 1;\n}";
    let two = "/* Tailwind CSS 4.3.5 (app.css) */\n.two {\n  x: 2;\n}";
    let free = "/* Tailwind CSS 4.3.5 (app.css) */\n.p\\-\\[3px\\] {\n  x: 3px;\n}";
    let fenced = |text: &str| format!("```css\n{text}\n```");

    let mut client = hovering(&root, &page, source, MARKDOWN);
    let place = after(source, "class='o");
    let found = hovered(&mut client, &page, place);
    let both = format!("{}\n\n{}", fenced(own), fenced(one));
    assert_eq!(
        found["contents"],
        json!({"kind": "markdown", "value": both})
    );
    let range = json!({"start": {"line": 0, "character": 10}, "end": {"line": 0, "character": 13}});
    assert_eq!(found["range"], range);
    for (needle, expected) in [("tw", two), ("p-[", free)] {
        let shown = client.hover(&page, after(source, needle));
        assert_eq!(shown, fenced(expected), "{needle}");
    }
    let shown = client.hover(&page, after(source, "ow"));
    assert_eq!(shown, fenced("/* own.css:2 */\n.own {}"));
    // どちらにもないもの。
    let found = hovered(&mut client, &page, after(source, "non"));
    assert_eq!(found, Value::Null);
    client.finish();

    let mut client = hovering(&root, &page, source, "plaintext");
    let found = hovered(&mut client, &page, place);
    let both = format!("{own}\n\n{one}");
    assert_eq!(
        found["contents"],
        json!({"kind": "plaintext", "value": both})
    );
    client.finish();
}

#[test]
fn applied_utilities_are_shown_in_stylesheets() {
    let entry = "@import \"tailwindcss\";\n@theme { --x-one: 1 }";
    let (root, page, _) = with_tailwind("hover-apply", entry);
    let sheet = ".a { @apply one p-[3px]; }\n";
    let path = root.join("other.css");
    write_file(&path, sheet);
    let mut client = hovering(&root, &page, PAGE, "plaintext");
    client.did_open_as("css", &path, sheet);
    let shown = client.hover(&path, after(sheet, "@apply o"));
    assert!(
        shown.starts_with("/* Tailwind CSS 4.3.5 (app.css) */\n.one {"),
        "{shown}"
    );
    let shown = client.hover(&path, after(sheet, "p-["));
    assert!(shown.contains("x: 3px;"), "{shown}");
    client.finish();
}

#[test]
fn saved_entries_change_what_is_shown() {
    let entry = "@import \"tailwindcss\";\n@theme { --x-one: 1 }";
    let (root, page, css) = with_tailwind("hover-saved", entry);
    let source = "<p class='one'>";
    write_file(&page, source);
    let mut client = hovering(&root, &page, source, "plaintext");
    let place = after(source, "class='o");
    assert!(client.hover(&page, place).contains("x: 1;"));
    // 保存していない編集は、使わない。
    client.did_open_as("css", &css, &entry.replace(": 1", ": 9"));
    assert!(client.hover(&page, place).contains("x: 1;"));
    for value in ["2", "3"] {
        write_file(&css, &entry.replace(": 1", &format!(": {value}")));
        client.file_changed(&css, 2);
        // 子がまだいても、次のホバーは新しい内容。
        let shown = client.hover(&page, place);
        assert!(shown.contains(&format!("x: {value};")), "{shown}");
    }
    let manifest = root.join("node_modules/tailwindcss/package.json");
    write_file(&manifest, &version("4.4.0"));
    client.file_changed(&manifest, 2);
    settled(&mut client, &page);
    let shown = client.hover(&page, place);
    assert!(
        shown.starts_with("/* Tailwind CSS 4.4.0 (app.css) */"),
        "{shown}"
    );
    client.finish();
}

/// 同じ近さの入口は順に尋ね、初めに答えたものを見せる。
#[test]
fn the_entry_that_knows_the_class_is_named() {
    let entry = "@import \"tailwindcss\";\n@theme { --x-one: 1 }";
    let (root, page, _) = with_tailwind("hover-entries", entry);
    let other = "@import \"tailwindcss\";\n@theme { --x-two: 2 }";
    write_file(&root.join("b.css"), other);
    let source = "<p class='one two'>";
    write_file(&page, source);
    let mut client = hovering(&root, &page, source, "plaintext");
    for (needle, name) in [
        ("class='o", "app.css"),
        ("tw", "b.css"),
        ("class='o", "app.css"),
    ] {
        let shown = client.hover(&page, after(source, needle));
        let title = format!("/* Tailwind CSS 4.3.5 ({name}) */");
        assert!(shown.starts_with(&title), "{needle}: {shown}");
    }
    client.finish();
}

/// ディレクトリの名前で、コメントが閉じない。
#[cfg(unix)]
#[test]
fn the_title_stays_in_its_comment() {
    let package = version("4.3.5");
    let root = project(
        "hover-comment",
        &[
            ("x*/app.css", "@import \"tailwindcss\";"),
            ("node_modules/tailwindcss/package.json", &package),
            ("node_modules/tailwindcss/dist/lib.js", TAILWIND),
        ],
    );
    let page = root.join("x*/page.html");
    let source = "<p class='p-[1px]'>";
    write_file(&page, source);
    let mut client = Client::open(&root, &json!({}));
    client.did_open(&page, source);
    let limit = Instant::now() + Duration::from_secs(30);
    let shown = loop {
        let shown = client.hover(&page, (0, 11));
        if !shown.is_empty() {
            break shown;
        }
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(20));
    };
    assert!(
        shown.starts_with("/* Tailwind CSS 4.3.5 (x* /app.css) */\n"),
        "{shown}"
    );
    client.finish();
}

/// ホバーが Tailwind を待つ間も、ほかの要求に答える。待っているホバーは取り消せる。
#[test]
fn completion_is_answered_while_hovers_wait() {
    let entry = "@import \"tailwindcss\";\n@theme { --x-one: 1 }";
    let (root, page, _) = with_tailwind("hover-waits", entry);
    let source = "<p class='slow one'>";
    write_file(&page, source);
    let mut client = hovering(&root, &page, source, "plaintext");
    let start = Instant::now();
    let slow = client.send("textDocument/hover", &at(&page, 0, 11));
    // 応える側のスレッドより多くても、詰まらない。
    let count = 2 * thread::available_parallelism().map_or(8, usize::from);
    let waiting: Vec<_> = (0..count)
        .map(|_| client.send("textDocument/hover", &at(&page, 0, 16)))
        .collect();
    for _ in 0..3 {
        assert!(client.completed(&page, (0, 10)).is_some());
    }
    assert!(client.others.is_empty(), "{:?}", client.others);
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    for id in &waiting {
        client.notify("$/cancelRequest", &json!({"id": id}));
    }
    for id in waiting {
        assert_eq!(client.response(id)["error"]["code"], -32800);
    }
    // 打ち切ったものは null で、次からは、また答える。
    assert_eq!(client.response(slow)["result"], Value::Null);
    assert!(client.hover(&page, (0, 16)).contains("x: 1;"));
    let errors = client.finish();
    assert!(errors.contains("cannot explain classes"), "{errors}");
}

/// 待つ間に文書が変われば、前の位置への答えは返さない。
#[test]
fn hovers_waiting_across_an_edit_are_answered_once() {
    let (root, page, _) = with_tailwind("hover-edited", "@import \"tailwindcss\";");
    let source = "<p class='slow'>";
    write_file(&page, source);
    let mut client = hovering(&root, &page, source, "plaintext");
    let id = client.send("textDocument/hover", &at(&page, 0, 11));
    client.did_change(&page, &json!([{"text": PAGE}]));
    assert_eq!(client.response(id)["error"]["code"], -32801);
    // 終わる前に閉じても、サーバーは残った子を待ち続けない。
    client.finish();
}

/// 依存パッケージの入れ直しの途中で用意に失敗しても、抽出が成功すれば、また答える。
#[test]
fn hovers_recover_with_the_extraction() {
    let entry = "@import \"tailwindcss\";\n@theme { --x-one: 1 }";
    let (root, page, _) = with_tailwind("hover-recovers", entry);
    let source = "<p class='one'>";
    write_file(&page, source);
    let mut client = hovering(&root, &page, source, "plaintext");
    let place = after(source, "class='o");
    assert!(client.hover(&page, place).contains("x: 1;"));
    let (home, away) = (root.join("node_modules"), root.join("away"));
    let lock = root.join("package-lock.json");
    // 変更が途切れるのを待つ間に、尋ねて失敗させ、元に戻す。
    std::fs::rename(&home, &away).unwrap();
    client.file_changed(&lock, 2);
    assert_eq!(client.hover(&page, place), "");
    std::fs::rename(&away, &home).unwrap();
    let limit = Instant::now() + Duration::from_secs(30);
    while !client.hover(&page, place).contains("x: 1;") {
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(20));
    }
    client.finish();
}
