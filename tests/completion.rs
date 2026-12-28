//! `class` の値の中の候補の、選び方と並べ方と書き方。

use html_class_taso_lsp::completion::{ItemKind, MAX_ITEMS};
use html_class_taso_lsp::index::Index;
use html_class_taso_lsp::tailwind::{Catalog, Modifiers, Variant};

use support::{catalog, completed, extracted, index};

#[allow(dead_code, reason = "一部だけを使う")]
mod support;

/// `class` の値 `value` の `$0` の所で出る候補と、選んだ後の値。
fn chosen(index: &Index, value: &str) -> Vec<(String, String)> {
    let source = format!("<p class=\"{value}\">");
    let (found, source) = completed(index, "page.html", &source);
    let found = found.unwrap();
    let items = found.items.into_iter().map(|item| {
        let (start, end) = (found.range.start as usize, found.range.end as usize);
        let after = format!("{}{}{}", &source[..start], item.text, &source[end..]);
        let value = after["<p class=\"".len()..after.len() - 2].to_owned();
        (item.label, value)
    });
    items.collect()
}

fn labels(index: &Index, value: &str) -> Vec<String> {
    let items = chosen(index, value).into_iter();
    items.map(|(label, _)| label).collect()
}

fn values(index: &Index, value: &str) -> Vec<String> {
    let items = chosen(index, value).into_iter();
    items.map(|(_, value)| value).collect()
}

fn v3() -> Index {
    let mut index = index(&[]);
    let classes = ["p-4", "-m-4", "m-4", "w-1/2"];
    extracted(
        &mut index,
        "tailwind.config.js",
        catalog("3.4.19", &classes, &["hover", "md"]),
    );
    index
}

fn v4() -> Index {
    let mut index = index(&[]);
    let classes = ["-m-4", "bg-red-500", "m-4", "p-4", "w-1/2"];
    let mut catalog = catalog("4.3.5", &classes, &["hover", "md"]);
    catalog.modifiers = vec![Modifiers {
        values: ["5", "50"].map(Into::into).into(),
        classes: vec![1],
    }];
    catalog.variants.push(Variant {
        name: "group".into(),
        is_arbitrary: true,
        has_dash: true,
        values: vec!["hover".into(), "focus".into()],
    });
    extracted(&mut index, "app.css", catalog);
    index
}

#[test]
fn better_matches_come_first() {
    let files = [(
        "a.css",
        ".card-title {} .title {} .title-10 {} .title-2 {} .Title-x {} .subtitle {} .other {}",
    )];
    let index = index(&files);
    let expected = [
        "title",
        "title-2",
        "title-10",
        "Title-x",
        "card-title",
        "subtitle",
    ];
    assert_eq!(labels(&index, "title$0"), expected);
    assert_eq!(labels(&index, "none$0"), [""; 0]);
}

#[test]
fn negative_values_wait_for_a_dash() {
    for index in [v3(), v4()] {
        assert_eq!(labels(&index, "m$0")[..2], ["m-4", "md:"]);
        assert_eq!(labels(&index, "-m$0"), ["-m-4"]);
        assert_eq!(values(&index, "hover:-m$0"), ["hover:-m-4"]);
    }
}

#[test]
fn only_the_part_after_the_variants_is_replaced() {
    let index = v4();
    for (typed, after) in [
        ("p$0", "p-4"),
        ("hover:p$0", "hover:p-4"),
        ("md:group-hover:p$0", "md:group-hover:p-4"),
        ("group-hover/side:p$0", "group-hover/side:p-4"),
        ("data-[a=b:c]:p$0", "data-[a=b:c]:p-4"),
        ("[&>p]:p$0", "[&>p]:p-4"),
        ("a hover:p$0-8 b", "a hover:p-4 b"),
        ("hover:md$0", "hover:md:"),
    ] {
        assert_eq!(values(&index, typed)[0], after, "{typed}");
    }
    // 括弧の中は、名前ではない。
    assert_eq!(labels(&index, "[&:ho$0"), [""; 0]);
    assert_eq!(labels(&index, "p-[$0"), [""; 0]);
}

