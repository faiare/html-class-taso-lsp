//! スタイルシートの宣言するクラスと、読み込むファイルの読み取り。

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use html_class_taso_lsp::language::{Host, Language, Syntax};
use html_class_taso_lsp::styles::{
    self, Applied, Class, Sheet, Style, blocks, may_be_applied, read,
};
use html_class_taso_lsp::text::TextRange;
use rayon::prelude::*;

const ALL: [Syntax; 3] = [Syntax::Css, Syntax::Scss, Syntax::Less];

/// `<style>` の宣言する、`class` に書けるクラス。
fn embedded(source: &str, host: Host) -> Vec<Class> {
    let styles = styles::embedded(source, host).into_iter();
    let styles = styles.filter(|style| !style.block.is_module);
    let classes = styles.flat_map(|style| style.sheet.classes.clone());
    classes.collect()
}

fn embedded_applied(source: &str, host: Host) -> Vec<Applied> {
    let styles = styles::embedded(source, host).into_iter();
    styles.flat_map(|style| style.applied).collect()
}

fn applied(source: &str, syntax: Syntax) -> Vec<Applied> {
    Style::whole(source, syntax).applied
}

fn names(classes: &[Class]) -> String {
    let names: Vec<_> = classes.iter().map(|class| &*class.name).collect();
    names.join(" ")
}

/// `source` のクラスの名前が、空白で区切った `expected` か。
#[track_caller]
fn check(syntax: Syntax, source: &str, expected: &str) {
    let sheet = read(source, syntax);
    assert_eq!(names(&sheet.classes), expected, "{syntax:?}: {source}");
}

/// どの書き方でも同じか。
#[track_caller]
fn check_all(source: &str, expected: &str) {
    for syntax in ALL {
        check(syntax, source, expected);
    }
}

fn imports(syntax: Syntax, source: &str) -> Vec<String> {
    let sheet = read(source, syntax);
    let targets = sheet.imports.into_iter().map(|import| {
        assert_eq!(import.range.of(source), &*import.target);
        import.target.into()
    });
    targets.collect()
}

#[test]
fn escaped_names_are_restored() {
    for (source, expected) in [
        (r".md\:flex {}", "md:flex"),
        (r".w-1\/2 {} .p-0\.5 {}", "w-1/2 p-0.5"),
        (r".\31 0 {}", "10"),
        (r".\31 0.b {}", "10 b"),
        (r".\000031a {}", "1a"),
        (".\\31\r\n0 {}", "10"),
        (r".a\{b {}", "a{b"),
        (r".\[\&\:hover\]\:x:hover {}", "[&:hover]:x"),
        (r".あ-\3042 {}", "あ-あ"),
        (
            r".\0 {} .\d800 {} .\110000 {}",
            "\u{fffd} \u{fffd} \u{fffd}",
        ),
        (r".-a {} .--b {} ._c {} .-\31 {}", "-a --b _c -1"),
        (r"foo\.bar .c {}", "c"),
    ] {
        check_all(source, expected);
    }
    let source = r".a, .md\:p-1\.5:hover { x: y }";
    let class = &read(source, Syntax::Css).classes[1];
    assert_eq!(class.range.of(source), r"md\:p-1\.5");
}

#[test]
fn only_classes_of_selectors_are_read() {
    for (source, expected) in [
        (".a.b > .c + .d ~ .e .f, .g {}", "a b c d e f g"),
        (
            ":is(.a, .b):not(.c):where(.d .e):has(> .f) {}",
            "a b c d e f",
        ),
        ("li:nth-child(2n + 1 of .a)::part(b.c) {}", "a c"),
        ("::slotted(.a) {} :host(.b) {}", "a b"),
        ("a[href$='.pdf'] {} [data-a=b.c].d {} [a=\"]\"].e {}", "d e"),
        ("/* .a {} */ .b /* .c */ .d {}", "b d"),
        (".a { background: url(a.b) } .c {}", "a c"),
        (".a { background: url( 'x{.b{' ) } .c {}", "a c"),
        (".a { src: url(data:x;y,{.b{) } .c {}", "a c"),
        (".a { background: URL(//x.y/z) } .c {}", "a c"),
        (
            ".a { content: '}.b{' ; content: \"\\\"}.b{\" } .c {}",
            "a c",
        ),
        (".a { width: .5em; margin: 1.5px } .5 {} . {} .- {}", "a"),
        (".a { .b { &.c {} & > .d {} } .e & {} }", "a b c d e"),
        ("a:hover{} b:not(.c){} .d:hover{}", "c d"),
        (".a { color: red }; .b {}", "a b"),
        ("\u{feff}.a {}", "a"),
        ("", ""),
    ] {
        check_all(source, expected);
    }
    check(Syntax::Css, ".a { &-b {} &.c {} }", "a c");
}

