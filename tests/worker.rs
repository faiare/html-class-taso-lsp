//! 抽出の子プロセスを、親の側から確かめる。

use std::fs;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread;
use std::time::{Duration, Instant};

use html_class_taso_lsp::tailwind::{
    Catalog, Explained, Explainer, Failure, Question, Session, Worker, extract,
};
use support::{CRASH, answered, asked, configured, counting, explained, source};

#[allow(dead_code, reason = "一部だけを使う")]
mod support;

const SERVER: &str = env!("CARGO_BIN_EXE_html-class-taso-lsp");

fn run(name: &str, config: &str, seconds: u64) -> Result<Catalog, Failure> {
    let worker = Worker::new(SERVER).within(Duration::from_secs(seconds));
    worker.extract(&configured(name, config))
}

fn failure(name: &str, config: &str, seconds: u64) -> String {
    match run(name, config, seconds) {
        Err(Failure::Broken(cause)) => cause,
        other => panic!("{name}: {:?}", other.map(|found| found.classes.len())),
    }
}

#[test]
fn the_result_is_the_same_as_in_one_process() {
    let entry = configured(
        "same",
        "module.exports = { classes: ['a', ['b', { modifiers: ['1'] }], 'あ', 'c'.repeat(1001)] }",
    );
    let found = Worker::new(SERVER).extract(&entry).unwrap();
    assert_eq!(found, extract(&entry).unwrap());
    // 長すぎる名前は空にして、番号を変えない。
    let names: Vec<_> = found.classes.iter().map(|name| &**name).collect();
    assert_eq!(names, ["a", "b", "あ", ""]);
    assert_eq!(found.modifiers[0].classes, [1]);
    let unused = entry.with_file_name("app.css");
    fs::write(&unused, "@import 'tailwindcss';").unwrap();
    let found = Worker::new(SERVER).extract(&unused);
    assert_eq!(found, Err(Failure::NotUsed));
}

#[test]
fn endless_configurations_are_stopped() {
    thread::scope(|scope| {
        for (at, config) in [
            "for (;;) {}",
            "for (;;) try { for (;;) {} } catch {}",
            "const again = () => { Promise.resolve().then(again); }; again(); await new Promise(() => {});",
            "setInterval(() => {}); await new Promise(() => {});",
            "/(a*)*b/.test('a'.repeat(1000));",
            // 処理系の中の繰り返しで、割り込みを見ない。
            "'a'.repeat(1.2e8).indexOf('a'.repeat(6e7) + 'b');",
        ]
        .into_iter()
        .enumerate()
        {
            scope.spawn(move || {
                let start = Instant::now();
                let cause = failure(&format!("endless-{at}"), config, 2);
                assert!(cause.contains("within 2 seconds"), "{config}: {cause}");
                assert!(start.elapsed() < Duration::from_secs(10), "{config}");
            });
        }
    });
}

#[test]
fn large_results_are_refused() {
    let many = |count: &str| {
        format!(
            "const all = new Proxy([], {{ get: (_, key) => key === 'length' ? {count} : key === 'map' ? () => all : key === 'forEach' ? () => {{}} : key === 'toJSON' ? undefined : 'a' }});
             module.exports = {{ classes: all }};"
        )
    };
    for (at, config) in [
        many("30e6"),
        many("200_001"),
        "const modifiers = Array.from({ length: 3000 }, (_, at) => String(at)); module.exports = { classes: Array.from({ length: 200 }, (_, at) => [String(at), { modifiers: [...modifiers, at] }]) };".to_owned(),
        "module.exports = { classes: Array.from({ length: 1e5 }, () => 'a'.repeat(200)) };".to_owned(),
    ]
    .iter()
    .enumerate()
    {
        let cause = failure(&format!("large-{at}"), config, 20);
        assert!(cause.contains("too large"), "{at}: {cause}");
    }
}

/// JavaScript の処理系の外で使うメモリ。
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn memory_outside_the_engine_is_limited() {
    let members: Vec<_> = (1..40)
        .map(|at| format!("A{at} = `${{A{0}}}${{A{0}}}`", at - 1))
        .collect();
    let config = format!(
        "//ts\nenum E {{ A0 = 'aaaaaaaaaaaaaaaa', {} }}\nexport default {{}};",
        members.join(", ")
    );
    let cause = failure("enum", &config, 20);
    assert!(cause.contains("MB of memory"), "{cause}");
}

