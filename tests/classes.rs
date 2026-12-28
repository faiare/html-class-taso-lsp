//! クラス名の書かれた範囲。

use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use html_class_taso_lsp::classes::{self, ClassList, Escape, Shape};
use html_class_taso_lsp::language::{Host, Language};
use html_class_taso_lsp::text::TextRange;

const HOSTS: [Host; 7] = [
    Host::Html,
    Host::Vue,
    Host::Svelte,
    Host::Astro,
    Host::Php,
    Host::Script,
    Host::ScriptWithJsx,
];

/// 見つけた範囲を `«…»`（1 つの名前だけのものは `‹…›`）で囲んだもの。
fn marked(source: &str, lists: &[ClassList]) -> String {
    let mut marks = Vec::new();
    for (order, list) in lists.iter().enumerate() {
        let (open, close) = match list.shape {
            Shape::List => ('«', '»'),
            Shape::Name => ('‹', '›'),
        };
        // 同じ位置では、閉じる印を先に、内側のものほど先に閉じる。空の範囲は、開いてから閉じる。
        let order = isize::try_from(order).unwrap();
        let is_empty = list.range.is_empty();
        marks.push((list.range.start, 1, order, open));
        marks.push((list.range.end, if is_empty { 2 } else { 0 }, -order, close));
    }
    marks.sort_unstable();
    let mut written = String::new();
    let mut at = 0;
    for (place, _, _, mark) in marks {
        written.push_str(&source[at..place as usize]);
        written.push(mark);
        at = place as usize;
    }
    written + &source[at..]
}

fn unmarked(text: &str) -> String {
    text.replace(['«', '»', '‹', '›'], "")
}

/// `expected` から印を除いたものを読むと、`expected` になる。
#[track_caller]
fn check(expected: &str, host: Host) {
    let source = unmarked(expected);
    let found = marked(&source, &classes::lists(&source, host));
    let mut different = String::new();
    for (line, (found, expected)) in found.lines().zip(expected.lines()).enumerate() {
        if found != expected {
            let line = line + 1;
            write!(different, "\n{line}: 期待 {expected}\n{line}: 結果 {found}").unwrap();
        }
    }
    assert!(
        different.is_empty() && found == expected,
        "{host:?}{different}"
    );
}

#[test]
fn every_way_of_writing_classes_is_found() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/classes");
    let mut count = 0;
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let Some(Language::Host(host)) = Language::of(&path) else {
            panic!("{}", path.display());
        };
        check(&fs::read_to_string(&path).unwrap(), host);
        count += 1;
    }
    assert_eq!(count, 8);
}

#[test]
fn unfinished_code_still_has_a_list_at_the_cursor() {
    for (host, expected) in [
        (Host::Html, "<p class=\"«a b»>text</p>\n<p class=\"«c»\">"),
        (Host::Html, "<p class=\"«a b»\n<p class=\"«c»\">"),
        (Host::Html, "<p class='«a [&>p]:b»"),
        (Host::Html, "<p class=‹›>"),
        (Host::Html, "<p class=‹›\n<p class=\"«c»\">"),
        (Host::Html, "<p class=\"«»"),
        (Host::Vue, "<template><p :class=\"{ ‹a›: x, '«b »"),
        (Host::Vue, "<template><p :class=\"['«a»\" class=\"«b»\">"),
        (Host::Svelte, "<p class=\"«a {x ? '«b»' : '«c»»"),
        (Host::Svelte, "<p class:‹›>"),
        (Host::Php, "<p class=\"«a {{ $x»"),
        (Host::Php, "<p @class(['«a»', '«b»' => $x])"),
        (Host::Astro, "<p class:list={[\"«a»\", \"«b »"),
        (Host::ScriptWithJsx, "<p className=\"«a »>\n</p>"),
        (
            Host::ScriptWithJsx,
            "<p className={cn(\"«a w-[3px] »)}>\n</p>",
        ),
        (Host::ScriptWithJsx, "<p className={`«a ${x} b »}>\n</p>"),
        // 閉じ忘れた後ろの文字列は、引数ではない。
        (Host::Script, "f(cn(\"«a»\", ;\nx = [\"b\"];"),
        (Host::Script, "cn(\"«a»\", { ‹b›: 1,\nconst x = \"b\";"),
        (Host::Script, "cn(\"«a»\", { \"«b»"),
        (Host::Script, "cn(\"«a»\", x === \"b\" ? \"«c»"),
    ] {
        check(expected, host);
    }
}

