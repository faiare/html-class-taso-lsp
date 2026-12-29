//! ディスクから集めるファイルと、どの文書にどれを当てるか。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use html_class_taso_lsp::folders::Folders;
use html_class_taso_lsp::index::{Index, Summary};
use html_class_taso_lsp::page::Page;
use html_class_taso_lsp::project::{Changes, Opened, installed, load, reload};
use html_class_taso_lsp::tailwind::Catalog;

use support::{catalog, extracted, index, page, path, write, written};

#[allow(dead_code, reason = "一部だけを使う")]
mod support;

/// `path` の文書で使えるクラスの名前。勧める順。
fn names(index: &Index, path: &Path) -> Vec<String> {
    let classes = index.classes(path);
    classes.map(|found| found.class.name.to_string()).collect()
}

fn change(index: &mut Index, edited: &[&Path], stored: &[&Path], opened: &Opened) -> bool {
    let owned = |paths: &[&Path]| paths.iter().map(|path| path.to_path_buf()).collect();
    let changes = Changes {
        edited: owned(edited),
        stored: owned(stored),
    };
    reload(index, &changes, opened).apply(index)
}

fn opened(path: &Path, source: &str) -> Opened {
    let page: Page = page("a.scss", source);
    Opened::from([(path.to_owned(), Arc::new(page))])
}

#[test]
fn nearer_files_come_first() {
    let index = index(&[
        ("a/a.css", ".a {}"),
        ("a/b/b.css", ".b {}"),
        ("c.css", ".c {}"),
        ("a/b/x.module.css", ".x {}"),
    ]);
    assert_eq!(names(&index, &path("a/b/page.html")), ["b", "a", "c"]);
    assert_eq!(names(&index, &path("page.html")), ["a", "b", "c"]);
    // 作業フォルダーの外。
    assert_eq!(names(&index, Path::new("/q/page.html")), [""; 0]);
}