#[test]
fn important_marks_are_kept() {
    assert_eq!(values(&v3(), "hover:!p$0"), ["hover:!p-4"]);
    assert_eq!(values(&v4(), "!p$0"), ["!p-4"]);
    assert_eq!(values(&v4(), "hover:p$0!"), ["hover:p-4!"]);
    // `!` の後ろに、バリアントは書けない。
    assert_eq!(labels(&v3(), "!m$0"), ["m-4", "-m-4"]);
    // Tailwind がなければ、ただの文字。
    assert_eq!(labels(&index(&[("a.css", ".p-4 {}")]), "!p$0"), [""; 0]);
}

#[test]
fn modifiers_follow_their_classes() {
    let index = v4();
    assert_eq!(
        labels(&index, "bg-red-500/$0"),
        ["bg-red-500/5", "bg-red-500/50"]
    );
    assert_eq!(
        values(&index, "hover:bg-red-500/50$0"),
        ["hover:bg-red-500/50"]
    );
    assert_eq!(labels(&index, "p-4/$0"), [""; 0]);
    assert_eq!(labels(&index, "w-1/$0"), ["w-1/2"]);
}

#[test]
fn prefixes_are_written_as_the_version_expects() {
    let mut old = index(&[]);
    extracted(
        &mut old,
        "tailwind.config.js",
        catalog("3.4.19", &["tw-p-4", "-tw-m-4"], &["hover"]),
    );
    assert_eq!(labels(&old, "hover:tw-$0"), ["tw-p-4", "-tw-m-4"]);
    assert_eq!(labels(&old, "-$0")[0], "-tw-m-4");

    let mut new = index(&[]);
    let catalog = Catalog {
        prefix: Some("tw".into()),
        ..catalog("4.3.5", &["p-4"], &["hover"])
    };
    extracted(&mut new, "app.css", catalog);
    assert_eq!(labels(&new, "$0"), ["tw:"]);
    assert_eq!(labels(&new, "p$0"), [""; 0]);
    assert_eq!(labels(&new, "tw:$0"), ["p-4", "hover:"]);
    assert_eq!(values(&new, "tw:hover:p$0"), ["tw:hover:p-4"]);
    // 接頭辞は、いちばん前にだけ書ける。
    assert_eq!(labels(&new, "hover:$0"), [""; 0]);
}

#[test]
fn written_classes_are_not_offered_again() {
    let mut index = v4();
    index.apply(
        support::index(&[("a.css", ".p-4 {} .p-5 {}")])
            .files()
            .map(|(path, summary)| (path.to_path_buf(), Some(summary.clone()))),
        None,
    );
    assert_eq!(
        labels(&index, "p-4 $0p"),
        [
            "p-5",
            "bg-red-500",
            "m-4",
            "w-1/2",
            "group-focus:",
            "group-hover:",
            "hover:",
            "md:",
            "-m-4",
        ]
    );
    // 今いる名前と、バリアントの違うものは出す。
    assert_eq!(labels(&index, "p-4$0"), ["p-4"]);
    assert_eq!(labels(&index, "p-4 hover:p$0"), ["p-4"]);
    assert_eq!(labels(&index, "hover:p-4 hover:p-$0"), [""; 0]);
    assert_eq!(labels(&index, "p-4! p-$0!"), ["p-5"]);
}

#[test]
fn classes_of_stylesheets_win_over_the_same_utilities() {
    let mut index = index(&[("css/a.css", ".p-4 {}"), ("b.css", ".p-4 {}")]);
    let classes = ["p-4", "p-5"];
    extracted(&mut index, "app.css", catalog("4.3.5", &classes, &[]));
    let source = "<style>.p-6 {}</style><p class='p-$0'>";
    let (found, _) = completed(&index, "css/page.html", source);
    let items = found.unwrap().items.into_iter();
    let items: Vec<_> = items
        .map(|item| (item.kind, item.label, item.origin))
        .collect();
    let expected = [
        // 近くのもの。
        (ItemKind::Class, "p-4", "css/a.css"),
        (ItemKind::Class, "p-6", "<style>"),
        (ItemKind::Utility, "p-5", "Tailwind CSS 4.3.5"),
    ];
    assert_eq!(
        items,
        expected.map(|(kind, label, origin)| (kind, label.into(), origin.into()))
    );
}