#[test]
fn at_rules_are_not_selectors() {
    for (source, expected) in [
        ("@media (min-width: 1.5em) { .a {} }", "a"),
        ("@layer a.b, c; @layer d.e { .f {} }", "f"),
        ("@supports selector(.a:has(.b)) { .c {} }", "c"),
        ("@container x (width > 1.5em) { .a { .b {} } }", "a b"),
        ("@keyframes a.b { 50.5% { x: y } .c {} } .d {}", "d"),
        ("@-WebKit-Keyframes a { from {} .b {} } .d {}", "d"),
        // `.card` を付けた要素に当たるのは、`@scope` の中の規則。
        (
            "@scope (.card) to (.content > .x) { .a {} }",
            "card content x a",
        ),
        (".a { --x: { .b { c: d } }; .c {} }", "a c"),
        (".a { --x:{.b{}} .c {} } .d {}", "a c d"),
        ("@font-face { src: url(a.b) } .a {}", "a"),
        ("@page :first { @top-left { x: y } } .a {}", "a"),
        ("@property --a.b { x: y } .a {}", "a"),
    ] {
        check_all(source, expected);
    }
}

#[test]
fn the_syntax_of_tailwind_is_passed_over() {
    let source = r#"
@import "tailwindcss" prefix(tw) source("../a.b");
@plugin "@tailwindcss/typography" { className: x.y; }
@source not inline("{hover:,}p-{1,2}");
@custom-variant dark (&:where(.dark, .dark *));
@custom-variant wide { @media (width > 1.5em) { @slot; } }
@theme inline { --color-*: initial; --a: 1.5rem; @keyframes x { 5.5% { y: z } } }
@utility tab-* { tab-size: --value(integer); }
@utility box { &:hover { x: y } }
.btn { @apply px-1.5 hover:bg-[url('a;b.c')]; @variant dark { .icon { x: y } } }
@layer components { .card { @apply p-4 } }
"#;
    check(Syntax::Css, source, "btn icon card");
    assert_eq!(imports(Syntax::Css, source), ["tailwindcss"]);
}

#[test]
fn ampersands_are_expanded() {
    for syntax in [Syntax::Scss, Syntax::Less] {
        for (source, expected) in [
            (".a { &-b { &_c {} } &__d {} &1 {} }", "a a-b a-b_c a__d a1"),
            (".a, .b { &-c, &-d { &.e {} } }", "a b a-c b-c a-d b-d e"),
            (".x .a.b { &-c {} }", "x a b b-c"),
            (".a { .b & { &-c {} } }", "a b a-c"),
            (".a { .b { &-c {} } }", "a b b-c"),
            (".a { &:hover &-b { &-c {} } }", "a a-b a-b-c"),
            (".a { & + &-b {} &:not(&-c) {} }", "a a-b a-c"),
            (".a { @media print { &-b {} } }", "a a-b"),
            (r".a\:b { &-c\.d {} }", "a:b a:b-c.d"),
            // 同じ名前の親からは、1 つだけ。
            (".x .a, .y .a { &-b {} }", "x a y a a-b"),
            // クラスで終わらないものに続けても、クラスにならない。
            (
                ".a { &:hover { &-b {} } &[x] { &-c {} } div { &-d {} } }",
                "a",
            ),
            (".a:not(.b) { &-c {} } #d { &-e {} }", "a b"),
            ("&-a {}", ""),
            (".a {} &-b {}", "a"),
        ] {
            check(syntax, source, expected);
        }
        let source = ".a, .b { x: y;\n  /* z */ &-c, .d { x: y } }";
        let sheet = read(source, syntax);
        let written: Vec<_> = sheet.classes[2..]
            .iter()
            .map(|class| (&*class.name, class.range.of(source), class.rule.of(source)))
            .collect();
        let rule = "&-c, .d { x: y }";
        let expected = [("a-c", "-c", rule), ("b-c", "-c", rule), ("d", "d", rule)];
        assert_eq!(written, expected);
    }
}