#[test]
fn imports_are_followed_into_packages() {
    let manifest = r#"{"exports": {
        ".": {"sass": "./scss/index.scss", "style": "./dist/index.css", "default": "./index.js"},
        "./themes/*": {"style": "./dist/themes/*.css"}
    }}"#;
    let root = written(
        "imports",
        "packages",
        &[
            (
                "src/main.css",
                "@import \"./near.css\"; @import \"exported\"; @import \"exported/themes/dark\";
                 @import \"~styled/extra.css\"; @import \"normalize.css\"; @import \"script\";
                 @import \"https://example.com/a.css\"; @import \"@/alias.css\"; @import \"/root.css\";",
            ),
            ("src/near.css", ".near {}"),
            (
                "src/main.scss",
                "@use \"exported\"; @use \"parts\"; @use \"./parts/one\"; @use \"sass:math\";",
            ),
            ("src/parts/_index.scss", ".parts {}"),
            ("src/parts/_one.scss", ".one {}"),
            ("node_modules/exported/package.json", manifest),
            ("node_modules/exported/scss/index.scss", "@forward \"inner\";"),
            ("node_modules/exported/scss/_inner.scss", ".exported-scss {}"),
            ("node_modules/exported/dist/index.css", ".exported {}"),
            ("node_modules/exported/dist/themes/dark.css", ".dark {}"),
            ("node_modules/exported/dist/unused.css", ".unused {}"),
            ("node_modules/styled/package.json", r#"{"style": "a.css"}"#),
            ("node_modules/styled/a.css", ".styled {}"),
            (
                "node_modules/styled/extra.css",
                ".extra {} @import \"./a.css\"; @import \"./extra.css\";",
            ),
            ("node_modules/normalize.css/package.json", r#"{"main": "normalize.css"}"#),
            ("node_modules/normalize.css/normalize.css", ".normal {}"),
            ("node_modules/script/package.json", r#"{"main": "index.js"}"#),
            ("node_modules/script/index.js", ""),
        ],
    );
    let mut index = load(Folders::new([&root]));
    let page = root.join("src/page.html");
    let mut found = names(&index, &page);
    // 作業フォルダーのものが先。
    let own = ["near", "one", "parts"];
    assert_eq!(
        found.drain(..3).collect::<HashSet<_>>(),
        own.map(String::from).into()
    );
    found.sort();
    let expected = [
        "dark",
        "exported",
        "exported-scss",
        "extra",
        "normal",
        "styled",
    ];
    assert_eq!(found, expected);
    // スタイルシートのない `script` だけが見つからない。
    assert!(index.imported().has_missing);

    // 作業フォルダーの名前で指す。
    let extra = root.join("node_modules/styled/extra.css");
    assert!(index.imports(&extra) && index.knows(&root.join("node_modules")));
    assert_eq!(index.shown_name(&extra), "styled/extra.css");
    write(&extra, ".changed {}");
    assert!(change(&mut index, &[], &[&extra], &Opened::new()));
    let found = names(&index, &page);
    assert!(found.contains(&"changed".into()) && !found.contains(&"styled".into()));

    // 消えたものと、読み込まなくなったもの。
    fs::remove_dir_all(root.join("node_modules/normalize.css")).unwrap();
    change(
        &mut index,
        &[],
        &[&root.join("node_modules/normalize.css")],
        &Opened::new(),
    );
    assert!(!names(&index, &page).contains(&"normal".into()));
    let main = root.join("src/main.css");
    change(
        &mut index,
        &[&main],
        &[],
        &opened(&main, "@import 'styled';"),
    );
    let mut found = names(&index, &page);
    found.sort();
    assert_eq!(found, ["exported-scss", "near", "one", "parts", "styled"]);
}

/// 後から入れたパッケージは、入れ終えた印で見つける。
#[test]
fn packages_installed_later_are_found() {
    let root = written("imports", "later", &[("a.css", "@import 'later';")]);
    let mut index = load(Folders::new([&root]));
    let page = root.join("page.html");
    assert_eq!(names(&index, &page), [""; 0]);
    write(&root.join("node_modules/later/index.css"), ".later {}");
    let lock = root.join("package-lock.json");
    write(&lock, "{}");
    assert!(change(&mut index, &[], &[&lock], &Opened::new()));
    assert_eq!(names(&index, &page), ["later"]);
    // 開いて編集したもの。
    let later = root.join("node_modules/later/index.css");
    change(&mut index, &[&later], &[], &opened(&later, ".edited {}"));
    assert_eq!(names(&index, &page), ["edited"]);
}

#[test]
fn install_marks_name_their_directory() {
    for (mark, directory) in [
        ("/p/package-lock.json", Some("/p")),
        ("/p/a/pnpm-lock.yaml", Some("/p/a")),
        ("/p/node_modules/.package-lock.json", Some("/p")),
        ("/p/node_modules/.modules.yaml", Some("/p")),
        ("/p/package.json", None),
        ("/", None),
    ] {
        assert_eq!(
            installed(Path::new(mark)),
            directory.map(Path::new),
            "{mark}"
        );
    }
}

/// リンクの先が同じなら 1 つ。作業フォルダーのファイルへのリンクは、もう入っている。
#[cfg(unix)]
#[test]
fn links_do_not_duplicate_files() {
    use std::os::unix::fs::symlink;

    let root = written(
        "imports",
        "links",
        &[
            ("web/a.css", "@import 'ui'; @import 'one'; @import 'two';"),
            ("ui/index.css", ".ui {}"),
            ("outside/index.css", ".outside {}"),
        ],
    );
    let modules = root.join("web/node_modules");
    fs::create_dir_all(&modules).unwrap();
    symlink(root.join("ui"), modules.join("ui")).unwrap();
    symlink(root.join("outside"), modules.join("one")).unwrap();
    symlink(root.join("outside"), modules.join("two")).unwrap();
    let (web, ui) = (root.join("web"), root.join("ui"));

    let index = load(Folders::new([&web, &ui]));
    assert_eq!(names(&index, &web.join("page.html")), ["outside", "ui"]);
    assert_eq!(names(&index, &ui.join("page.html")), ["ui"]);
    assert_eq!(index.imported().files.len(), 1);
    // 1 つのフォルダーなら、読み込んでも増えない。
    let index = load(Folders::new([&root]));
    assert_eq!(names(&index, &web.join("page.html")), ["outside", "ui"]);
    assert!(index.imported().files.is_empty());
    // 作業フォルダーそのものがリンクでもよい。
    let linked = root.join("linked");
    symlink(&root, &linked).unwrap();
    let index = load(Folders::new([linked.join("web")]));
    assert_eq!(
        names(&index, &linked.join("web/page.html")),
        ["outside", "ui"]
    );
}

#[test]
fn directories_and_unsaved_documents_come_and_go() {
    let root = written("index", "directories", &[("a.css", ".a {}")]);
    let mut index = load(Folders::new([&root]));
    let page = root.join("page.html");
    write(&root.join("sub/b.css"), ".b {}");
    write(&root.join("sub/c/c.css"), ".c {}");
    assert!(change(
        &mut index,
        &[],
        &[&root.join("sub")],
        &Opened::new()
    ));
    assert_eq!(names(&index, &page), ["a", "b", "c"]);
    // 同じ内容なら、変わらない。
    assert!(!change(
        &mut index,
        &[],
        &[&root.join("sub")],
        &Opened::new()
    ));
    // 名前の始まりが同じだけのものは、別のもの。
    assert!(index.knows(&root.join("sub")) && !index.knows(&root.join("su")));

    // 開いている文書は、ディスクになくても残る。
    let edited = root.join("sub/b.css");
    let unsaved = opened(&edited, ".unsaved {}");
    change(&mut index, &[&edited], &[], &unsaved);
    fs::remove_dir_all(root.join("sub")).unwrap();
    change(&mut index, &[], &[&root.join("sub")], &unsaved);
    assert_eq!(names(&index, &page), ["a", "unsaved"]);
    change(&mut index, &[], &[&edited], &Opened::new());
    assert_eq!(names(&index, &page), ["a"]);
}

/// 抽出はディスクの内容で行うので、入口かどうかも、保存した内容で決める。
#[test]
fn entries_follow_the_saved_contents() {
    let root = written(
        "index",
        "entries",
        &[("app.css", "@import \"tailwindcss\";")],
    );
    let mut index = load(Folders::new([&root]));
    let entry = root.join("app.css");
    let entries = |index: &Index| index.entries().count();
    assert_eq!(entries(&index), 1);
    index.started(&entry);
    let found = catalog("4.3.5", &["p-4"], &[]);
    index.extracted(&entry, Some(Arc::new(found)), vec![entry.clone()]);

    // 書き換える途中で、読み込む文が崩れても、一覧を捨てない。
    let broken = opened(&entry, "@import \"tailwindcs");
    change(&mut index, &[&entry], &[], &broken);
    assert_eq!(index.catalogs_for(&root.join("page.html")).len(), 1);
    // 新しく書いた入口は、保存するまで抽出しない。
    let other = root.join("other.css");
    let written = opened(&other, "@import \"tailwindcss\";");
    change(&mut index, &[&other], &[], &written);
    assert_eq!(entries(&index), 1);
    write(&other, "@import \"tailwindcss\";");
    change(&mut index, &[], &[&other], &written);
    assert_eq!(entries(&index), 2);
    write(&entry, ".a {}");
    change(&mut index, &[], &[&entry], &broken);
    assert_eq!(entries(&index), 1);
}

#[test]
fn documents_use_the_nearest_entry() {
    let mut index = index(&[]);
    extracted(
        &mut index,
        "tailwind.config.js",
        catalog("3.4.19", &["root"], &[]),
    );
    extracted(&mut index, "a/one.css", catalog("4.3.5", &["one"], &[]));
    extracted(&mut index, "a/two.css", catalog("4.3.5", &["two"], &[]));
    let classes = |index: &Index, name: &str| {
        let catalogs = index.catalogs_for(&path(name)).into_iter();
        let classes = catalogs.flat_map(|catalog| catalog.classes.clone());
        classes.map(String::from).collect::<Vec<_>>()
    };
    assert_eq!(classes(&index, "page.html"), ["one", "two", "root"]);
    assert_eq!(classes(&index, "a/b/page.html"), ["one", "two"]);

    // 遠い入口の抽出は、近い入口のある文書に関わらない。
    index.expire(&HashSet::from([&*path("tailwind.config.js")]), &[]);
    assert!(index.is_extracting(&path("page.html")));
    assert!(!index.is_extracting(&path("a/page.html")));
}

#[test]
fn entries_expire_with_the_files_they_used() {
    let mut index = index(&[]);
    let (entry, theme) = (path("a/app.css"), path("shared/theme.js"));
    extracted(&mut index, "a/app.css", Catalog::default());
    let settle = |index: &mut Index, catalog: Option<Arc<Catalog>>| {
        index.started(&entry);
        index.extracted(&entry, catalog, vec![entry.clone(), theme.clone()]);
    };
    settle(&mut index, None);
    // 失敗しても、前の一覧を使う。
    assert_eq!(index.catalogs_for(&path("page.html")).len(), 1);
    let nothing = HashSet::new();
    for (changed, installed, expected) in [
        ("a/app.css", None, true),
        ("shared/theme.js", None, true),
        // ディレクトリごと消えたとき。
        ("shared", None, true),
        ("a/other.js", None, false),
        ("shared/theme.js.map", None, false),
        ("package-lock.json", Some(""), true),
        ("b/package-lock.json", Some("b"), false),
    ] {
        let changed = path(changed);
        let directory: Option<PathBuf> = installed.map(path);
        let directories: Vec<&Path> = directory.iter().map(PathBuf::as_path).collect();
        let is_found = index.expire(&HashSet::from([&*changed]), &directories);
        assert_eq!(is_found, expected, "{changed:?}");
        assert_eq!(
            index.is_extracting(&path("page.html")),
            expected,
            "{changed:?}"
        );
        settle(&mut index, None);
        assert!(!index.expire(&nothing, &[]));
    }
    // 入口でなくなれば、抽出の結果も捨てる。
    index.apply([(entry.clone(), Some(Arc::new(Summary::default())))], None);
    index.extracted(&entry, Some(Arc::default()), Vec::new());
    assert_eq!(index.catalogs_for(&path("page.html")).len(), 0);
}

fn entry_names(index: &Index, root: &Path) -> Vec<String> {
    let entries = index
        .entries()
        .map(|(path, _)| path.strip_prefix(root).unwrap());
    entries
        .map(|path| path.to_str().unwrap().replace('\\', "/"))
        .collect()
}

/// ほかから読み込まれるだけのものは、入口ではない。依存パッケージを通していても同じ。
#[test]
fn entries_are_found_through_packages() {
    let root = written(
        "index",
        "through",
        &[
            ("web/app.css", "@import 'theme/all.css';"),
            ("web/relative.css", "@import './part.css';"),
            ("web/part.css", "@import 'tailwindcss';"),
            ("web/plain.css", "@import 'theme/plain.css';"),
            ("node_modules/theme/all.css", "@import './base';"),
            ("node_modules/theme/base.css", "@import 'tailwindcss';"),
            ("node_modules/theme/plain.css", ".plain {}"),
            (
                "node_modules/tailwindcss/package.json",
                "{\"style\": \"index.css\"}",
            ),
            ("node_modules/tailwindcss/index.css", "@layer theme;"),
        ],
    );
    let mut index = load(Folders::new([&root]));
    assert_eq!(
        entry_names(&index, &root),
        ["web/app.css", "web/relative.css"]
    );
    let app = root.join("web/app.css");
    index.started(&app);
    index.extracted(&app, Some(Arc::default()), vec![app.clone()]);

    // 編集の途中で、読み込む文が崩れても、一覧を捨てない。
    let broken = opened(&app, "@import 'theme/al");
    change(&mut index, &[&app], &[], &broken);
    assert_eq!(index.catalogs_for(&root.join("web/page.html")).len(), 1);
    assert!(!index.imported().reached[&root].contains(&*root.join("node_modules/theme/all.css")));
    // 依存パッケージのスタイルシートが変われば、それを使う入口だけを抽出し直す。
    index.started(&root.join("web/relative.css"));
    let base = root.join("node_modules/theme/base.css");
    assert!(index.expire(&HashSet::from([&*base]), &[]));
    let pending = index.entries().filter(|(_, entry)| entry.is_pending);
    assert_eq!(pending.map(|(path, _)| path).collect::<Vec<_>>(), [app]);

    // 依存パッケージが Tailwind を使わなくなった。
    write(&base, ".base {}");
    change(&mut index, &[], &[&base], &broken);
    assert_eq!(entry_names(&index, &root), ["web/relative.css"]);
}

/// 入口は作業フォルダーの中だけで使うので、ほかのフォルダーから読み込まれていても残す。
#[test]
fn folders_have_their_own_entries() {
    let root = written(
        "index",
        "own",
        &[
            ("web/app.css", "@import '../ui/theme.css';"),
            ("ui/theme.css", "@import 'tailwindcss';"),
        ],
    );
    let (web, ui) = (root.join("web"), root.join("ui"));
    let mut index = load(Folders::new([&root]));
    assert_eq!(entry_names(&index, &root), ["web/app.css"]);
    index.set_folders(Folders::new([&web, &ui]));
    assert_eq!(entry_names(&index, &root), ["ui/theme.css", "web/app.css"]);
}

/// 名前で読み込む、同じリポジトリの中のパッケージ。
#[cfg(unix)]
#[test]
fn entries_are_found_through_linked_packages() {
    use std::os::unix::fs::symlink;

    let root = written(
        "index",
        "linked",
        &[
            ("apps/web/app.css", "@import '@acme/ui/theme.css';"),
            ("packages/ui/theme.css", "@import 'tailwindcss';"),
        ],
    );
    let scope = root.join("node_modules/@acme");
    fs::create_dir_all(&scope).unwrap();
    symlink(root.join("packages/ui"), scope.join("ui")).unwrap();
    let index = load(Folders::new([&root]));
    assert_eq!(entry_names(&index, &root), ["apps/web/app.css"]);
}

#[test]
fn entries_near_opened_documents_come_first() {
    let mut index = index(&[]);
    for name in ["a/app.css", "b/app.css", "c/d/app.css"] {
        index.apply([(path(name), Some(support::entry()))], None);
    }
    let next = |index: &html_class_taso_lsp::index::Index, opened: &[&str]| {
        let opened: Vec<_> = opened.iter().map(|name| path(name)).collect();
        let next = index.next_entry(opened.iter().map(|path| path.as_path()));
        next.map(std::path::Path::to_owned)
    };
    assert_eq!(next(&index, &[]), Some(path("a/app.css")));
    assert_eq!(
        next(&index, &["c/d/e/page.html"]),
        Some(path("c/d/app.css"))
    );
    assert_eq!(
        next(&index, &["b/page.html", "page.html"]),
        Some(path("b/app.css"))
    );
    index.started(&path("b/app.css"));
    assert_eq!(next(&index, &["b/page.html"]), Some(path("a/app.css")));
}

#[test]
fn class_lists_are_limited_together() {
    let mut index = index(&[]);
    let names: Vec<_> = (0..200_000).map(|at| format!("{at:0>900}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let large = catalog("4.3.5", &names, &[]);
    extracted(&mut index, "a.css", large.clone());
    // 取り直したものは、前のものと入れ替わる。
    assert!(index.has_room(&path("a.css"), &large));
    assert!(!index.has_room(&path("b.css"), &large));
    assert!(index.has_room(&path("b.css"), &catalog("4.3.5", &["a"], &[])));
}

/// 開いているスタイルシートは、索引も補完も、1 度だけ読んだ同じものを使う。
#[test]
fn opened_stylesheets_are_read_once() {
    let mut index = index(&[]);
    let path = path("a.scss");
    let opened = opened(&path, ".a { &-b { @apply p-4; } }");
    assert!(change(&mut index, &[&path], &[], &opened));
    let sheet = &index.file(&path).unwrap().sheet;
    assert!(Arc::ptr_eq(sheet, &opened[&path].sheet()));
    assert_eq!(names(&index, &path), ["a", "a-b"]);
}

/// 入口の版は、使うファイルが変わると、これまでにないものになる。
#[test]
fn entries_get_a_new_version_when_their_files_change() {
    let mut index = index(&[]);
    let (one, two) = (path("a/app.css"), path("b/app.css"));
    let theme = path("shared/theme.js");
    extracted(&mut index, "a/app.css", Catalog::default());
    extracted(&mut index, "b/app.css", Catalog::default());
    let version = |index: &Index, entry: &Path| {
        let mut entries = index.entries();
        entries.find(|(path, _)| *path == entry).unwrap().1.version
    };
    let mut seen = HashSet::from([version(&index, &one), version(&index, &two)]);
    index.started(&one);
    index.extracted(&one, Some(Arc::default()), vec![one.clone(), theme.clone()]);
    // 変更が届いてから抽出するまでに、中身がさらに変わったかもしれない。
    assert!(seen.insert(version(&index, &one)));
    index.started(&one);
    index.extracted(&one, None, vec![one.clone(), theme.clone()]);
    // 失敗したのなら、変わらない。
    assert!(seen.contains(&version(&index, &one)));

    let other = version(&index, &two);
    for changed in [&theme, &one, &theme] {
        assert!(index.expire(&HashSet::from([changed.as_path()]), &[]));
        assert!(seen.insert(version(&index, &one)), "{changed:?}");
        assert_eq!(version(&index, &two), other);
    }
    let before = version(&index, &one);
    let unrelated = path("a/other.js");
    index.expire(&HashSet::from([unrelated.as_path()]), &[]);
    assert_eq!(version(&index, &one), before);
    // 依存パッケージの入れ直し。
    assert!(index.expire(&HashSet::new(), &[&path("a")]));
    assert!(seen.insert(version(&index, &one)));

    // 入口でなくなって、また入口になったもの。
    index.apply([(one.clone(), Some(Arc::new(Summary::default())))], None);
    index.apply([(one.clone(), Some(support::entry()))], None);
    assert!(seen.insert(version(&index, &one)));
}

#[test]
fn the_nearest_entries_come_with_their_catalogs() {
    let mut index = index(&[]);
    assert!(index.nearest_entries(&path("page.html")).is_empty());
    for (entry, name) in [
        ("tailwind.config.js", "root"),
        ("a/two.css", "two"),
        ("a/one.css", "one"),
    ] {
        extracted(&mut index, entry, catalog("4.3.5", &[name], &[]));
    }
    // 抽出できていない入口は、近くても使わない。
    index.apply([(path("a/b/new.css"), Some(support::entry()))], None);
    let nearest = |index: &Index, name: &str| {
        let found = index.nearest_entries(&path(name)).into_iter();
        let found = found.map(|(entry, state, catalog)| {
            assert!(Arc::ptr_eq(state.catalog.as_ref().unwrap(), catalog));
            (entry.to_owned(), catalog.classes[0].to_string())
        });
        found.collect::<Vec<_>>()
    };
    let both = [
        (path("a/one.css"), "one".to_owned()),
        (path("a/two.css"), "two".to_owned()),
    ];
    assert_eq!(nearest(&index, "a/b/page.html"), both);
    assert_eq!(nearest(&index, "a/page.html"), both);
    let catalogs: Vec<_> = index.catalogs_for(&path("a/page.html"));
    let classes = catalogs.iter().map(|catalog| &*catalog.classes[0]);
    assert_eq!(classes.collect::<Vec<_>>(), ["one", "two"]);
    // 作業フォルダーの外。
    assert!(index.nearest_entries(Path::new("/q/page.html")).is_empty());
}