#[test]
fn embedded_expressions_are_holes() {
    let holes = |source: &str, host| -> Vec<Vec<String>> {
        let text = |range: &TextRange| range.of(source).to_owned();
        let lists = classes::lists(source, host);
        let outer = lists.iter().filter(|list| !list.holes.is_empty());
        outer
            .map(|list| list.holes.iter().map(text).collect())
            .collect()
    };
    assert_eq!(
        holes("cn(`a ${b(`${'x'}`)} c${d}`)", Host::Script),
        [["${b(`${'x'}`)}", "${d}"]]
    );
    assert_eq!(
        holes("<p class='a {b} {c}'>", Host::Svelte),
        [["{b}", "{c}"]]
    );
    let blade = "<p class=\"{{ $a }} @if($b) c @endif <?php d(\"\") ?> {{-- e --}}\">";
    let expected = [[
        "{{ $a }}",
        "@if($b)",
        "@endif",
        "<?php d(\"\") ?>",
        "{{-- e --}}",
    ]];
    assert_eq!(holes(blade, Host::Php), expected);
    // 連結で切った後ろの式は、含まない。
    let cut = "cn(`a ${b} c-${d}` + e)";
    assert_eq!(holes(cut, Host::Script), [["${b}"]]);
    let words = |source: &str| -> Vec<String> {
        let lists = classes::lists(source, Host::Script);
        let words = lists.iter().flat_map(|list| list.words(source));
        words.map(|word| word.name.into_owned()).collect()
    };
    assert_eq!(words(cut), ["a"]);
    assert_eq!(
        words("cn(`a b-${c} d ${e}f`, \"[\\\"x\\\"]\")"),
        ["a", "d", "[\"x\"]"]
    );
}

#[test]
fn the_way_of_escaping_follows_the_language() {
    for (host, source, escape) in [
        (Host::Html, "<p class='a'>", Escape::Html),
        (Host::Html, "<p class=a>", Escape::HtmlUnquoted),
        (
            Host::Vue,
            "<template><p :class=\"'a'\">",
            Escape::ScriptInHtml,
        ),
        (Host::Svelte, "<p class={'a'}>", Escape::Script),
        (Host::Svelte, "<p class:a>", Escape::None),
        (Host::Php, "<p @class(['a'])>", Escape::PhpSingle),
        (Host::Php, "<p @class([\"a\"])>", Escape::PhpDouble),
        (Host::ScriptWithJsx, "<p className='a'/>", Escape::Html),
        (Host::Script, "cn('a')", Escape::Script),
    ] {
        let lists = classes::lists(source, host);
        let escapes: Vec<_> = lists.iter().map(|list| list.escape).collect();
        assert_eq!(escapes, [escape], "{source}");
    }
}

/// 数 MB の壊れた入力と、その名前。
fn hostile() -> Vec<String> {
    const SIZE: usize = 2 << 20;
    let mut sources: Vec<String> = [
        "(",
        "[",
        "{",
        "<",
        ">",
        "\"",
        "'",
        "`",
        "/",
        "\\",
        "&",
        "@",
        "é",
        "\n",
        "a ",
        "\"a\",",
        "`${",
        "${",
        "cn(",
        "cn([",
        "cn({a:",
        "cn(a?",
        "cn(a&&\"b\"+",
        "cn(`${",
        "cn<",
        "cn/**/",
        "cva({variants:{a:{",
        "(\"a\")+",
        "<a",
        "<a>",
        "<a ",
        "</a",
        "</a>",
        "<a b=\"",
        "<a b='\n",
        "<p class=\"",
        "<p class=\"\n",
        "<p class='a=\"",
        "<p class={",
        "<p class=\"{",
        "<p className={",
        "<p className={cn(\"a\" + `",
        "<!--",
        "<!",
        "<script>",
        "<script><a></script>",
        "<style>",
        "<template>",
        "<textarea>",
        "<title ",
        "{{",
        "{{ x }}",
        "{{--",
        "{!!",
        "<?",
        "<?php",
        "<?= ",
        "<?= \"",
        "<?= <<<A\n",
        "@if(",
        "@if(\n",
        "@if (a)",
        "@php",
        "@class([",
        "<p @class([",
        "<p @class(['a' => ",
        "<p class=\"{{ ['a'",
        "<p class=\"{{ \"{$",
        "<p class=\"@if(",
        "{#if",
        "<a<b",
        "<p :class=\"",
        "<p :class=\"{a:",
        "<p :class=\"cn('a')\">",
        "---\n",
        "a ? ",
        "/*",
        "//",
        "/a[",
        "cn(\"a\n",
        "cn(\"a\" as ",
        "cn;",
        "if(",
        "=>",
        "=>{",
        "case ",
        "<A b=<",
        "]",
        "}",
        ")",
    ]
    .iter()
    .map(|unit| unit.repeat(SIZE / unit.len()))
    .collect();
    let many = "\"a\",".repeat(SIZE / 8);
    sources.push(format!("{}{many}{}", "cn(".repeat(1000), ")".repeat(1000)));
    sources.push(format!(
        "cn({}{many}{}",
        "[".repeat(200_000),
        "]+x".repeat(200_000)
    ));
    sources.push(format!(
        "cn({}\"a\"{}",
        "(".repeat(300_000),
        "+x)".repeat(300_000)
    ));
    sources.push(format!(
        "cn({}\"a\"{}",
        "{a:".repeat(300_000),
        "}".repeat(300_000)
    ));
    // 閉じない文字参照と、たくさんの小さな式。
    for unit in [
        "a ",
        "&",
        "&a",
        "&#x",
        "& ",
        "&amp",
        "\\",
        "{a} ",
        "{{ 'a' }} ",
        "@if(",
        "{",
    ] {
        let value = unit.repeat(SIZE / unit.len());
        sources.push(format!("<p class=\"{value}\">"));
        sources.push(format!("<p className={{cn(\"{value}\")}}/>"));
    }
    for unit in [
        "{a:\"b\"},",
        "[{a:1}][0],",
        "`a ${\"b\"} c`,",
        "\"a \"+b,",
        "a?\"b\":",
        "\"a\"||",
    ] {
        sources.push(format!("cn([{}])", unit.repeat(SIZE / unit.len())));
    }
    for unit in [
        "<p class=\"{'a'}\">",
        "<p class=\"{{ 'a' }}\">",
        "<p @class(['a' => 1])>",
    ] {
        sources.push(unit.repeat(SIZE / unit.len()));
    }
    sources
}

