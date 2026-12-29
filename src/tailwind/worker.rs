//! 抽出を、子プロセスで行う。
//!
//! 設定は何をするか分からない。処理系ごと落ちることも、途中で止められないこともある。そこで、自分自身を
//! 起動して、その中で動かす。親は時間と返すものの長さを、子はメモリを見張り、超えたら子を終わらせる。
//!
//! 子は、設定を動かす前に、OS の機能で自分を囲う（`confine.rs`）。足りなければ、何が足りないかを知らせて続ける。
//!
//! 子の標準入力は、親が終わったことを知るためだけに使う。親がどう終わっても閉じる。

use std::env;
use std::ffi::OsString;
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::{self, Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

use super::{Catalog, Failure, MAX_ANSWER, confine, extract, runtime, session};
use crate::log;

/// 子として起動した印。後ろに、親の版と入口のパスが続く。
const ARGUMENT: &str = "--extract";
/// 動いている間に実行ファイルが置き換わると、別の版が起動する。
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 1 度の抽出か、クラスの CSS を答える用意にかけてよい時間。実測は、遅いものでも 1 秒ほど。
const TIME: Duration = Duration::from_secs(20);
/// 子の標準エラーの長さ。子は、記録をこれより短くする。
const MAX_ERRORS: usize = 64 << 10;
/// 子の使ってよいメモリ。JavaScript の上限（`runtime.rs`）に、TypeScript の変換などの分を足す。
const MEMORY: u64 = 1 << 30;
const MEMORY_INTERVAL: Duration = Duration::from_millis(10);

/// 子に渡す環境変数。実行ファイルを動かすのに要るもので、設定からは見えない。
const PASSED: &[&str] = if cfg!(windows) {
    &["SystemRoot"]
} else {
    &["LD_LIBRARY_PATH", "NIX_LD", "NIX_LD_LIBRARY_PATH"]
};

/// 子の起動の仕方。
#[derive(Clone, Debug)]
pub struct Worker {
    program: PathBuf,
    pub(super) time: Duration,
    /// 囲いの足りないことを、もう記録したか。入口ごとに繰り返さない。
    has_noted: Arc<AtomicBool>,
}

impl Worker {
    /// `program` は、このサーバーの実行ファイル。
    #[must_use]
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            time: TIME,
            has_noted: Arc::default(),
        }
    }

    /// 動いている、このサーバー自身。
    ///
    /// # Errors
    ///
    /// 実行ファイルの場所が分からないとき。
    pub fn own() -> io::Result<Self> {
        // Linux では、置き換えられても、消されても、動いているものそのものを指す。
        let running = Path::new("/proc/self/exe");
        if cfg!(target_os = "linux") && running.exists() {
            return Ok(Self::new(running));
        }
        env::current_exe().map(Self::new)
    }

    #[must_use]
    pub fn within(self, time: Duration) -> Self {
        Self { time, ..self }
    }

    /// 入口 `path` の Tailwind を、子プロセスで動かす。終わるまで待つ。
    ///
    /// # Errors
    ///
    /// Tailwind が入っていないか、設定が動かないか、上限を超えたとき。
    pub fn extract(&self, path: &Path) -> Result<Catalog, Failure> {
        let mut running = self.start(ARGUMENT, path, Stdio::piped())?;
        let end = Instant::now() + self.time;
        let (sender, streams) = channel();
        let child = &mut running.0;
        let started = child
            .stdout
            .take()
            .map(|stream| read(stream, Stream::Answer, &sender));
        let started = started.zip(
            child
                .stderr
                .take()
                .map(|stream| read(stream, Stream::Errors, &sender)),
        );
        if !matches!(started, Some((Ok(()), Ok(())))) {
            return Err(Failure::Broken("cannot read from the extraction".into()));
        }
        drop(sender);

        let (mut answer, mut errors) = (None, None);
        let mut keep = |(stream, bytes): (Stream, Vec<u8>)| {
            let is_short = bytes.len() <= stream.limit();
            match stream {
                Stream::Answer => answer = Some(bytes),
                Stream::Errors => errors = Some(bytes),
            }
            is_short
        };
        let mut broken = None;
        for _ in 0..2 {
            let rest = end.saturating_duration_since(Instant::now());
            broken = match streams.recv_timeout(rest).map(&mut keep) {
                Ok(true) => continue,
                Ok(false) => Some("the configuration wrote too much".to_owned()),
                Err(_) => Some(format!(
                    "the configuration did not finish within {} seconds",
                    self.time.as_secs()
                )),
            };
            break;
        }
        let status = running.stop();
        // 子が終わったので、どちらも閉じている。
        streams.iter().for_each(|read| {
            keep(read);
        });
        let answer = answer.unwrap_or_default();
        let (note, answer) = split_note(&answer);
        if let Some(note) = note
            && !self.has_noted.swap(true, Ordering::Relaxed)
        {
            let cause = String::from_utf8_lossy(note);
            log::write(&format!(
                "tailwind: the operating system does not fully confine the extraction: {cause}"
            ));
        }
        let errors = errors.unwrap_or_default();
        for line in String::from_utf8_lossy(&errors).lines() {
            // macOS が自分で書く。上の記録と同じことで、入口ごとに繰り返される。
            if note.is_none() || !line.starts_with("sandbox initialization failed") {
                log::write(&format!("tailwind: {line}"));
            }
        }
        if let Some(cause) = broken {
            return Err(Failure::Broken(cause));
        }
        if answer.is_empty() {
            let status = status.map_or_else(|error| error.to_string(), |status| status.to_string());
            let cause = format!("the extraction crashed ({status})");
            return Err(Failure::Broken(cause));
        }
        let answer: Result<Catalog, Failure> = serde_json::from_slice(answer)
            .map_err(|error| Failure::Broken(format!("unreadable answer: {error}")))?;
        // 処理系の欠陥で、子の中の確かめが働いていないかもしれない。
        answer?.checked()
    }

    /// `mode` で始まる引数を付けて、自分自身を起動する。
    pub(super) fn start(&self, mode: &str, path: &Path, errors: Stdio) -> Result<Running, Failure> {
        /// macOS では、同時に起動すると、ほかの子の標準入力が漏れて、閉じても終わりが届かない。
        static STARTING: Mutex<()> = Mutex::new(());

        let mut command = Command::new(&self.program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let passed = PASSED.iter();
        let passed = passed.filter_map(|name| Some((name, env::var_os(name)?)));
        let _alone = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        let child = command
            .args([mode, VERSION])
            .arg(path)
            .env_clear()
            .envs(passed)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(errors)
            .spawn();
        child.map(Running).map_err(|error| {
            let program = self.program.display();
            Failure::Broken(format!("cannot start {program}: {error}"))
        })
    }
}