#[test]
fn scss_is_read() {
    for (source, expected) in [
        ("// .a {\n.b { // it's }\n &-c {} }", "b b-c"),
        (".a { background: url(//x.y/#{$z}.png) } .b {}", "a b"),
        // 決まらない名前と、それを親にするもの。
        (".a-#{$n} { &-b {} .c {} } .#{$x}-d {} .e {}", "c e"),
        (".a { &-#{$n} { &-b {} } &#{$x} {} #{&}__c {} }", "a"),
        (".a#{\"}\" + '#{\"{\"}'}b .c {}", "c"),
        ("#{$a}.b { &-c {} } .-#{$x} {}", "b b-c"),
        (".a { width: calc(#{$b} + 1px); &-c {} }", "a a-c"),
        (".a { content: \"#{map.get($m, \"}\")}\"; &-b {} }", "a a-b"),
        ("%a { &-b {} .c {} } %d.e {}", "c e"),
        (
            "@mixin m($a: '.b') { .c {} &-d {} .e { &-f {} } }",
            "c e e-f",
        ),
        ("@function f($a) { @return map.get($a, b); } .a {}", "a"),
        (".a { @include m($b...) { &-c {} .d {} } }", "a a-c d"),
        (".a { @include m; @extend .b; @extend %c; &-d {} }", "a a-d"),
        ("$m: (\"a\": .5, b: (c: map.d($e))); .f {}", "f"),
        (
            "@each $k, $v in (a: b.$c) { .d {} } @if $a == .5 { .e {} } @else { .f {} }",
            "d e f",
        ),
        (
            ".a { font: { family: b.$c; } font: 12px/1.5 { family: d } margin: math.div(1, 2) { left: 1 } }",
            "a",
        ),
        (
            ".a { @at-root .b { &-c {} } @at-root { .d {} &-e {} } @at-root &-f {} }",
            "a b b-c d a-e a-f",
        ),
        (".a { @at-root (without: media) { &-b {} } }", "a a-b"),
        // 書かれた式の後ろの `{` は、規則の始まり。
        ("\\#{ .a {} }", "a"),
    ] {
        check(Syntax::Scss, source, expected);
    }
}

#[test]
fn less_is_read() {
    for (source, expected) in [
        ("// .a {\n.b { // it's }\n &-c {} }", "b b-c"),
        (".a-@{n} { &-b {} .c {} } .@{x}-d {} @{e} .f {}", "c f"),
        (".a { &-@{n} { &-b {} } &@{x} {} }", "a"),
        (".m(@a; @b: 2) { .c {} &-d {} } .e {}", "c e"),
        (
            ".m() { x: y } #n() { .p {} } .m (@a) when (@a > 0) { x: y }",
            "p",
        ),
        (
            ".a { .m(); .m; .m() !important; #n > .m(); #n.m(1; 2); .b { x: y } }",
            "a b",
        ),
        (
            ".a { .m({ x: y; .b { x: y } &-c {} }); &-d {} }",
            "a b a-c a-d",
        ),
        (".m(@a, { x: y }, { .b {} }); .c {}", "b c"),
        (
            ".a when (@b = .c) { &-d {} } .e { & when (default()) { &-f {} } }",
            "a a-d e e-f",
        ),
        (".when .a {}", "when a"),
        (".a:extend(.b all) { &-c {} &:extend(.d); }", "a a-c"),
        ("@r: { .a { x: y } &-b {} }; .c { @r(); }", "a c"),
        ("@a: ~\".b{\"; @c: %('%d.e', 1); .f {}", "f"),
        ("@plugin \"a.b\"; @media @phone { .c { x: y } }", "c"),
        (".a { .b; }", "a"),
        (
            "@f: `function () { return this.x } ()`; .a { w: ~`{.b{` }",
            "a",
        ),
        ("@f: `; .a {}", "a"),
    ] {
        check(Syntax::Less, source, expected);
    }
}