/// 命令の数でなく時間で確かめるので、上限は、2 乗の時間がかかるものだけを捕まえる大きさにする。
fn assert_linear(host: Host) {
    for source in hostile() {
        let start = Instant::now();
        let lists = classes::lists(&source, host);
        // 名前の書き換えを戻すのも、長さに比例する。
        let words: usize = lists.iter().map(|list| list.words(&source).len()).sum();
        assert!(words <= source.len());
        for list in lists.iter().take(3) {
            assert!(
                !list
                    .escape
                    .unescape(list.range.of(&source))
                    .contains('\u{fffd}')
            );
        }
        let elapsed = start.elapsed();
        let shown: String = source.chars().take(30).collect();
        assert!(
            elapsed < Duration::from_secs(8),
            "{host:?} {shown:?}: {elapsed:?}"
        );
        for list in &lists {
            assert!(
                list.range.start <= list.range.end
                    && source.is_char_boundary(list.range.end as usize)
            );
        }
    }
}

/// `&` のたびに、遠くの `;` を探さない。
#[test]
fn references_without_an_end_take_linear_time() {
    let start = Instant::now();
    for end in ["", ";"] {
        let written = format!("{}{end}", "&".repeat(1_000_000));
        let source = format!("<p class=\"{written}\">");
        let lists = classes::lists(&source, Host::Html);
        let words = lists[0].words(&source);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].name, written);
        for escape in [Escape::HtmlUnquoted, Escape::ScriptInHtml] {
            assert_eq!(escape.unescape(&written), written);
        }
    }
    assert!(start.elapsed() < Duration::from_secs(8));
}

#[test]
fn hostile_markup_takes_linear_time() {
    assert_linear(Host::Html);
    assert_linear(Host::Vue);
}

#[test]
fn hostile_templates_take_linear_time() {
    assert_linear(Host::Svelte);
    assert_linear(Host::Astro);
}

#[test]
fn hostile_php_takes_linear_time() {
    assert_linear(Host::Php);
}

#[test]
fn hostile_scripts_take_linear_time() {
    assert_linear(Host::Script);
    assert_linear(Host::ScriptWithJsx);
}

/// 見本を途中で切ったり、一部を除いたりしても落ちず、範囲の決まりが守られる。
#[test]
fn broken_sources_keep_the_ranges_valid() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/classes");
    let mut sources = Vec::new();
    for entry in fs::read_dir(directory).unwrap() {
        sources.push(unmarked(
            &fs::read_to_string(entry.unwrap().path()).unwrap(),
        ));
    }
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut random = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed >> 1).unwrap_or(0) % below
    };
    for source in &sources {
        for _ in 0..1500 {
            let mut characters: Vec<char> = source.chars().collect();
            for _ in 0..=random(4) {
                let at = random(characters.len());
                match random(3) {
                    0 => characters.truncate(at.max(1)),
                    1 => {
                        let end = (at + 1 + random(12)).min(characters.len());
                        characters.drain(at..end);
                        characters.push('é');
                    }
                    _ => characters.insert(
                        at,
                        ['"', '\'', '`', '{', '}', '(', ')', '<', '>', '\n'][random(10)],
                    ),
                }
            }
            let source: String = characters.into_iter().collect();
            for host in HOSTS {
                assert_valid(&source, &classes::lists(&source, host));
            }
        }
    }
}

fn assert_valid(source: &str, lists: &[ClassList]) {
    let mut last = 0;
    for list in lists {
        let range = list.range;
        assert!(last <= range.start && range.start <= range.end, "{source}");
        assert!(
            source
                .get(range.start as usize..range.end as usize)
                .is_some(),
            "{source}"
        );
        last = range.start;
        let mut at = range.start;
        for hole in &list.holes {
            assert!(
                at <= hole.start && hole.start < hole.end && hole.end <= range.end,
                "{source}"
            );
            at = hole.end;
        }
        list.words(source);
    }
    for pair in lists.windows(2) {
        assert_ne!(pair[0].range, pair[1].range, "{source}");
    }
}
