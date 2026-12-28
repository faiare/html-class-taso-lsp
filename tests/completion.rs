//! `class` の値の中の候補の、選び方と並べ方と書き方。

use html_class_taso_lsp::completion::{ItemKind, MAX_ITEMS};
use html_class_taso_lsp::definition::declarations;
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

/// `c-0` から `c-{count - 1}` までを、ばらばらの順に宣言するスタイルシート。`count` は 7 の倍数でない。
fn scattered(count: usize) -> String {
    let numbers = (1..=count).map(|at| at * 7 % count);
    numbers
        .map(|number| format!(".c-{number} {{}}\n"))
        .collect()
}

/// 候補が多いと、途中で絞りながら集める。すべてを並べてから切ったものと、同じになる。
#[test]
fn many_candidates_are_cut_after_sorting() {
    // 200 は一度に返す数、800 は途中で絞る数。
    for count in [199, 200, 201, 799, 800, 801, 1600, 5000] {
        let index = index(&[("a.css", &scattered(count))]);
        for value in ["$0", "c$0", "C-$0", "-$0"] {
            let source = format!("<p class=\"{value}\">");
            let found = completed(&index, "page.html", &source).0.unwrap();
            let labels: Vec<_> = found.items.into_iter().map(|item| item.label).collect();
            let expected = (0..count.min(MAX_ITEMS)).map(|number| format!("c-{number}"));
            assert_eq!(labels, expected.collect::<Vec<_>>(), "{count} {value}");
            assert_eq!(found.is_incomplete, count > MAX_ITEMS, "{count} {value}");
        }
    }
}

/// 絞った後に現れた、よりよく合うものも残る。
#[test]
fn a_better_match_is_kept_after_many_others() {
    let source = format!("{}.c {{}} .xc {{}}", scattered(5000));
    let index = index(&[("a.css", &source)]);
    let found = labels(&index, "c$0");
    assert_eq!(found.len(), MAX_ITEMS);
    assert_eq!(found[..3], ["c", "c-0", "c-1"]);
    assert!(!found.contains(&"xc".to_owned()));
}

/// 同じ名前は、多くても、近くのファイルのものだけを 1 度だけ出す。もう書かれたものは出さない。
#[test]
fn repeated_names_among_many_are_offered_once() {
    for (count, is_incomplete) in [(150, false), (1000, true)] {
        let sheet = scattered(count);
        let mut index = index(&[("far/a.css", &sheet), ("near/b.css", &sheet)]);
        let utilities: Vec<String> = (0..count).rev().map(|at| format!("c-{at}")).collect();
        let mut utilities: Vec<&str> = utilities.iter().map(String::as_str).collect();
        utilities.push("c-0a");
        extracted(
            &mut index,
            "app.css",
            catalog("4.3.5", &utilities, &["c-v"]),
        );

        let source = "<p class=\"c-3 $0\">";
        let found = completed(&index, "near/page.html", source).0.unwrap();
        assert_eq!(found.is_incomplete, is_incomplete, "{count}");
        let of = |kind: ItemKind| {
            let items = found.items.iter().filter(move |item| item.kind == kind);
            items.map(|item| (item.label.clone(), item.origin.clone()))
        };
        let shown = if is_incomplete { MAX_ITEMS } else { count };
        let numbers = (0..count).filter(|number| *number != 3);
        let expected = numbers.map(|number| (format!("c-{number}"), "near/b.css".to_owned()));
        let expected: Vec<_> = expected.take(shown - 1).collect();
        assert_eq!(of(ItemKind::Class).collect::<Vec<_>>(), expected, "{count}");
        // 絞られなければ、Tailwind にだけあるものも出る。
        let own: Vec<_> = of(ItemKind::Utility).map(|(label, _)| label).collect();
        assert_eq!(own == ["c-0a"], !is_incomplete, "{own:?}");
        let variants: Vec<_> = of(ItemKind::Variant).map(|(label, _)| label).collect();
        assert_eq!(variants, ["c-v:"], "{count}");
    }
}

/// 選ぶとコードになる名前は、書き換えるか、出さない。
#[test]
fn names_do_not_become_code() {
    let names = [
        "ok",
        "x${y}",
        "x{y}",
        "x{{y}}",
        "x@if(y)",
        "x\u{202e}y",
        "x\ny",
    ];
    let mut index = index(&[]);
    extracted(&mut index, "app.css", catalog("4.3.5", &names, &[]));
    let texts = |name: &str, source: &str| {
        let (found, _) = completed(&index, name, source);
        let items = found.unwrap().items.into_iter();
        items.map(|item| item.text).collect::<Vec<_>>()
    };
    let plain = ["ok", "x${y}", "x{y}"];
    assert_eq!(texts("a.html", "<p class=\"$0\">"), ["ok"]);
    assert_eq!(texts("a.svelte", "<p class=\"$0\">"), ["ok"]);
    assert_eq!(texts("a.blade.php", "<p class=\"$0\">"), ["ok"]);
    assert_eq!(texts("a.tsx", "<p className={'$0'}/>"), plain);
    assert_eq!(
        texts("a.tsx", "<p className={`$0`}/>"),
        ["ok", "x\\${y}", "x{y}"]
    );
    assert_eq!(
        texts("a.vue", "<template><p :class=\"`$0`\"/></template>"),
        ["ok", "x\\${y}", "x{y}"]
    );
    assert_eq!(
        texts("a.vue", "<template><p :class=\"['$0']\"/></template>"),
        plain
    );
}