#[test]
fn a_crash_is_an_ordinary_failure() {
    let entry = configured("crash", CRASH[0].1);
    for (name, text) in &CRASH[1..] {
        fs::write(entry.with_file_name(name), text).unwrap();
    }
    let Err(Failure::Broken(cause)) = Worker::new(SERVER).extract(&entry) else {
        panic!("落ちなかった");
    };
    assert!(cause.contains("crashed"), "{cause}");
}

#[test]
fn a_replaced_or_missing_program_is_reported() {
    let entry = configured("program", "module.exports = { classes: ['a'] }");
    let missing = entry.with_file_name("missing");
    let Err(Failure::Broken(cause)) = Worker::new(missing).extract(&entry) else {
        panic!("起動できた");
    };
    assert!(cause.contains("cannot start"), "{cause}");
    let output = Command::new(SERVER)
        .args(["--extract", "0.0.0-other"])
        .arg(&entry)
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    let written = String::from_utf8(output.stdout).unwrap();
    assert!(written.contains("the server was updated"), "{written}");
}

// ここから下は、クラスの CSS を尋ねる子。

/// `explain(name)` の中身が `body` の設定。
fn explaining(name: &str, body: &str) -> PathBuf {
    let config = format!("module.exports = {{ classes: [], explain(name) {{ {body} }} }};");
    configured(name, &config)
}

fn session(entry: &Path) -> Session {
    Worker::new(SERVER).session(entry).unwrap()
}

fn refused(entry: &Path) -> String {
    match Worker::new(SERVER).session(entry) {
        Err(Failure::Broken(cause)) => cause,
        other => panic!("{}: {:?}", entry.display(), other.map(|_| "用意できた")),
    }
}

fn css(text: &str) -> Result<Option<String>, Failure> {
    Ok(Some(text.to_owned()))
}

#[test]
fn a_session_answers_one_class_at_a_time() {
    let entry = explaining(
        "explain",
        "if (name === 'btn') return '.btn {\\n  a: b;\\n}';
         if (name === 'empty') return '';
         if (name === 'two') return [[2, '.second {}'], [1, '.first {}']];",
    );
    let mut session = session(&entry);
    for _ in 0..2 {
        assert_eq!(session.explain("btn"), css(".btn {\n  a: b;\n}"));
        // Tailwind のクラスでないもの。
        assert_eq!(session.explain("unknown"), Ok(None));
        assert_eq!(session.explain("empty"), Ok(None));
        assert_eq!(session.explain(""), Ok(None));
        // v3 の規則は、順に並べる。
        assert_eq!(session.explain("two"), css(".first {}\n.second {}"));
    }
}

/// 3.2 からは、文脈の `offsets` が順を決める。
#[test]
fn version_three_rules_are_sorted_by_the_context() {
    let entry = configured(
        "explain-offsets",
        "module.exports = { classes: [], explain: () => [[1, 'a'], [3, 'c'], [2, 'b']],
            offsets: { sort: rules => rules.sort(([one], [other]) => other - one) } };",
    );
    assert_eq!(session(&entry).explain("x"), css("c\nb\na"));
}

#[test]
fn a_typescript_configuration_can_be_asked() {
    let entry = configured(
        "explain-typed",
        "//ts\nconst unit: string = 'px';\nexport default { classes: [], explain: (name: string): string => name + unit };",
    );
    assert_eq!(session(&entry).explain("4"), css("4px"));
}

#[test]
fn version_four_is_asked_for_candidates() {
    let entry = configured("explain-four", "");
    let root = entry.parent().unwrap();
    let home = root.join("node_modules/tailwindcss");
    fs::remove_dir_all(home.join("lib")).unwrap();
    fs::create_dir(home.join("dist")).unwrap();
    let package = r#"{ "name": "tailwindcss", "version": "4.3.5", "main": "dist/lib.js" }"#;
    fs::write(home.join("package.json"), package).unwrap();
    let library = "exports.__unstable__loadDesignSystem = async () => ({
        theme: {}, getClassList: () => [], getVariants: () => [],
        candidatesToCss: names => names.map(name => name === 'p-[3px]' ? '.p {\\n  padding: 3px;\\n}\\n' : null),
    });";
    fs::write(home.join("dist/lib.js"), library).unwrap();
    let sheet = root.join("app.css");
    fs::write(&sheet, "@import 'tailwindcss';").unwrap();
    let mut four = session(&sheet);
    assert_eq!(four.explain("p-[3px]"), css(".p {\n  padding: 3px;\n}\n"));
    assert_eq!(four.explain("nothing"), Ok(None));
    // 設定ファイルは、v4 では使われない。
    assert!(!refused(&entry).is_empty());
}

