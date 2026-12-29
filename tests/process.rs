//! サーバーと、その抽出の子プロセスの、終わり方を確かめる。

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use client::Client;
use serde_json::json;
use support::{CRASH, configured};
#[cfg(unix)]
use {
    html_class_taso_lsp::tailwind::{Explainer, IDLE, Worker},
    std::sync::atomic::AtomicBool,
    support::{LONG, counting, explained, source},
};

#[allow(dead_code, reason = "一部だけを使う")]
mod client;
#[allow(dead_code, reason = "一部だけを使う")]
mod support;

const SERVER: &str = env!("CARGO_BIN_EXE_html-class-taso-lsp");

/// 1 つずつ動かす。macOS では、同時に起動したほかの子にパイプが漏れ、閉じても終わりが届かないことがある。
fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 1 つの入口で子が落ち、もう 1 つで終わらなくても、サーバーは残り、ほかの入口に答える。
#[test]
fn the_server_survives_its_children() {
    let _alone = alone();
    let entry = configured("server", "module.exports = { classes: ['good'] }");
    let root = entry.parent().unwrap();
    let modules = root.join("node_modules");
    for (name, files) in [
        ("a", &CRASH[..]),
        ("z", &[("tailwind.config.js", "for (;;) {}")][..]),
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
    assert!(!errors.contains(UNCONFINED), "{errors}");
    assert!(errors.contains("tailwind: Assertion failed") || !cfg!(target_os = "macos"));
}

/// 囲えなかったときの記録。
const UNCONFINED: &str = "does not fully confine";

/// すでに囲われた中では、macOS は重ねて囲わせない。
#[cfg(target_os = "macos")]
#[test]
fn a_missing_sandbox_is_reported_once() {
    let _alone = alone();
    let entry = configured("unconfined", "module.exports = { classes: ['one'] }");
    let root = entry.parent().unwrap();
    let other = root.join("inner");
    fs::create_dir(&other).unwrap();
    let config = "module.exports = { classes: ['two'] }";
    fs::write(other.join("tailwind.config.js"), config).unwrap();

    let mut server = Command::new("/usr/bin/sandbox-exec");
    server.args(["-p", "(version 1)(allow default)", SERVER]);
    let mut client = Client::start_as(server);
    client.initialize(root, &json!({}));
    let page = root.join("page.html");
    client.did_open(&page, "<p class=''>");
    let limit = Instant::now() + Duration::from_secs(10);
    while client.completed(&page, (0, 10)).unwrap() != ["one", "two", "hover-a:"] {
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(50));
    }
    let errors = client.finish();
    assert_eq!(errors.matches(UNCONFINED).count(), 1, "{errors}");
    assert!(!errors.contains("initialization failed"), "{errors}");
}

