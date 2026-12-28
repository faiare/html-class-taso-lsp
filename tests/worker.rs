//! 抽出の子プロセスを、親の側から確かめる。

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use html_class_taso_lsp::tailwind::{Catalog, Failure, Worker, extract};
use serde_json::json;

use client::Client;

#[allow(dead_code, reason = "一部だけを使う")]
mod client;

const SERVER: &str = env!("CARGO_BIN_EXE_html-class-taso-lsp");

/// 設定の `classes` をそのまま返す、偽の Tailwind。設定が `//ts` で始まれば TypeScript。
fn project(name: &str, config: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("worker")
        .join(name);
    fs::remove_dir_all(&root).ok();
    let home = root.join("node_modules/tailwindcss");
    fs::create_dir_all(home.join("lib/lib")).unwrap();
    let package = r#"{ "name": "tailwindcss", "version": "3.0.0" }"#;
    fs::write(home.join("package.json"), package).unwrap();
    fs::write(home.join("resolveConfig.js"), "module.exports = x => x").unwrap();
    let context = "exports.createContext = config => ({ getClassList: () => config.classes, getVariants: () => [{ name: 'hover', values: ['a'] }] })";
    fs::write(home.join("lib/lib/setupContextUtils.js"), context).unwrap();
    let is_typed = config.starts_with("//ts");
    let entry = root.join(if is_typed {
        "tailwind.config.ts"
    } else {
        "tailwind.config.js"
    });
    fs::write(&entry, config).unwrap();
    entry
}

fn run(name: &str, config: &str, seconds: u64) -> Result<Catalog, Failure> {
    let worker = Worker::new(SERVER).within(Duration::from_secs(seconds));
    worker.extract(&project(name, config))
}

fn failure(name: &str, config: &str, seconds: u64) -> String {
    match run(name, config, seconds) {
        Err(Failure::Broken(cause)) => cause,
        other => panic!("{name}: {:?}", other.map(|found| found.classes.len())),
    }
}

/// 途中の ESM の見張りを外し、処理系の `assert` に当てる設定。
const CRASH: [(&str, &str); 3] = [
    (
        "tailwind.config.js",
        r#"const has=Set.prototype.has; Set.prototype.has=function(x){return String(x).endsWith('.mjs')?false:has.call(this,x)};require('./a.mjs'); module.exports={}"#,
    ),
    (
        "a.mjs",
        r#"import {createRequire} from 'module'; const r=createRequire(import.meta.url)('./b.mjs'); export const x=1; export const z=r.y();"#,
    ),
    (
        "b.mjs",
        r#"import {x} from './a.mjs'; export const y=()=>x;"#,
    ),
];

#[test]
fn the_result_is_the_same_as_in_one_process() {
    let entry = project(
        "same",
        "module.exports = { classes: ['a', ['b', { modifiers: ['1'] }], 'あ\\ud800', 'c'.repeat(1001)] }",
    );
    let found = Worker::new(SERVER).extract(&entry).unwrap();
    assert_eq!(found, extract(&entry).unwrap());
    // 長すぎる名前は空にして、番号を変えない。
    let names: Vec<_> = found.classes.iter().map(|name| &**name).collect();
    assert_eq!(names, ["a", "b", "あ\u{fffd}", ""]);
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
    let entry = project("crash", CRASH[0].1);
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
    let entry = project("program", "module.exports = { classes: ['a'] }");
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

/// 1 つの入口で子が落ち、もう 1 つで終わらなくても、サーバーは残り、ほかの入口に答える。
#[test]
fn the_server_survives_its_children() {
    let entry = project("server", "module.exports = { classes: ['good'] }");
    let root = entry.parent().unwrap();
    let modules = root.join("node_modules");
    for (name, files) in [
        ("a", &CRASH[..]),
        ("b", &[("tailwind.config.js", "for (;;) {}")][..]),
    ] {
        fs::create_dir_all(root.join(name)).unwrap();
        for (file, text) in files {
            fs::write(root.join(name).join(file), text).unwrap();
        }
    }
    assert!(modules.exists());
    let mut client = Client::open(root, &json!({}));
    let page = root.join("a/page.html");
    client.did_open(&page, "<p class=''>");
    let limit = Instant::now() + Duration::from_secs(60);
    // 近い入口は失敗し、残ったものを使う。
    while client.completed(&page, (0, 10)).unwrap() != ["good", "hover-a:"] {
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(50));
    }
    let errors = client.finish();
    assert!(errors.contains("the extraction crashed"), "{errors}");
    assert!(errors.contains("tailwind: Assertion failed") || !cfg!(target_os = "macos"));
}

/// 強制終了でも、子は残らない。
#[cfg(unix)]
#[test]
fn a_killed_server_leaves_no_child() {
    let entry = project("killed", "for (;;) {}");
    let is_running = || {
        let pattern = format!("extract .*{}", entry.display());
        let found = Command::new("pgrep").args(["-f", &pattern]).output();
        !found.unwrap().stdout.is_empty()
    };
    let wait_until = |expected: bool| {
        let limit = Instant::now() + Duration::from_secs(10);
        while is_running() != expected {
            assert!(Instant::now() < limit, "{expected}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    let mut server = start(Stdio::null());
    initialize(&mut server, entry.parent().unwrap());
    wait_until(true);
    server.kill().unwrap();
    server.wait().unwrap();
    wait_until(false);
}

/// 読まれない標準エラーと、閉じた標準エラー。
#[test]
fn standard_error_does_not_stop_the_server() {
    let root = project("errors", "module.exports = { classes: [] }");
    let root = root.parent().unwrap();
    for is_closed in [false, true] {
        let mut server = start(Stdio::piped());
        let errors = server.stderr.take().filter(|_| !is_closed);
        let input = server.stdin.as_mut().unwrap();
        // 1 つごとに、読めなかったことを記録する。
        for _ in 0..5000 {
            input.write_all(b"Content-Length: 1\r\n\r\n{").unwrap();
        }
        initialize(&mut server, root);
        drop(server.stdin.take());
        let start = Instant::now();
        assert_eq!(server.wait().unwrap().code(), Some(1));
        assert!(start.elapsed() < Duration::from_secs(5), "{is_closed}");
        drop(errors);
    }
}

fn start(errors: Stdio) -> Child {
    let mut command = Command::new(SERVER);
    command.stdin(Stdio::piped()).stdout(Stdio::piped());
    command.stderr(errors).spawn().unwrap()
}

/// `root` を開き、答えが届くまで待つ。
fn initialize(server: &mut Child, root: &Path) {
    let params = json!({"rootUri": client::uri(root), "capabilities": {}});
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params});
    let body = body.to_string();
    let input = server.stdin.as_mut().unwrap();
    write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut first = [0; 16];
    let output = server.stdout.as_mut().unwrap();
    output.read_exact(&mut first).unwrap();
    assert!(first.starts_with(b"Content-Length:"));
}

/// 親が終わると、標準入力が閉じる。
#[test]
fn the_child_ends_with_its_parent() {
    let entry = project(
        "orphan",
        "'a'.repeat(1.2e8).indexOf('a'.repeat(6e7) + 'b');",
    );
    let mut child = Command::new(SERVER)
        .args(["--extract", env!("CARGO_PKG_VERSION")])
        .arg(&entry)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_secs(1));
    assert!(child.try_wait().unwrap().is_none());
    drop(child.stdin.take());
    let start = Instant::now();
    let status = child.wait().unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(status.code(), Some(1));
    let mut written = String::new();
    child.stdout.unwrap().read_to_string(&mut written).unwrap();
    assert_eq!(written, "");
}
