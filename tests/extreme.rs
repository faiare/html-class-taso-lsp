//! 悪意のあるリポジトリや、壊れた大きなファイルを開いても、止まらず、メモリを使い尽くさないこと。
//!
//! 時間の上限は、長さの 2 乗の計算を見つけるためのもので、速さの目標ではない。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use html_class_taso_lsp::completion::{MAX_ITEMS, complete};
use html_class_taso_lsp::definition::declarations;
use html_class_taso_lsp::folders::Folders;
use html_class_taso_lsp::hover::hover;
use html_class_taso_lsp::index::{Index, Summary};
use html_class_taso_lsp::project::{Changes, Opened, load, reload};
use serde_json::json;

use client::{Client, at, uri};
use support::{catalog, completed, extracted, index, page, path, write, written};

#[allow(dead_code, reason = "一部だけを使う")]
mod client;
#[allow(dead_code, reason = "一部だけを使う")]
mod support;

const LIMIT: Duration = Duration::from_secs(5);

/// `line` の `#` を番号にして、`count` 回書いたもの。
fn many(line: &str, count: usize) -> String {
    (0..count)
        .map(|at| line.replace('#', &at.to_string()))
        .collect()
}

fn within<T>(name: &str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let found = work();
    let spent = start.elapsed();
    assert!(spent < LIMIT, "{name}: {spent:?}");
    found
}

fn directory(name: &str, files: &[(&str, &str)]) -> PathBuf {
    written("extreme", name, files)
}

fn names(index: &Index, path: &Path) -> Vec<String> {
    let classes = index.classes(path);
    classes.map(|found| found.class.name.to_string()).collect()
}

/// どの機能も、カーソルの所で動かす。
fn ask(name: &str, index: &Index, file: &str, source: &str) {
    let offset = u32::try_from(source.find("$0").unwrap()).unwrap();
    let source: Arc<str> = source.replacen("$0", "", 1).into();
    let page = page(file, &source);
    let path = path(file);
    within(name, || {
        let _ = complete(index, &path, &page, offset);
        let _ = declarations(index, &path, &page, offset);
        hover(index, &path, &page, offset, |_| Some(source.clone()));
    });
}

#[test]
fn many_classes_are_completed_quickly() {
    let sheet = many(".name-# {}\n", 200_000);
    let mut index = index(&[("a.css", &sheet)]);
    let classes: Vec<String> = (0..100_000).map(|at| format!("p-{at}")).collect();
    let classes: Vec<&str> = classes.iter().map(String::as_str).collect();
    let variants: Vec<String> = (0..100_000).map(|at| format!("v{at}")).collect();
    let variants: Vec<&str> = variants.iter().map(String::as_str).collect();
    extracted(&mut index, "app.css", catalog("4.3.5", &classes, &variants));
    for typed in ["", "n", "p-1", "a-1", "v1:p", "p-1/", "none"] {
        let source = format!("<p class='{typed}$0'>");
        let (found, _) = within(typed, || completed(&index, "page.html", &source));
        assert!(found.unwrap().items.len() <= MAX_ITEMS);
    }
}

#[test]
fn long_values_are_read_quickly() {
    let index = index(&[("a.css", &many(".name-# {}\n", 2000))]);
    for value in [
        many("name-# ", 300_000),
        "a".repeat(3_000_000),
        "[".repeat(3_000_000),
        "a:".repeat(1_500_000),
        "!".repeat(1_000_000),
        "/".repeat(1_000_000),
        "&".repeat(1_000_000),
    ] {
        let shown: String = value.chars().take(10).collect();
        for source in [
            format!("<p class='{value}$0'>"),
            format!("<p class='$0{value}'>"),
            format!("<p class='{value}$0"),
        ] {
            ask(&shown, &index, "page.html", &source);
        }
    }
}

