//! 抽出の子プロセスを、親の側から確かめる。

use std::fs;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use html_class_taso_lsp::tailwind::{Catalog, Failure, Worker, extract};
use support::{CRASH, configured};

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