/// 子の書くもの。
#[derive(Clone, Copy)]
enum Stream {
    Answer,
    Errors,
}

impl Stream {
    fn limit(self) -> usize {
        match self {
            Self::Answer => MAX_ANSWER,
            Self::Errors => MAX_ERRORS,
        }
    }
}

/// 子の標準出力の、囲いの足りない所と、結果の JSON。足りない所は、あるときだけ初めの行にある。JSON は改行を含まない。
fn split_note(written: &[u8]) -> (Option<&[u8]>, &[u8]) {
    match written.iter().position(|byte| *byte == b'\n') {
        Some(end) => (Some(&written[..end]), &written[end + 1..]),
        None => (None, written),
    }
}

/// 閉じるか、上限を超えるまで読んで、`sender` に送る。
fn read(
    stream: impl Read + Send + 'static,
    kind: Stream,
    sender: &Sender<(Stream, Vec<u8>)>,
) -> io::Result<()> {
    let sender = sender.clone();
    let reader = thread::Builder::new().name("extraction".into());
    reader.spawn(move || {
        let mut bytes = Vec::new();
        let mut stream = stream.take(kind.limit() as u64 + 1);
        // 途中で読めなくなったら、そこまで。
        stream.read_to_end(&mut bytes).ok();
        sender.send((kind, bytes)).ok();
    })?;
    Ok(())
}

/// 動いている子。どう抜けても、終わらせて待ち合わせる。
pub(super) struct Running(pub(super) Child);