/// 途中まで合い続ける名前と、打たれた文字。
#[test]
fn long_names_are_compared_quickly() {
    let long = "a".repeat(900);
    let sheet = many(&format!(".{long}# {{}}\n"), 3000);
    let huge = format!(".{} {{}}", "a".repeat(2_000_000));
    let index = index(&[("a.css", &sheet), ("b.css", &huge)]);
    let typed = format!("{}b", "a".repeat(450));
    ask(
        "almost",
        &index,
        "page.html",
        &format!("<p class='{typed}$0'>"),
    );
    let source = format!("<p class='{}$0'>", "a".repeat(2_000_000));
    ask("huge", &index, "page.html", &source);
}

#[test]
fn many_declarations_are_limited() {
    let own = ".card { a: b }\n".repeat(100_000);
    let source = format!("<style>{own}</style><p class='card$0'>");
    ask("own", &index(&[]), "page.html", &source);
    let one = "@media print {\n".repeat(50_000) + ".card { a: b }";
    ask(
        "nested",
        &index(&[]),
        "page.html",
        &format!("<style>{one}</style><p class='card$0'>"),
    );
    let long = format!(".card {{ {} }}", "a: b; ".repeat(500_000));
    ask(
        "long",
        &index(&[]),
        "page.html",
        &format!("<style>{long}</style><p class='card$0'>"),
    );

    let page = page("page.html", "<p class='card'>");
    let index = index(&[("a.css", &own)]);
    let found = declarations(&index, &path("page.html"), &page, 12).unwrap();
    assert_eq!((found.places.len(), found.omitted), (100, 99_900));
}

/// 開くと、書く相手が現れるまで返らない。
#[cfg(unix)]
#[test]
fn pipes_are_not_opened() {
    use std::process::Command;
    use std::sync::mpsc::channel;

    let root = directory("pipes", &[("b.css", "@import './a.css';")]);
    let pipe = root.join("a.css");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let index = load(Folders::new([&root]));
        sender.send(index.files().count())
    });
    assert_eq!(receiver.recv_timeout(LIMIT), Ok(1));
}

#[cfg(unix)]
#[test]
fn strange_files_do_not_hide_the_others() {
    use std::os::unix::fs::symlink;

    let root = directory("strange", &[]);
    fs::create_dir_all(root.join("directory.css")).unwrap();
    symlink(&root, root.join("loop")).unwrap();
    symlink(root.join("self.css"), root.join("self.css")).unwrap();
    for (name, source) in [
        ("bom.css", "\u{feff}.bom {}".as_bytes()),
        ("crlf.css", b"/* a */\r\n.crlf {\r\n}\r\n"),
        ("invalid.css", b"/* \xff\xfe */ .invalid {}"),
        ("nul.css", b"\0 .nul {}"),
        (
            "import.css",
            b"@import './self.css'; @import './directory.css'; .import {}",
        ),
    ] {
        fs::write(root.join(name), source).unwrap();
    }
    let index = within("strange", || load(Folders::new([&root])));
    let found = names(&index, &root.join("page.html"));
    for name in ["bom", "crlf", "invalid", "nul", "import"] {
        assert!(found.iter().any(|found| found == name), "{name}");
    }
}

/// 入口の決め直しは、メインループで行う。
#[test]
fn entries_among_many_stylesheets_are_found_quickly() {
    let sheets: Vec<(String, String)> = (0..20_000)
        .map(|at| {
            let source = format!("@import './{}.css'; @import 'tailwindcss';", at + 1);
            (format!("{at}.css"), source)
        })
        .collect();
    let sheets: Vec<_> = sheets
        .iter()
        .map(|(name, text)| (&**name, &**text))
        .collect();
    let mut index = within("a chain", || index(&sheets));
    assert_eq!(index.entries().count(), 1);
    // 読み込むものの変わらない編集では、決め直さない。
    let sheet = html_class_taso_lsp::styles::read(
        "/* a */ @import './6.css'; @import 'tailwindcss'; .a {}",
        html_class_taso_lsp::language::Syntax::Css,
    );
    let summary = Arc::new(Summary {
        sheet: sheet.into(),
        stored: None,
    });
    let start = Instant::now();
    assert!(index.apply([(path("5.css"), Some(summary))], None));
    eprintln!("an edit without imports: {:?}", start.elapsed());
    let start = Instant::now();
    index.apply([(path("5.css"), Some(Arc::default()))], None);
    eprintln!("an edit of imports: {:?}", start.elapsed());
    assert_eq!(index.entries().count(), 2);
    assert!(start.elapsed() < LIMIT);
}