#[test]
fn imports_are_read() {
    for (source, expected) in [
        ("@import 'a.css'; @import \"b\";", &["a.css", "b"][..]),
        (
            "@import url(a.css); @import url( 'b' ) ; @IMPORT URL( c?d ) print;",
            &["a.css", "b", "c?d"],
        ),
        (
            "@charset \"utf-8\"; @namespace url(x); @import/**/'a'",
            &["a"],
        ),
        (
            "@import 'a' layer(b.c) supports(display: grid) screen and (width > 1px);",
            &["a"],
        ),
        ("@import 'a' supports(background: url(b)); ", &["a"]),
        ("/* @import 'a'; */ .b { content: \"@import 'c'\" }", &[]),
        ("@import 'a'\n.b {}", &["a"]),
        ("@import ''; @import; @import 'a", &[]),
        ("\u{feff}@import 'a';", &["a"]),
    ] {
        for syntax in ALL {
            assert_eq!(imports(syntax, source), expected, "{syntax:?}: {source}");
        }
    }
    check_all("@import 'a'\n.b {}", "b");
    // 並べて書けるのは SCSS だけ。CSS では、メディアの条件の続き。
    let source = "@import 'a', url(b.css) screen, print, 'c';";
    assert_eq!(imports(Syntax::Scss, source), ["a", "b.css", "c"]);
    assert_eq!(imports(Syntax::Css, source), ["a"]);
    let source =
        "@use 'a' as b with ($c: 'd', $e: 'f'); @forward \"g\" show h, i; .a { @import 'j' }";
    assert_eq!(imports(Syntax::Scss, source), ["a", "g", "j"]);
    assert_eq!(imports(Syntax::Css, "@use 'a'; @forward 'b';"), [""; 0]);
    let source = "@import '#{$a}/b'; @import url(#{$c}); @import 'd';";
    assert_eq!(imports(Syntax::Scss, source), ["d"]);
    let source = "@import (reference, optional) \"a\"; @import (css) url(b); @import \"@{c}/d\";";
    assert_eq!(imports(Syntax::Less, source), ["a", "b"]);
}

#[test]
fn rules_reach_their_closing_brace() {
    let source =
        "a {}\n/* x */ .a { .b { c: '}' } }\n@media x { .c { d: e } }\n@scope (.d) { x {} } .e {";
    let sheet = read(source, Syntax::Css);
    let rules: Vec<_> = sheet
        .classes
        .iter()
        .map(|class| class.rule.of(source))
        .collect();
    let expected = [
        ".a { .b { c: '}' } }",
        ".b { c: '}' }",
        ".c { d: e }",
        "@scope (.d) { x {} }",
        ".e {",
    ];
    assert_eq!(rules, expected);
}

#[test]
fn unfinished_sources_are_read_as_far_as_known() {
    for (source, expected) in [
        (".a { color: red\n .b {} } .c {}", "a b c"),
        (".a { color: var(--x; } .b {}", "a b"),
        (".a { content: 'x; }\n } .b {}", "a b"),
        (".a { background: url(x; }\n .b {}", "a b"),
        ("} .a {} } .b {}", "a b"),
        (".a { .b", "a"),
        (".a, . { } .b {}", "a b"),
        (".a[x { } .b {}", "a b"),
        (".a:not(.b { } .c {}", "a b c"),
        (".a { --x: 1\n .b {} } .c {}", "a b c"),
        (".a {} /* .b {}", "a"),
    ] {
        check_all(source, expected);
    }
    check(Syntax::Scss, "$a: 1\n.b-#{$n { &-c {} } .d {}", "d");
    check(
        Syntax::Less,
        "@a: 1\n.b {} @c: fade(@d, ;\n.e {} .f {}",
        "b e f",
    );
}

/// `<style>` の中身と書き方。
fn found(source: &str, host: Host) -> Vec<(&str, Syntax)> {
    let blocks = blocks(source, host).into_iter();
    let blocks = blocks.map(|block| (block.range.of(source), block.syntax));
    blocks.collect()
}

#[test]
fn style_elements_are_found() {
    use Syntax::{Css, Less, Scss};
    for (source, expected) in [
        ("<style>a</style>", Some(Css)),
        ("<style lang=\"scss\">a</style>", Some(Scss)),
        ("<style scoped lang='less'>a</style>", Some(Less)),
        ("<style lang=scss>a</style >", Some(Scss)),
        ("<style\n  lang = \"postcss\"\n>a</style>", Some(Css)),
        ("<style type=\"text/css\">a</style>", Some(Css)),
        ("<style type=\"text/scss\">a</style>", Some(Scss)),
        ("<style type='text/tailwindcss'>a</style>", Some(Css)),
        (
            "<style lang=\"less\" type=\"text/css\">a</style>",
            Some(Less),
        ),
        ("<style title=\"lang=scss>\">a</style>", Some(Css)),
        ("<style data-lang=\"scss\">a</style>", Some(Css)),
        ("<style lang=\"sass\">a</style>", None),
        ("<style lang=stylus>a</style>", None),
        ("<style type=\"text/template\">a</style>", None),
        ("<!-- <style>a</style> -->", None),
        ("<script>'<style>a</style>'</script>", None),
        ("<textarea><style>a</style></textarea>", None),
        ("<p title='<style>a</style>'>", None),
        ("<styles>a</styles>", None),
        ("<p <style>a</style>", Some(Css)),
        ("<style>a", Some(Css)),
        ("<style", None),
    ] {
        for host in [Host::Html, Host::Vue, Host::Svelte, Host::Astro, Host::Php] {
            let expected: Vec<_> = expected.iter().map(|syntax| ("a", *syntax)).collect();
            assert_eq!(found(source, host), expected, "{host:?}: {source}");
        }
    }
    let source = "<style>a</styles></STYLE><Style>b</style>";
    assert_eq!(found(source, Host::Html), [("a</styles>", Css), ("b", Css)]);
    for source in [
        "<Title><style>a</style>",
        "<script src='x' /><style>a</style>",
    ] {
        assert_eq!(found(source, Host::Vue), [("a", Css)], "{source}");
    }
    let source = "<style module>a</style><style>b</style>";
    assert_eq!(found(source, Host::Vue), [("a", Css), ("b", Css)]);
    let is_module = |host| blocks(source, host)[0].is_module;
    assert!(is_module(Host::Vue) && !is_module(Host::Html));
    assert_eq!(
        names(&embedded(
            ".x{} <style module>.a{}</style><style>.b{}</style>",
            Host::Vue
        )),
        "b"
    );
    let source = "---\nconst a = '<style>a</style>';\n---\n<style>b</style>";
    assert_eq!(found(source, Host::Astro), [("b", Css)]);
    assert_eq!(found("<style>a</style>", Host::ScriptWithJsx), []);
}