#[test]
fn a_throwing_plugin_does_not_end_the_session() {
    let entry = explaining(
        "explain-throws",
        "if (name === 'throw') throw new Error('on purpose');
         if (name === 'deep') { const down = () => down() + 1; down(); }
         if (name === 'text') return { toString() { throw 1; } };
         return name;",
    );
    let mut session = session(&entry);
    for name in ["throw", "deep", "text"] {
        assert_eq!(session.explain(name), Ok(None), "{name}");
        assert_eq!(session.explain("after"), css("after"), "{name}");
    }
}

/// 名前は、引用符や改行があっても、そのまま子に届く。
#[test]
fn names_reach_the_configuration_as_written() {
    let entry = explaining("explain-names", "return `<${name}>`;");
    let mut session = session(&entry);
    let long = "a".repeat(1000);
    for name in [
        "\"",
        "'",
        "a\\b",
        "a\nb",
        "a\r\nb",
        "\u{2028}",
        "\0",
        "😀",
        "content-['あ_\"']",
        "[&>*]:p-4",
        &long,
    ] {
        assert_eq!(session.explain(name), css(&format!("<{name}>")), "{name:?}");
    }
}

#[test]
fn long_css_is_cut() {
    let entry = explaining(
        "explain-long",
        "if (name === 'ascii') return 'a'.repeat(1e6);
         if (name === 'emoji') return 'a' + '😀'.repeat(1e5);
         if (name === 'control') return '\\u0001'.repeat(1e5);
         if (name === 'lone') return 'a\\ud800b';
         return name;",
    );
    let mut session = session(&entry);
    let mut shown = |name: &str| session.explain(name).unwrap().unwrap();
    assert_eq!(shown("ascii"), "a".repeat(10_000));
    let emoji = shown("emoji");
    assert!(emoji.starts_with("a😀😀"), "{}", emoji.len());
    assert!(emoji.encode_utf16().count() <= 10_000);
    // JSON にすると長くなるものも、1 行に収まる。
    assert_eq!(shown("control"), "\u{1}".repeat(10_000));
    assert_eq!(shown("lone"), "a\u{fffd}b");
    assert_eq!(shown("after"), "after");
}

#[test]
fn a_session_is_not_opened_for_a_broken_project() {
    let thrown = configured("explain-broken", "throw new Error('broken on purpose')");
    let cause = refused(&thrown);
    assert!(cause.contains("broken on purpose"), "{cause}");

    let crash = configured("explain-crash", CRASH[0].1);
    for (name, text) in &CRASH[1..] {
        fs::write(crash.with_file_name(name), text).unwrap();
    }
    let cause = refused(&crash);
    assert!(cause.contains("crashed"), "{cause}");

    let bare = configured("explain-bare", "module.exports = {}");
    fs::remove_dir_all(bare.with_file_name("node_modules")).unwrap();
    let cause = refused(&bare);
    assert!(cause.contains("not installed"), "{cause}");

    let Err(Failure::Broken(cause)) = Worker::new(bare.with_file_name("missing")).session(&bare)
    else {
        panic!("起動できた");
    };
    assert!(cause.contains("cannot start"), "{cause}");
}