/// 互いに読み込むファイルと、どこにもないものを大量に読み込むファイル。
#[test]
fn imports_are_followed_within_limits() {
    let files: Vec<(String, String)> = (0..3000)
        .map(|at| {
            let next = (at + 1) % 3000;
            let source = format!("@import './{next}.css'; @import './0.css'; .c{at} {{}}");
            (format!("node_modules/ring/{at}.css"), source)
        })
        .collect();
    let files: Vec<_> = files
        .iter()
        .map(|(name, text)| (&**name, &**text))
        .collect();
    let root = directory("ring", &files);
    write(&root.join("a.css"), "@import 'ring/0.css';");
    let index = within("ring", || load(Folders::new([&root])));
    assert_eq!(index.imported().files.len(), 2000);

    // 同じファイルの、違う書き方。
    let same = "@import 'tailwindcss';\n".to_owned() + &many("@import './b.css?#';\n", 200_000);
    let root = directory("same", &[("a.css", &same), ("b.css", ".b {}")]);
    let index = within("same", || load(Folders::new([&root])));
    assert_eq!(index.entries().count(), 1);

    let missing = many("@import 'missing-#';\n", 200_000);
    let root = directory("missing", &[("a.css", &missing), ("b.css", ".b {}")]);
    let index = within("missing", || load(Folders::new([&root])));
    assert!(index.imported().has_missing);
    assert_eq!(names(&index, &root.join("page.html")), ["b"]);
}

#[test]
fn hostile_packages_are_read_within_limits() {
    let deep = format!(
        "{{\"exports\": {}\"a\"{}}}",
        "{\"style\": ".repeat(5000),
        "}".repeat(5000)
    );
    let arrays = format!("{{\"exports\": {}{}}}", "[".repeat(100), "]".repeat(100));
    let patterns = many("\"./#*\": \"./*\",", 40_000);
    let patterns = format!("{{\"exports\": {{{patterns} \"./b/*\": \"./*.css\"}}}}");
    let root = directory(
        "packages",
        &[
            (
                "a.css",
                "@import 'deep'; @import 'arrays'; @import 'patterns/b/x'; @import '..'; @import '@';
                 @import '~'; @import '../../../../../../../../../../../..'; @import 'broken';
                 @import '@a/'; @import 'pkg:'; @import '~..'; @import '?'; @import './';",
            ),
            ("node_modules/deep/package.json", &deep),
            ("node_modules/arrays/package.json", &arrays),
            ("node_modules/patterns/package.json", &patterns),
            ("node_modules/patterns/x.css", ".pattern {}"),
            ("node_modules/broken/package.json", "{"),
            ("node_modules/broken/index.css", ".broken {}"),
        ],
    );
    let index = within("packages", || load(Folders::new([&root])));
    let found: HashSet<_> = names(&index, &root.join("page.html")).into_iter().collect();
    assert_eq!(found, HashSet::from(["pattern".into(), "broken".into()]));
}

/// 大きすぎる `package.json` は、ないものとして扱う。
#[test]
fn large_package_manifests_are_not_read() {
    let manifest = |length: usize| {
        let padding = " ".repeat(length);
        format!("{{\"style\": \"x.css\", \"padding\": \"{padding}\"}}")
    };
    let mut files = vec![
        (
            "node_modules/huge/package.json".to_owned(),
            manifest(1 << 20),
        ),
        ("node_modules/huge/x.css".to_owned(), ".huge {}".to_owned()),
    ];
    // 1 つずつは読める大きさでも、合計が大きくなりすぎれば読まない。
    for at in 0..40 {
        let name = format!("node_modules/p{at}");
        files.push((format!("{name}/package.json"), manifest(900_000)));
        files.push((format!("{name}/x.css"), format!(".p{at} {{}}")));
    }
    let imports: String = (0..40).map(|at| format!("@import 'p{at}';")).collect();
    files.push(("a.css".to_owned(), format!("@import 'huge';{imports}")));
    let files: Vec<_> = files
        .iter()
        .map(|(name, text)| (&**name, &**text))
        .collect();
    let root = directory("manifests", &files);
    let index = within("manifests", || load(Folders::new([&root])));
    let found = names(&index, &root.join("page.html"));
    assert!(!found.contains(&"huge".to_owned()));
    assert!((1..40).contains(&found.len()), "{found:?}");
}