#[test]
fn embedded_templates_leave_names_open() {
    for (source, expected) in [
        (
            "<?php echo '<style>.a {}</style>' ?><style>.b {}</style>",
            "b",
        ),
        ("{{-- <style>.a {}</style> --}}<style>.b {}</style>", "b"),
        (
            "<style><?php if ($a): ?>.b {}<?php endif ?> .c {}</style>",
            "b c",
        ),
        (
            "<style>.a-<?= $b ?> {} .c-{{ $d }} {} .e-{!! $f !!} {} .g {}</style>",
            "g",
        ),
        ("<style>.a { color: {{ $b['.c'] }}; } .d {}</style>", "a d"),
        ("<script>x = {{</script><style>.a { b: c }}</style>", "a"),
        ("<style <?= $a ? '>' : '' ?>>.b {}</style>", "b"),
        ("{{ <style>.a {}</style>", "a"),
    ] {
        assert_eq!(names(&embedded(source, Host::Php)), expected, "{source}");
    }
    let source = "<?= 'あ' ?><style>/* {{ $あ }} */ .い { x: y }</style>";
    let class = &embedded(source, Host::Php)[0];
    assert_eq!(class.range.of(source), "い");
    assert_eq!(class.rule.of(source), ".い { x: y }");
}

/// 見本のそれぞれから読んだものが、隣の `.txt` と同じか。`UPDATE_FIXTURES=1` なら書き直す。
#[test]
fn fixtures_are_read_as_recorded() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/styles");
    let mut count = 0;
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let Some(language) = Language::of(&path) else {
            continue;
        };
        count += 1;
        let source = fs::read_to_string(&path).unwrap();
        let sheet = match language {
            Language::Style(syntax) => read(&source, syntax),
            Language::Host(host) => Sheet {
                classes: embedded(&source, host),
                imports: Vec::new(),
            },
        };
        let line = |offset: u32| source[..offset as usize].matches('\n').count() + 1;
        let mut written = String::new();
        for import in &sheet.imports {
            writeln!(written, "{}: @ {}", line(import.range.start), import.target).unwrap();
        }
        for Class { name, range, rule } in &sheet.classes {
            let (first, last) = (line(rule.start), line(rule.end));
            let at = line(range.start);
            let text = range.of(&source);
            writeln!(written, "{at}: .{name} ({text}, {first}-{last})").unwrap();
        }
        let recorded = path.with_added_extension("txt");
        if std::env::var_os("UPDATE_FIXTURES").is_some() {
            fs::write(&recorded, &written).unwrap();
        }
        let recorded = fs::read_to_string(&recorded).unwrap_or_default();
        assert_eq!(written, recorded, "{}", path.display());
    }
    assert!(count >= 4);
}

/// 長さの 2 乗の計算を見つけるための上限で、速さの目標ではない。
const LIMIT: Duration = Duration::from_secs(5);

