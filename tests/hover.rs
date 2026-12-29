//! ホバーのうち、Tailwind に何を尋ねるか。

use html_class_taso_lsp::hover::hover;
use html_class_taso_lsp::index::Index;
use html_class_taso_lsp::tailwind::Catalog;

use support::{catalog, extracted, index, page, path};

#[allow(dead_code, reason = "一部だけを使う")]
mod support;

const OWN: &str = ".btn {} .p-4 {} .hover\\:p-4 {} .w-1\\/2 {} .tw\\:p-4 {} .p-\\[3px\\] {}";

/// クラス `name` のホバーで見せる規則の数と、尋ねる入口の名前。
fn asked(index: &Index, name: &str) -> (usize, Vec<String>) {
    let source = format!("<p class=\"{name}\">");
    let page = page("page.html", &source);
    let found = hover(index, &path("page.html"), &page, 10, |_| Some(OWN.into()));
    let Some(found) = found else {
        return (0, Vec::new());
    };
    let sources = found.question.map(|question| {
        assert_eq!(question.name, name);
        question.sources
    });
    let names = sources.unwrap_or_default().into_iter();
    let names = names.map(|source| source.entry.file_name().unwrap().display().to_string());
    (found.rules.len(), names.collect())
}

fn with(sheet: &str, catalogs: &[(&str, Catalog)]) -> Index {
    let mut index = index(&[("own.css", sheet)]);
    for (name, catalog) in catalogs {
        extracted(&mut index, name, catalog.clone());
    }
    index
}

/// 答えを待つと遅れるので、スタイルシートにあって、どの一覧にもないクラスは尋ねない。
#[test]
fn classes_of_stylesheets_are_answered_at_once() {
    let index = with(
        OWN,
        &[("app.css", catalog("4.3.5", &["p-4", "w-1/2"], &["hover"]))],
    );
    let entry = vec!["app.css".to_owned()];
    assert_eq!(asked(&index, "btn"), (1, vec![]));
    assert_eq!(asked(&index, "p-[3px]"), (1, vec![]));
    for name in ["p-4", "hover:p-4", "w-1/2"] {
        assert_eq!(asked(&index, name), (1, entry.clone()), "{name}");
    }
    // スタイルシートになければ、一覧になくても尋ねる。`p-13` など、一覧にない有効なクラスがある。
    for name in ["p-13", "none", "md:p-[4px]"] {
        assert_eq!(asked(&index, name), (0, entry.clone()), "{name}");
    }
}

#[test]
fn listed_names_are_found_behind_variants_and_marks() {
    let classes = ["p-4", "-m-4", "bg-red", "w-1/2"];
    let three = catalog("3.4.19", &classes, &[]);
    let four = catalog("4.3.5", &classes, &[]);
    let mut prefixed = four.clone();
    prefixed.prefix = Some("tw".into());
    let other = || catalog("4.3.5", &[], &[]);
    // 一覧にあれば、名前の順では後ろの入口でも、先に尋ねる。
    let is_first = |catalog: &Catalog, name: &str| {
        let index = with("", &[("a.css", other()), ("b.css", catalog.clone())]);
        let (_, sources) = asked(&index, name);
        assert_eq!(sources.len(), 2, "{name}");
        sources[0] == "b.css"
    };
    for (catalog, name, expected) in [
        (&four, "p-4", true),
        (&four, "[&:hover]:md:-m-4", true),
        (&four, "!p-4", true),
        (&four, "hover:p-4!", true),
        (&four, "bg-red/50", true),
        (&four, "w-1/2", true),
        (&four, "w-1/3", false),
        (&four, "p-5", false),
        (&four, "p-", false),
        (&three, "md:!p-4", true),
        // 後ろの `!` は、v4 から。
        (&three, "p-4!", false),
        (&prefixed, "tw:p-4", true),
        (&prefixed, "tw:hover:p-4", true),
        (&prefixed, "p-4", false),
        (&prefixed, "hover:tw:p-4", false),
    ] {
        assert_eq!(
            is_first(catalog, name),
            expected,
            "{} {name}",
            catalog.version
        );
    }
}

#[test]
fn entries_keep_their_order_when_all_or_none_know_the_name() {
    let known = || catalog("4.3.5", &["p-4"], &[]);
    let index = with("", &[("a.css", known()), ("b.css", known())]);
    for name in ["p-4", "none"] {
        assert_eq!(asked(&index, name).1, ["a.css", "b.css"], "{name}");
    }
}