/// 用意は 10 秒、1 つの答えは 5 秒で打ち切る。
#[test]
fn endless_sessions_are_stopped() {
    thread::scope(|scope| {
        scope.spawn(|| {
            let entry = configured("explain-endless", "for (;;) {}");
            let start = Instant::now();
            let cause = refused(&entry);
            assert!(cause.contains("within 10 seconds"), "{cause}");
            assert!(start.elapsed() >= Duration::from_secs(10));
            assert!(start.elapsed() < Duration::from_secs(30));
        });
        scope.spawn(|| {
            let entry = explaining(
                "explain-hang",
                "if (name === 'hang') for (;;) {} return name;",
            );
            let mut session = session(&entry);
            assert_eq!(session.explain("a"), css("a"));
            let start = Instant::now();
            let Err(Failure::Broken(cause)) = session.explain("hang") else {
                panic!("答えた");
            };
            assert!(cause.contains("within 5 seconds"), "{cause}");
            assert!(start.elapsed() >= Duration::from_secs(5));
            assert!(start.elapsed() < Duration::from_secs(20));
            // もう尋ねられない。古い答えを、次の答えにしない。
            assert!(session.explain("a").is_err());
        });
    });
}

#[test]
fn a_session_ends_when_its_input_is_closed() {
    let entry = explaining(
        "explain-orphan",
        "if (name === 'hang') for (;;) {} return name;",
    );
    // 答えを待っている間と、答えている途中。
    for asked in [&["a"][..], &["a", "hang"][..]] {
        let mut child = Command::new(SERVER)
            .args(["--explain", env!("CARGO_PKG_VERSION")])
            .arg(&entry)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        // 足りない囲いは知らせないので、初めの行は、用意できた印。
        assert_eq!(line, "{\"Ok\":null}\n");
        let input = child.stdin.as_mut().unwrap();
        for name in asked {
            writeln!(input, "\"{name}\"").unwrap();
        }
        line.clear();
        output.read_line(&mut line).unwrap();
        assert_eq!(line, "{\"Ok\":\"a\"}\n");
        drop(child.stdin.take());
        let limit = Instant::now() + Duration::from_secs(20);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < limit, "{asked:?}");
            thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(status.code(), Some(1), "{asked:?}");
        let mut rest = String::new();
        output.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "", "{asked:?}");
    }
}

#[test]
fn another_version_cannot_ask() {
    let entry = configured("explain-version", "module.exports = {}");
    let output = Command::new(SERVER)
        .args(["--explain", "0.0.0-other"])
        .arg(&entry)
        .stdin(Stdio::piped())
        .output()
        .unwrap();
    let written = String::from_utf8(output.stdout).unwrap();
    assert!(written.contains("the server was updated"), "{written}");
}

fn explainer() -> Explainer {
    Explainer::new(Worker::new(SERVER)).unwrap()
}

#[test]
fn one_child_answers_while_it_is_asked() {
    let entry = counting("reused");
    let sources = [source(&entry, 1, "title")];
    let explainer = explainer();
    let answers = asked(&explainer, "a", &sources, &Arc::default());
    let expected = Explained {
        title: "title".into(),
        css: "one 1".into(),
    };
    assert_eq!(answered(&answers), Some(expected));
    // 合わせて 1 秒を超えても、続けて尋ねる間は同じ子。
    for at in 2..=8 {
        thread::sleep(Duration::from_millis(200));
        let found = explained(&explainer, "a", &sources);
        assert_eq!(found, Some(format!("one {at}")));
    }
}

#[test]
fn an_idle_child_is_replaced_on_the_next_question() {
    let entry = counting("idle");
    let sources = [source(&entry, 1, "title")];
    let explainer = explainer();
    assert_eq!(explained(&explainer, "a", &sources), Some("one 1".into()));
    fs::write(entry.with_file_name("tag"), "two").unwrap();
    thread::sleep(Duration::from_secs(3));
    assert_eq!(explained(&explainer, "a", &sources), Some("two 1".into()));
}

#[test]
fn another_version_or_entry_starts_another_child() {
    let entry = counting("versions");
    let other = counting("versions-other");
    let explainer = explainer();
    let ask = |entry: &Path, version| {
        explained(&explainer, "a", &[source(entry, version, "title")]).unwrap()
    };
    assert_eq!(ask(&entry, 1), "one 1");
    fs::write(entry.with_file_name("tag"), "two").unwrap();
    // 版が同じなら、読み直さない。
    assert_eq!(ask(&entry, 1), "one 2");
    assert_eq!(ask(&entry, 2), "two 1");
    assert_eq!(ask(&other, 2), "one 1");
    // 子は 1 つだけなので、戻ると起動し直す。
    assert_eq!(ask(&entry, 2), "two 1");
}