/// 範囲が正しいことも確かめる。
fn read_quickly(name: &str, source: &str) {
    for syntax in ALL {
        let start = Instant::now();
        let sheet = read(source, syntax);
        let spent = start.elapsed();
        assert!(spent < LIMIT, "{name} as {syntax:?}: {spent:?}");
        check_ranges(source, &sheet);
        check_applied(source, &applied(source, syntax));
        let end = u32::try_from(source.len()).unwrap();
        let _ = may_be_applied(source, syntax, end);
        let spent = start.elapsed();
        assert!(spent < LIMIT, "{name} as {syntax:?}: {spent:?}");
    }
    for host in [Host::Html, Host::Vue, Host::Astro, Host::Php] {
        let start = Instant::now();
        let _ = embedded(source, host);
        check_applied(source, &embedded_applied(source, host));
        let _ = embedded(&format!("<style>{source}"), host);
        let spent = start.elapsed();
        assert!(spent < LIMIT, "{name} in {host:?}: {spent:?}");
    }
}

fn check_applied(source: &str, found: &[Applied]) {
    let mut last = 0;
    for applied in found {
        let range = applied.range;
        assert!(
            last <= range.start && range.start <= range.end,
            "{applied:?}"
        );
        assert!(
            source
                .get(range.start as usize..range.end as usize)
                .is_some()
        );
        last = range.start;
        for hole in &applied.holes {
            assert!(last <= hole.start && hole.end <= range.end, "{applied:?}");
            last = hole.end;
        }
        last = range.end;
    }
}

/// 範囲は、`;` を忘れても、次の宣言や規則には広がらない。
#[test]
fn applied_classes_are_found() {
    let texts = |source: &str, syntax| -> Vec<String> {
        let found = applied(source, syntax).into_iter();
        found.map(|found| found.range.of(source).into()).collect()
    };
    for (source, expected) in [
        (".a { @apply p-4 m-4; }", &["p-4 m-4"][..]),
        (".a { @apply p-4 }", &["p-4 "]),
        (".a { @apply ", &[""]),
        (
            ".a { @apply\n  p-4\n  hover:m-4;\n}",
            &["  p-4\n  hover:m-4"],
        ),
        (".a { @apply p-4\n  color: red; }", &["p-4"]),
        (".a { @apply p-4\n  @apply m-4; }", &["p-4", "m-4"]),
        (".a { @apply p-4\n\n  &:hover { x: y } }", &["p-4\n"]),
        (".a { @apply \n  .b { @apply m-4; } }", &["\n", "m-4"]),
        (
            ".a { @apply bg-[url('a;b}')] before:content-['{']; }",
            &["bg-[url('a;b}')] before:content-['{']"],
        ),
        ("@media print { .a { @apply p-4; } }", &["p-4"]),
        ("@utility a { @apply p-4; }", &["p-4"]),
        // `@` から始まる、Tailwind のクラス。
        (
            ".a { @apply flex\n  @container\n  @md:p-4\n  @[4rem]:m-4; }",
            &["flex\n  @container\n  @md:p-4\n  @[4rem]:m-4"],
        ),
        (".a { @apply p-4\n  @content; }", &["p-4"]),
        (".a { @apply p-4\n  @include b; }", &["p-4"]),
        (".a { @apply p-4\r\n  color: red;\r\n}", &["p-4\r"]),
        // 後ろに規則が続く、複数行の書きかけ。
        (
            ".a {\n  @apply\n    w-1.5\n    @md:hover:m-\n\n  &:hover { x: y } }",
            &["    w-1.5\n    @md:hover:m-\n"],
        ),
        (".a { @apply p-4\n  .b,\n  .c { x: y } }", &["p-4\n"]),
        (".a { @apply p-4\n  li.b\n  .c { x: y } }", &["p-4\n"]),
        (".a { @apply p-4\n  x: y\n  .c { x: y } }", &["p-4\n"]),
        // どれも、範囲ではない。
        (
            ".a { @apply; @applyx p-4; --x: @apply; } /* @apply p-4; */",
            &[],
        ),
        ("@import 'a'; .a { content: '@apply p-4;' }", &[]),
    ] {
        for syntax in ALL {
            assert_eq!(texts(source, syntax), expected, "{syntax:?} {source}");
        }
    }
    let source = "@mixin x { @apply p-#{$n} /* a */ m-4 #{!important}; }";
    let [found] = &applied(source, Syntax::Scss)[..] else {
        panic!("{source}");
    };
    let holes = found.holes.iter().map(|hole| hole.of(source));
    let holes: Vec<_> = holes.collect();
    assert_eq!(holes, ["#{$n}", "/* a */", "#{!important}"]);
}