/// ブランチの切り替えなどで、多くのファイルが一度に変わる。
#[test]
fn many_changed_files_are_read_quickly() {
    let files: Vec<(String, String)> = (0..3000)
        .map(|at| (format!("d{}/{at}.css", at % 50), format!(".c{at} {{}}")))
        .collect();
    let files: Vec<_> = files
        .iter()
        .map(|(name, text)| (&**name, &**text))
        .collect();
    let root = directory("branch", &files);
    let mut index = load(Folders::new([&root]));
    let changed: HashSet<PathBuf> = files.iter().map(|(name, _)| root.join(name)).collect();
    for path in changed.iter().take(1000) {
        fs::remove_file(path).unwrap();
    }
    let changes = Changes {
        stored: changed,
        ..Changes::default()
    };
    within("reload", || {
        reload(&index, &changes, &Opened::new()).apply(&mut index)
    });
    assert_eq!(index.files().count(), 2000);
}

/// `npm install` の知らせの後も、すぐに答える。変更の数と索引の大きさを掛け合わせない。
#[test]
fn floods_of_changes_do_not_hold_the_server() {
    const COUNT: usize = 100_000;
    let files: Vec<(String, String)> = (0..3000)
        .map(|at| (format!("{at}.css"), format!(".c{at} {{}}")))
        .collect();
    let files: Vec<_> = files
        .iter()
        .map(|(name, text)| (&**name, &**text))
        .collect();
    let root = directory("flood", &files);
    let mut client = Client::open(&root, &json!({}));
    let path = root.join("page.html");
    client.did_open(&path, "<p class='c2999'>");
    client.request("textDocument/completion", &at(&path, 0, 15));
    let modules = uri(&root.join("node_modules"));
    let changes = |kind: u32| {
        let changes = (0..COUNT).map(|at| {
            let extension = ["js", "css", "json", "md"][at % 4];
            json!({"uri": format!("{modules}/p{}/{at}.{extension}", at % 1000), "type": kind})
        });
        json!({"changes": changes.collect::<Vec<_>>()})
    };
    for kind in [1, 3] {
        let changes = changes(kind);
        within("flood", || {
            client.notify("workspace/didChangeWatchedFiles", &changes);
            let found = client.request("textDocument/completion", &at(&path, 0, 15));
            assert_eq!(found["items"].as_array().unwrap().len(), 1);
        });
    }
    client.finish();
}

/// 大きなスタイルシートを編集し続けても、答えが遅れない。
#[test]
fn large_stylesheets_are_edited_quickly() {
    let sheet = many(".name-# { color: red }\n", 100_000);
    let root = directory("large", &[("a.css", &sheet)]);
    let mut client = Client::open(&root, &json!({}));
    let (path, css) = (root.join("page.html"), root.join("a.css"));
    client.did_open(&path, "<p class='x'>");
    client.did_open_as("css", &css, &sheet);
    let start = json!({"line": 0, "character": 0});
    within("edits", || {
        for at in 0..50 {
            let range = json!({"start": start, "end": start});
            let change = json!([{"range": range, "text": format!(".x{at} {{}}\n")}]);
            client.did_change(&css, &change);
        }
        let found = client.request("textDocument/completion", &client::at(&path, 0, 11));
        assert_eq!(found["items"].as_array().unwrap().len(), 50);
    });
    client.finish();
}