/// Tailwind の生成した CSS の、`hover:p-4` という名前。
#[test]
fn classes_with_colons_are_completed_after_the_colon() {
    let index = index(&[(
        "out.css",
        r".hover\:p-4:hover {} .hover\:p-5:hover {} .p-6 {}",
    )]);
    let expected = [("hover:p-4", "hover:p-4"), ("hover:p-5", "hover:p-5")];
    let expected = expected.map(|(label, value)| (label.to_owned(), value.to_owned()));
    assert_eq!(chosen(&index, "hover:p$0"), expected);
    assert_eq!(chosen(&index, "ho$0"), expected);
}

#[test]
fn names_are_escaped_for_the_place() {
    let index = index(&[("a.css", r#".a\&b {} .a\22 c {} .a\ d {}"#)]);
    let values = values(&index, "a$0");
    assert_eq!(values, ["a&#34;c", "a&#38;b"]);
}

/// 候補が多くても、数に上限があり、バリアントも出る。
#[test]
fn long_lists_are_cut() {
    let names: Vec<String> = (0..20_000).map(|at| format!("h-{at}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut index = index(&[]);
    extracted(&mut index, "app.css", catalog("4.3.5", &names, &["hover"]));
    let source = |typed: &str| format!("<p class='{typed}$0'>");
    let (found, _) = completed(&index, "page.html", &source("h"));
    let found = found.unwrap();
    assert!(found.is_incomplete);
    assert_eq!(found.items.len(), MAX_ITEMS);
    assert_eq!(found.items[1].label, "h-1");
    assert_eq!(found.items[MAX_ITEMS - 1].label, "hover:");
    let (found, _) = completed(&index, "page.html", &source("h-1999"));
    let found = found.unwrap();
    assert!(!found.is_incomplete);
    assert_eq!(found.items.len(), 11);
}

/// 抽出の途中は、続きを打つと候補が増えうる。
#[test]
fn lists_are_incomplete_until_the_extraction_ends() {
    let mut index = index(&[("a.css", ".a {}")]);
    let entry = support::path("app.css");
    index.apply([(entry.clone(), Some(support::entry()))], None);
    let state = |index: &Index| {
        let (found, _) = completed(index, "page.html", "<p class='$0'>");
        let found = found.unwrap();
        (found.items.len(), found.is_incomplete)
    };
    assert_eq!(state(&index), (1, true));
    index.started(&entry);
    assert_eq!(state(&index), (1, true));
    index.extracted(&entry, None, Vec::new());
    assert_eq!(state(&index), (1, false));
}

/// 引用符のない所には、そのまま書ける名前だけを出す。
#[test]
fn only_writable_names_are_offered_without_quotes() {
    let mut index = index(&[(
        "a.css",
        ".on {} .on-top {} .on\\/off {} .on\\=x {} .\\31 on {}",
    )]);
    let found = catalog("4.3.5", &["one", "w-on"], &["on"]);
    extracted(&mut index, "app.css", found);
    let all = [
        "on", "on-top", "on/off", "on=x", "on:", "one", "1on", "w-on",
    ];
    for (name, source, expected) in [
        (
            "a.vue",
            "<template><p :class=\"{ on$0: x }\"/></template>",
            vec!["on", "one"],
        ),
        ("a.tsx", "cn({ on$0: x })", vec!["on", "one"]),
        ("a.tsx", "cn({ 'on$0': x })", all.to_vec()),
        (
            "a.svelte",
            "<p class:on$0={x}>",
            vec!["on", "on-top", "on:", "one", "1on", "w-on"],
        ),
        ("a.html", "<p class=on$0>", all.to_vec()),
    ] {
        let (found, _) = completed(&index, name, source);
        let mut labels: Vec<_> = found
            .unwrap()
            .items
            .into_iter()
            .map(|item| item.label)
            .collect();
        let mut expected = expected.clone();
        labels.sort_unstable();
        expected.sort_unstable();
        assert_eq!(labels, expected, "{source}");
    }
}