/// `;` を忘れた `@apply` の後ろでも、宣言するクラスは変わらない。
#[test]
fn unfinished_apply_does_not_change_classes() {
    for (source, expected) in [
        (".a { @apply p-4\n  .b { x: y } }", "a b"),
        (".a { @apply p-4 /* .x\n  .y */\n  .b { x: y } }", "a b"),
        (".a { @apply p-4\n  m-4\n  .b,\n  .c { x: y } }", "a b c"),
        (".a { @apply p-4\n  li.b\n  li.c { x: y } }", "a b c"),
        (".a { @apply p-4\n  @md:p-4\n  .b { x: y } }", "a b"),
        (
            ".a { @apply [&_.x]:p-4\n  [&_.y]:p-4\n  .b { x: y } }",
            "a b",
        ),
    ] {
        for syntax in ALL {
            check(syntax, source, expected);
        }
    }
}

/// 全体を読まずに断った位置は、読んでも `@apply` の外にある。
#[test]
fn quick_answers_agree_with_reading() {
    const PIECES: [&str; 26] = [
        "@apply ", "@apply ", "@apply ", "p-4 ", "@md:p-4 ", "\n", "\n", ";", ";", "{", "}", "(",
        ")", "url(", "'", "\"", "/*", "*/", "//", "#{", "@{a}", "\\", "a: b", ".b", "`", "あ",
    ];
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 33).unwrap() % limit
    };
    let mut refused = 0;
    for _ in 0..30_000 {
        let length = 1 + next(24);
        let source: String = (0..length).map(|_| PIECES[next(PIECES.len())]).collect();
        for syntax in ALL {
            let found = applied(&source, syntax);
            for offset in (0..=source.len()).filter(|at| source.is_char_boundary(*at)) {
                let offset = u32::try_from(offset).unwrap();
                if !may_be_applied(&source, syntax, offset) {
                    refused += 1;
                    let is_inside = found.iter().any(|found| found.range.touches(offset));
                    assert!(!is_inside, "{syntax:?} {offset}: {source:?}");
                }
            }
        }
    }
    assert!(refused > 100_000, "{refused}");
    let far = format!(".a {{ @apply p-4; }}{}", " .b { c: d }".repeat(100));
    assert!(!may_be_applied(&far, Syntax::Css, 1000));
}

#[test]
fn applied_classes_are_found_in_style_elements() {
    for (source, host, count) in [
        ("<style>.a { @apply p-4; }</style>", Host::Html, 1),
        (
            "<style module lang='scss'>.a { @apply p-4; }</style>",
            Host::Vue,
            1,
        ),
        (
            "<style lang='postcss'>.a { @apply p-4; }</style>",
            Host::Svelte,
            1,
        ),
        ("<style>.a { {{ x }} @apply p-4; }</style>", Host::Php, 1),
        (
            "<style lang='stylus'>.a { @apply p-4; }</style>",
            Host::Vue,
            0,
        ),
        ("<p>@apply p-4;</p>", Host::Html, 0),
        ("`<style>.a { @apply p-4; }</style>`", Host::Script, 0),
    ] {
        let found = embedded_applied(source, host);
        assert_eq!(found.len(), count, "{source}");
        for found in found {
            assert_eq!(found.range.of(source), "p-4", "{source}");
        }
    }
}

fn check_ranges(source: &str, sheet: &Sheet) {
    let is_valid = |range: TextRange| {
        let range = range.start as usize..range.end as usize;
        source.get(range).is_some_and(|text| !text.is_empty())
    };
    for class in &sheet.classes {
        assert!(is_valid(class.range) && is_valid(class.rule), "{class:?}");
        assert!(class.rule.contains_range(class.range), "{class:?}");
        assert!(!class.name.is_empty());
    }
    for import in &sheet.imports {
        assert!(is_valid(import.range), "{import:?}");
    }
}