/// 動いている本物の子が、囲われている。
#[cfg(target_os = "linux")]
#[test]
fn the_running_child_is_confined() {
    let _alone = alone();
    let entry = configured("confined", "for (;;) {}");
    let mut child = Command::new(SERVER)
        .args(["--extract", env!("CARGO_PKG_VERSION")])
        .arg(&entry)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let status = format!("/proc/{}/status", child.id());
    let limit = Instant::now() + Duration::from_secs(10);
    // 囲うときに、いつも立てるものと、seccomp。
    let is_confined = |status: &str| {
        ["NoNewPrivs:\t1", "Seccomp:\t2"]
            .iter()
            .all(|line| status.contains(line))
    };
    while !is_confined(&fs::read_to_string(&status).unwrap()) {
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// 強制終了でも、子は残らない。
#[cfg(unix)]
#[test]
fn a_killed_server_leaves_no_child() {
    let _alone = alone();
    let entry = configured("killed", "for (;;) {}");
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
    let _alone = alone();
    let root = configured("errors", "module.exports = { classes: [] }");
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
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{is_closed} {:?}",
            start.elapsed()
        );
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
    let _alone = alone();
    let entry = configured(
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

/// 入口 `entry` のクラスを尋ねている子の数。
#[cfg(unix)]
fn explaining(entry: &Path) -> usize {
    let pattern = format!("explain .*{}", entry.display());
    let found = Command::new("pgrep").args(["-f", &pattern]).output();
    let found = found.unwrap().stdout;
    found.iter().filter(|byte| **byte == b'\n').count()
}

/// 子の数が `count` になるまで待つ。
#[cfg(unix)]
fn wait_for_children(entry: &Path, count: usize) {
    let limit = Instant::now() + Duration::from_secs(20);
    while explaining(entry) != count {
        assert!(Instant::now() < limit, "{}: {count}", entry.display());
        thread::sleep(Duration::from_millis(20));
    }
}

/// 1 秒尋ねられなければ子は終わり、起動し直しても 1 つだけ。
#[cfg(unix)]
#[test]
fn an_idle_child_ends() {
    let _alone = alone();
    let entry = counting("ends-idle");
    let other = counting("ends-idle-other");
    let explainer = Explainer::new(Worker::new(SERVER), LONG).unwrap();
    let ask = |entry: &Path, version| {
        let found = explained(&explainer, "a", &[source(entry, version, "title")]);
        assert!(found.is_some());
    };
    for (entry, version) in [(&entry, 1), (&entry, 2), (&other, 1)] {
        let start = Instant::now();
        ask(entry, version);
        assert_eq!(explaining(entry), 1, "{:?}", start.elapsed());
    }
    assert_eq!(explaining(&entry), 0);
    drop(explainer);
    wait_for_children(&other, 0);

    let explainer = Explainer::new(Worker::new(SERVER), IDLE).unwrap();
    let start = Instant::now();
    assert!(explained(&explainer, "a", &[source(&other, 1, "title")]).is_some());
    wait_for_children(&other, 0);
    // すぐには終わらせない。
    assert!(
        start.elapsed() > Duration::from_millis(500),
        "{:?}",
        start.elapsed()
    );
}

/// 口をすべて手放すと、子も終わる。失敗した子も残らない。
#[cfg(unix)]
#[test]
fn a_dropped_explainer_leaves_no_child() {
    let _alone = alone();
    let entry = counting("ends-dropped");
    let explainer = Explainer::new(Worker::new(SERVER), LONG).unwrap();
    let held = explainer.clone();
    assert!(explained(&explainer, "a", &[source(&entry, 1, "title")]).is_some());
    drop(explainer);
    assert!(explained(&held, "a", &[source(&entry, 1, "title")]).is_some());
    drop(held);
    wait_for_children(&entry, 0);

    let worker = Worker::new(SERVER);
    let session = worker.session(&entry).unwrap();
    assert_eq!(explaining(&entry), 1);
    drop(session);
    // 手放すときに、待ち合わせまで終える。
    assert_eq!(explaining(&entry), 0);

    let endless = configured(
        "ends-hung",
        "module.exports = { classes: [], explain() { for (;;) {} } };",
    );
    let mut session = worker.session(&endless).unwrap();
    assert!(session.explain("a", &AtomicBool::new(false)).is_err());
    drop(session);
    assert_eq!(explaining(&endless), 0);
}

/// 尋ねている途中で強制終了しても、子は残らない。
#[cfg(unix)]
#[test]
fn a_killed_server_leaves_no_explaining_child() {
    let _alone = alone();
    let entry = configured(
        "ends-killed",
        "module.exports = { classes: ['a'], explain() { for (;;) {} } };",
    );
    let root = entry.parent().unwrap();
    let page = root.join("page.html");
    let mut client = Client::open(root, &json!({}));
    client.did_open(&page, "<p class='a'>");
    let limit = Instant::now() + Duration::from_secs(30);
    while client.completed(&page, (0, 11)).unwrap().is_empty() {
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(20));
    }
    client.send("textDocument/hover", &client::at(&page, 0, 11));
    wait_for_children(&entry, 1);
    // 手放すと、サーバーは強制終了される。
    drop(client);
    wait_for_children(&entry, 0);
}

/// 尋ねる子も、抽出の子と同じに囲う。答えられるようになったときには、もうかかっている。
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn an_explaining_child_is_confined() {
    let _alone = alone();
    let entry = counting("confined");
    let _session = Worker::new(SERVER).session(&entry).unwrap();
    let pattern = format!("explain .*{}", entry.display());
    let found = Command::new("pgrep").args(["-f", &pattern]).output();
    let found = String::from_utf8(found.unwrap().stdout).unwrap();
    let pid = found.trim();
    if cfg!(target_os = "linux") {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        assert!(status.contains("Seccomp:\t2"), "{status}");
        return;
    }
    // 尋ねる口は C の関数だけなので、Python から呼ぶ。1 なら断られる。
    let script = "import ctypes, sys
check = ctypes.CDLL('/usr/lib/libSystem.dylib').sandbox_check
names = (b'file-write-create', b'network-outbound', b'process-exec*', b'process-fork', b'file-read-data')
print(*(check(int(sys.argv[1]), name, 0) for name in names))";
    let checked = Command::new("python3")
        .args(["-I", "-c", script, pid])
        .output()
        .unwrap();
    let checked = String::from_utf8(checked.stdout).unwrap();
    assert_eq!(checked.trim(), "1 1 1 1 0");
}