#[test]
fn sources_are_asked_in_order_until_one_answers() {
    let first = explaining("order-first", "if (name !== 'second') return 'first';");
    let second = explaining("order-second", "if (name !== 'none') return 'second';");
    let broken = configured("order-broken", "throw new Error('broken')");
    let explainer = explainer();
    let sources = [
        source(&broken, 1, "broken"),
        source(&first, 1, "first"),
        source(&second, 1, "second"),
    ];
    for (name, expected) in [
        ("a", Some("first")),
        ("second", Some("second")),
        ("a", Some("first")),
    ] {
        let found = answered(&asked(&explainer, name, &sources, &Arc::default()));
        let title = found.as_ref().map(|found| found.title.as_str());
        assert_eq!(title, expected, "{name}");
        assert_eq!(found.map(|found| found.css).as_deref(), expected, "{name}");
    }
    assert_eq!(explained(&explainer, "none", &sources[2..]), None);
    assert_eq!(explained(&explainer, "a", &[]), None);
    let long = "a".repeat(1001);
    assert_eq!(explained(&explainer, &long, &sources), None);
}

#[test]
fn a_failed_preparation_is_not_repeated_for_the_same_version() {
    let entry = configured(
        "repeat",
        "if (require('fs').existsSync(__dirname + '/fail')) throw new Error('not yet');
         module.exports = { classes: [], explain: () => 'ready' };",
    );
    let fail = entry.with_file_name("fail");
    fs::write(&fail, "").unwrap();
    let explainer = explainer();
    let ask = |version| explained(&explainer, "a", &[source(&entry, version, "title")]);
    assert_eq!(ask(1), None);
    fs::remove_file(&fail).unwrap();
    assert_eq!(ask(1), None);
    // 子を持たなくなった後も。
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(ask(1), None);
    assert_eq!(ask(2), Some("ready".into()));
}

/// 答えの途中で打ち切った子は使わず、同じ版でも起動し直す。
#[test]
fn a_child_that_did_not_answer_is_replaced() {
    let entry = configured(
        "replaced",
        "let count = 0;
         module.exports = { classes: [], explain(name) { if (name === 'hang') for (;;) {} return String(++count); } };",
    );
    let sources = [source(&entry, 1, "title")];
    let explainer = explainer();
    assert_eq!(explained(&explainer, "a", &sources), Some("1".into()));
    assert_eq!(explained(&explainer, "a", &sources), Some("2".into()));
    assert_eq!(explained(&explainer, "hang", &sources), None);
    assert_eq!(explained(&explainer, "a", &sources), Some("1".into()));
}

#[test]
fn asking_does_not_wait() {
    let entry = configured("no-wait", "for (;;) {}");
    let explainer = explainer();
    let start = Instant::now();
    let sources = [source(&entry, 1, "title")];
    let answers = asked(&explainer, "a", &sources, &Arc::default());
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(answered(&answers), None);
}

#[test]
fn cancelled_questions_are_not_asked() {
    let entry = counting("cancelled");
    let sources = [source(&entry, 1, "title")];
    let explainer = explainer();
    let cancelled = Arc::new(AtomicBool::new(true));
    let answers = asked(&explainer, "a", &sources, &cancelled);
    assert_eq!(answered(&answers), None);
    // 子も起動していないので、後に書いたものを読む。
    fs::write(entry.with_file_name("tag"), "two").unwrap();
    assert_eq!(explained(&explainer, "a", &sources), Some("two 1".into()));

    // 順番を待つ間に取り消されたもの。1 つ目の答えを渡す所で止めて、その間に取り消す。
    let (go, wait) = channel::<()>();
    let question = Question {
        name: "a".into(),
        sources: sources.to_vec(),
    };
    explainer.ask(question, Arc::default(), move |_| {
        wait.recv_timeout(Duration::from_secs(60)).unwrap();
    });
    let cancelled = Arc::new(AtomicBool::new(false));
    let answers = asked(&explainer, "a", &sources, &cancelled);
    cancelled.store(true, Ordering::Relaxed);
    go.send(()).unwrap();
    assert_eq!(answered(&answers), None);
    assert_eq!(explained(&explainer, "a", &sources), Some("two 3".into()));
}