#[test]
fn hostile_sources_are_read_quickly() {
    // どれも、1 MB ほどの 1 行。
    let pieces = [
        "{",
        "}",
        "(",
        ")",
        "[",
        "'",
        "\"",
        "\\",
        "/*",
        "//",
        "/",
        ".",
        "&",
        "&-a",
        ",",
        "@",
        ":",
        "#{",
        "@{",
        "#{'",
        "'#{",
        "#{\"#{'",
        "url(",
        "url(#{",
        "url(@{",
        "@import ",
        "@import '",
        "@import url(",
        "@import (",
        "@apply ",
        "@apply '",
        "@apply a{",
        ".a",
        ".a,",
        ".a{",
        ".a{&-b,",
        ".a,.b{&-c,&-d{",
        "&,&{",
        "&-a{",
        ":extend(",
        ".m(",
        ".m({",
        ".m(;{",
        "a: ",
        "a:{",
        "$a: ",
        "--a:",
        "--a:{",
        "@scope (.a){",
        "@at-root &-a{",
        "@keyframes a{",
        "\0",
        "\0{",
        "\0.a{",
        "あ",
        "\\あ",
        "<",
        "<!--",
        "<style>",
        "<style ",
        "<style a='",
        "</style",
        "<script>",
        "<a ",
        "<?",
        "?>",
        "{{",
        "}}",
        "{{</",
        "{!!",
        "{{--",
        "}!!",
        "a=",
        "when ",
        ".a when (",
        " ",
        "`",
    ];
    pieces.into_par_iter().for_each(|piece| {
        read_quickly(piece, &piece.repeat((1 << 20) / piece.len()));
    });
    // 改行ごとに立て直すもの。
    for line in [
        "a: b\n",
        "@import 'a'\n",
        "'\n",
        "$a: 1\n",
        ".a-#{$n {\n",
        "@a: 1\n",
        "--a: b\n",
        "@apply a\n",
        "@apply\n\n",
        "a\n@apply ",
        "@apply a\nb\n",
        "@apply /*\n",
        "@apply #{\n",
        "@apply '\n",
    ] {
        read_quickly(line, &line.repeat((1 << 20) / line.len()));
        // コメントか式の中の行を、1 行ずつ読み直さない。
        for end in ["{", "*/ {", "}{"] {
            read_quickly(
                line,
                &format!("{}{end}", line.repeat((1 << 20) / line.len())),
            );
        }
    }
}

/// 展開で、長さの 2 乗や指数のメモリを使わない。
#[test]
fn expansions_are_limited() {
    let size = |source: &str| {
        let sheet = read(source, Syntax::Scss);
        let names = sheet.classes.iter().map(|class| class.name.len());
        (sheet.classes.len(), names.sum::<usize>())
    };
    let nested = ".a, .b { &-c, &-d { &-e, &-f { &-g, &-h {} } } }";
    assert_eq!(size(nested).0, 2 + 4 + 8 + 16);
    let doubled = format!(".a{{{}", "&-b,&-c{".repeat(200_000));
    let deep = format!(".a{{{}", "&-b{".repeat(500_000));
    let parents: String = (0..2000).map(|at| format!(".a{at},")).collect();
    let wide = format!("{parents}.b{{{}", "&-c{}".repeat(200_000));
    for source in [doubled, deep, wide] {
        let (count, length) = size(&source);
        assert!(count < 300_000 && length < 80 << 20, "{count} {length}");
    }
}

/// 断片を無作為に並べても、落ちず、範囲が正しい。
#[test]
fn random_sources_are_read() {
    const PIECES: [&str; 65] = [
        "{",
        "}",
        "{",
        "}",
        "{",
        "}",
        "(",
        ")",
        "[",
        "]",
        "'",
        "\"",
        "\\",
        "/*",
        "*/",
        "//",
        "\n",
        "\n",
        " ",
        " ",
        ";",
        ";",
        ":",
        ",",
        ".",
        "&",
        "&-a",
        ".a",
        ".b",
        "#{",
        "@{",
        "}",
        "$a",
        "@a",
        "-",
        "url(",
        "@import ",
        "@apply ",
        "@use ",
        "@at-root ",
        "@scope ",
        "@mixin ",
        "@include ",
        "@keyframes ",
        ":not(",
        ":extend(",
        "when ",
        "--x:",
        "a: b",
        "\0",
        "あ",
        "\\31 ",
        "\u{feff}",
        "\r\n",
        "%",
        "<style>",
        "</style>",
        "<style lang=scss>",
        "<!--",
        "-->",
        "<?php ",
        "?>",
        "{{ ",
        " }}",
        "=",
    ];
    // xorshift。毎回同じ並びになる。
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |limit: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state >> 33).unwrap() % limit
    };
    for _ in 0..30_000 {
        let length = 1 + next(40);
        let source: String = (0..length).map(|_| PIECES[next(PIECES.len())]).collect();
        for syntax in ALL {
            check_ranges(&source, &read(&source, syntax));
        }
        for host in [Host::Html, Host::Vue, Host::Svelte, Host::Astro, Host::Php] {
            for class in embedded(&source, host) {
                let is_inside = source.get(class.rule.start as usize..class.rule.end as usize);
                assert!(is_inside.is_some(), "{host:?}: {source:?}");
            }
        }
    }
}

#[test]
fn the_number_of_classes_is_limited() {
    for (source, syntax) in [
        (".a{}".repeat(300_000), Syntax::Css),
        (format!(".a{{{}}}", "&-b{}".repeat(300_000)), Syntax::Scss),
    ] {
        assert_eq!(read(&source, syntax).classes.len(), 1 << 18);
    }
}