impl Running {
    /// もう終わっていれば、その終わり方を返す。
    fn stop(&mut self) -> io::Result<ExitStatus> {
        self.0.kill().ok();
        self.0.wait()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop().ok();
    }
}

// ここから下は、子の側。

/// 抽出か、クラスの説明のために起動されたのなら、結果を標準出力に書いて終わる。`main` の初めに呼ぶ。
pub fn answer_if_asked() {
    let mut arguments = env::args_os().skip(1);
    match arguments.next() {
        Some(first) if first == ARGUMENT => answer(&work(arguments)),
        Some(first) if first == session::ARGUMENT => answer(&session::serve(arguments)),
        _ => {}
    }
}

/// 別のスレッドで見張る。
pub(super) fn watch(name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), Failure> {
    let watcher = thread::Builder::new().name(name.into()).spawn(work);
    let started = watcher.map(drop);
    started.map_err(|error| Failure::Broken(format!("cannot start a thread: {error}")))
}

fn work(arguments: impl Iterator<Item = OsString>) -> Result<Catalog, Failure> {
    let entry = entry(arguments)?;
    if let Err(cause) = set_up_process() {
        // 設定が動く前に書く。落ちても、終わらなくても、親に届く。
        let mut output = io::stdout().lock();
        writeln!(output, "{}", cause.replace('\n', " ")).ok();
        output.flush().ok();
    }
    watch("parent", end_with_parent)?;
    watch("memory", limit_memory)?;
    extract(&entry)
}

/// 渡された入口。親が別の版なら断る。
pub(super) fn entry(mut arguments: impl Iterator<Item = OsString>) -> Result<PathBuf, Failure> {
    let broken = |cause: &str| Failure::Broken(cause.to_owned());
    if arguments.next().is_none_or(|version| version != VERSION) {
        return Err(broken("the server was updated; restart it"));
    }
    let entry = arguments.next().ok_or_else(|| broken("no entry"))?;
    Ok(entry.into())
}

/// このプロセスの全体に効く設定。ほかのスレッドを作る前で、設定の JavaScript を動かす前に、1 度だけ呼ぶ。
/// 返すのは、囲いの足りない所。
pub(super) fn set_up_process() -> Result<(), String> {
    // メモリの足りない機械では、親より先に終わらされるようにする。
    if cfg!(target_os = "linux") {
        std::fs::write("/proc/self/oom_score_adj", "1000").ok();
    }
    // 囲うと、上の設定も書けなくなる。
    confine::confine()
}

/// 初めの 1 つだけを書いて終わる。
fn answer(result: &Result<impl Serialize, Failure>) -> ! {
    let mut written = serde_json::to_vec(result).unwrap_or_default();
    if written.len() > MAX_ANSWER {
        let failure: Result<(), _> = Err(Failure::too_large());
        written = serde_json::to_vec(&failure).unwrap_or_default();
    }
    // 終わるまで離さないので、ほかのスレッドは書けない。
    let mut output = io::stdout().lock();
    output.write_all(&written).ok();
    output.flush().ok();
    process::exit(0)
}

/// 親が終わると、標準入力が閉じる。
fn end_with_parent() {
    io::copy(&mut io::stdin(), &mut io::sink()).ok();
    process::exit(1)
}

/// 処理系の上限は、TypeScript の変換や、スタックには効かない。
pub(super) fn limit_memory() {
    while let Some(used) = memory_used() {
        if used > MEMORY {
            let cause = runtime::too_much_memory(MEMORY);
            answer(&Err::<(), _>(Failure::Broken(cause)));
        }
        thread::sleep(MEMORY_INTERVAL);
    }
}

/// これまでにいちばん多く使ったメモリ。分からない OS では `None`。
#[cfg(target_os = "macos")]
pub(super) fn memory_used() -> Option<u64> {
    use nix::sys::resource::{UsageWho, getrusage};
    let usage = getrusage(UsageWho::RUSAGE_SELF).ok()?;
    u64::try_from(usage.max_rss()).ok()
}

#[cfg(target_os = "linux")]
pub(super) fn memory_used() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let peak = status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?;
    let kilobytes: u64 = peak.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kilobytes << 10)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn memory_used() -> Option<u64> {
    None
}