/// `@apply` には、Tailwind のクラスと、v3 では同じスタイルシートのクラスを書ける。
#[test]
fn only_applicable_names_are_offered_in_apply() {
    let sheet = ".p-own {} .a { @apply $0; }";
    let component = "<style>.p-own {} .a { @apply $0; }</style>";
    for (mut index, own) in [(v3(), true), (v4(), false)] {
        let summary = support::index(&[("other.css", ".p-other {}")]);
        let other = summary.file(&support::path("other.css")).unwrap().clone();
        index.apply([(support::path("other.css"), Some(other.into()))], None);
        for (name, source, origin) in [
            ("b.css", sheet, "b.css"),
            ("b.module.css", sheet, "b.module.css"),
            ("b.scss", sheet, "b.scss"),
            ("b.vue", component, "<style>"),
        ] {
            let source = source.replace("$0", "m-4 hover:p$0");
            let (found, _) = completed(&index, name, &source);
            let items = found.unwrap().items.into_iter();
            let items: Vec<_> = items.map(|item| (item.label, item.origin)).collect();
            let has = |label: &str| items.iter().any(|(found, _)| found == label);
            assert!(has("p-4") && !has("p-other"), "{name}: {items:?}");

            let source = source.replace("hover:", "");
            let (found, _) = completed(&index, name, &source);
            let mut items = found.unwrap().items.into_iter();
            let found = items.find(|item| item.label == "p-own");
            let expected = own.then(|| origin.to_owned());
            assert_eq!(found.map(|item| item.origin), expected, "{name}");
        }
    }
}

#[test]
fn nothing_is_offered_in_stylesheets_outside_apply() {
    for source in [
        ".p$0 { @apply p-4; }",
        ".a { p$0: x; @apply p-4; }",
        ".a { @apply p-4; p$0 }",
        ".a { @app$0 }",
        ".a { @apply$0 p-4; }",
        ".a { @apply /* p$0 */ p-4; }",
    ] {
        let (found, _) = completed(&v4(), "b.css", source);
        assert_eq!(found, None, "{source}");
    }
}

/// `$0` で出る、スタイルシートのクラス。
fn own(index: &Index, name: &str, source: &str) -> Vec<String> {
    let items = completed(index, name, source).0.unwrap().items.into_iter();
    let own = items.filter(|item| item.kind == ItemKind::Class);
    own.map(|item| item.label).collect()
}

/// `<style>` は、1 つずつ別のスタイルシートになる。
#[test]
fn only_the_same_style_element_is_applied() {
    let one = "<style>.one {} .y { @apply $1; }</style>\n";
    let two = "<style module>.two {} .z { @apply $2; }</style>\n<p class=\"$3\">";
    let source = format!("{one}{two}");
    let at = |mark: &str| {
        let source = source.replace(mark, "$0");
        ["$1", "$2", "$3"]
            .iter()
            .fold(source, |source, mark| source.replace(mark, ""))
    };
    assert_eq!(own(&v3(), "a.vue", &at("$1")), ["one"]);
    assert_eq!(own(&v3(), "a.vue", &at("$2")), ["two"]);
    assert_eq!(own(&v3(), "a.vue", &at("$3")), ["one", "y"]);
    assert!(own(&v4(), "a.vue", &at("$2")).is_empty());
}

/// 自分や外側の規則のクラスは、`@apply` すると循環する。
#[test]
fn names_around_the_cursor_are_not_applied() {
    let source = ".a {} .b .c { @apply $0; } .c {} .d {}";
    assert_eq!(own(&v3(), "a.css", source), ["a", "d"]);
    let source = ".a { .b { @apply $0; } } .c {}";
    assert_eq!(own(&v3(), "a.scss", source), ["c"]);
    let applied = |index: &Index| {
        let found = completed(index, "a.css", ".p-4 { @apply p$0; }").0.unwrap();
        found.items.iter().any(|item| item.label == "p-4")
    };
    assert!(!applied(&v3()) && applied(&v4()));
}

#[test]
fn names_that_change_the_stylesheet_are_not_applied() {
    let source = r#".b\;c {} .b\}d {} .q\"e {} .q\'e {} .x\/\*y {} .s\\t {} .f\:g {} .f\/h {} .a { @apply $0; }"#;
    assert_eq!(own(&v3(), "a.css", source), ["f/h", "f:g"]);
}

/// 絵文字や CRLF の後ろでも、範囲は書かれた所を指す。
#[test]
fn ranges_in_apply_are_exact() {
    let source = "/* 日本😀 */\r\n.a {\r\n  @apply m-4\r\n    hover:p$0\r\n  color: red;\r\n}";
    let (found, source) = completed(&v4(), "a.css", source);
    assert_eq!(found.unwrap().range.of(&source), "p");
}

/// 自分や外側の規則のクラスも、宣言は見せる。
#[test]
fn applied_names_point_to_the_same_style_element() {
    let one = "<style>.one {} .a { @apply one a two; }</style>";
    let source = format!("{one}<style module>.two {{}} .b {{ @apply two one; }}</style>");
    let page = support::page("a.vue", &source);
    let declared = |index: &Index, written: &str, name: &str| {
        let offset = source.find(written).unwrap() + written.find(name).unwrap();
        let offset = u32::try_from(offset).unwrap();
        let found = declarations(index, &support::path("a.vue"), &page, offset)?;
        Some(found.places[0].rule.of(&source).to_owned())
    };
    let index = v3();
    assert_eq!(declared(&index, "one a two", "one").unwrap(), ".one {}");
    assert!(
        declared(&index, "one a two", "a t")
            .unwrap()
            .starts_with(".a {")
    );
    assert_eq!(declared(&index, "one a two", "two"), None);
    assert_eq!(declared(&index, "two one", "two").unwrap(), ".two {}");
    assert_eq!(declared(&index, "two one", "one"), None);
    assert_eq!(declared(&v4(), "one a two", "one"), None);
}
