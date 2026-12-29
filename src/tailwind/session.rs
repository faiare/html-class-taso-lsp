//! クラスの CSS を、子プロセスの中の Tailwind に尋ねる。
//!
//! 初めて尋ねたときに子を起動し、しばらく尋ねられなければ終わらせる。続けて尋ねる間は、用意の時間が
//! かからない。子は 1 度に 1 つだけで、`worker.rs` の抽出と同じように囲い、見張る。
//!
//! 親は、標準入力に、クラスの名前を JSON で 1 行ずつ書く。子は、用意ができたときと、1 つを答えるごとに、
//! 標準出力に JSON を 1 行書く。

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{self, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::Duration;

use super::worker::{Running, entry, limit_memory, set_up_process, watch};
use super::{Failure, MAX_NAME, Worker, runtime};
use crate::log;

/// 子として起動した印。後ろに、親の版と入口のパスが続く。
pub(super) const ARGUMENT: &str = "--explain";

/// 尋ねられなくなってから、子を終わらせるまでの時間。
const IDLE: Duration = Duration::from_secs(1);
/// 用意と、1 つの答えにかけてよい時間。実測は、用意が 0.3 秒まで、答えが 1 ミリ秒ほど。
const PREPARATION: Duration = Duration::from_secs(10);
const REPLY: Duration = Duration::from_secs(5);
/// 1 行の長さの上限。CSS は、`js/tailwind.js` がこれよりずっと短く切る。
const MAX_LINE: u64 = 256 << 10;

/// 子の書く 1 行。
type Reply = Result<Option<String>, Failure>;

/// 1 つの入口の Tailwind を動かしている子。手放すと終わる。
pub struct Session {
    input: ChildStdin,
    replies: Receiver<Vec<u8>>,
    _child: Running,
}

impl Worker {
    /// 入口 `path` の Tailwind を子プロセスで用意する。できるまで待つ。
    ///
    /// # Errors
    ///
    /// Tailwind が入っていないか、設定が動かないか、時間を超えたとき。
    pub fn session(&self, path: &Path) -> Result<Session, Failure> {
        // 設定の記録は、抽出のときに残している。
        let mut child = self.start(ARGUMENT, path, Stdio::null())?;
        let pipes = child.0.stdin.take().zip(child.0.stdout.take());
        let broken = || Failure::Broken("cannot talk to the process".into());
        let (input, output) = pipes.ok_or_else(broken)?;
        let (sender, replies) = channel();
        let reader = thread::Builder::new().name("explanation".into());
        let reader = reader.spawn(move || {
            let mut output = BufReader::new(output);
            while let Some(line) = read_line(&mut output) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        reader.map_err(|_| broken())?;
        let session = Session {
            input,
            replies,
            _child: child,
        };
        session.reply(PREPARATION)?;
        Ok(session)
    }
}

impl Session {
    /// クラス `name` の CSS。Tailwind のクラスでなければ `None`。
    ///
    /// # Errors
    ///
    /// 子が終わったか、時間を超えたとき。もう尋ねられない。
    pub fn explain(&mut self, name: &str) -> Reply {
        let mut line = serde_json::Value::from(name).to_string();
        line.push('\n');
        let written = self.input.write_all(line.as_bytes());
        written.map_err(|error| Failure::Broken(format!("cannot ask the process: {error}")))?;
        self.reply(REPLY)
    }

    fn reply(&self, limit: Duration) -> Reply {
        let line = self.replies.recv_timeout(limit).map_err(|error| {
            Failure::Broken(match error {
                RecvTimeoutError::Timeout => {
                    format!("no answer within {} seconds", limit.as_secs())
                }
                RecvTimeoutError::Disconnected => "the process crashed".into(),
            })
        })?;
        serde_json::from_slice(&line)
            .map_err(|error| Failure::Broken(format!("unreadable answer: {error}")))?
    }
}

/// 次の 1 行。終わりか、長すぎれば `None`。
fn read_line(input: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let read = input.take(MAX_LINE).read_until(b'\n', &mut line).ok()?;
    (read > 0 && (read as u64) < MAX_LINE).then_some(line)
}

/// 尋ねる先の、Tailwind の入口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub entry: PathBuf,
    /// 入口の使うファイルの版（[`crate::index::Entry::version`]）。変わっていれば、子を起動し直す。
    pub version: u64,
    /// 利用者に見せる名前。
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub name: String,
    /// 初めに答えられたものを使う。
    pub sources: Vec<Source>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Explained {
    /// 答えた [`Source`] の `title`。
    pub title: String,
    pub css: String,
}

struct Job {
    question: Question,
    cancelled: Arc<AtomicBool>,
    then: Box<dyn FnOnce(Option<Explained>) + Send>,
}

/// 尋ねる口。専用のスレッドが子を持ち、1 つずつ尋ねる。すべて手放すと、子も終わる。
#[derive(Clone)]
pub struct Explainer(Sender<Job>);

impl Explainer {
    /// # Errors
    ///
    /// スレッドを作れないとき。
    pub fn new(worker: Worker) -> io::Result<Self> {
        let (sender, jobs) = channel();
        let thread = thread::Builder::new().name("explainer".into());
        thread.spawn(move || {
            let mut child = Keeper {
                worker,
                held: None,
                broken: HashMap::new(),
            };
            child.serve(&jobs);
        })?;
        Ok(Self(sender))
    }

    /// `question` の答えを、別のスレッドで `then` に渡す。待たせない。答えられなければ `None`。
    ///
    /// `cancelled` が立っていれば、尋ねずに `None` を渡す。
    pub fn ask(
        &self,
        question: Question,
        cancelled: Arc<AtomicBool>,
        then: impl FnOnce(Option<Explained>) + Send + 'static,
    ) {
        let then = Box::new(then);
        let job = Job {
            question,
            cancelled,
            then,
        };
        if let Err(unsent) = self.0.send(job) {
            (unsent.0.then)(None);
        }
    }
}

/// 子を持つ側。
struct Keeper {
    worker: Worker,
    held: Option<(PathBuf, u64, Session)>,
    /// 用意できなかった入口と、その版。ファイルが変わるまで、繰り返さない。
    broken: HashMap<PathBuf, u64>,
}

impl Keeper {
    fn serve(&mut self, jobs: &Receiver<Job>) {
        loop {
            let job = if self.held.is_some() {
                jobs.recv_timeout(IDLE)
            } else {
                jobs.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match job {
                Ok(job) => {
                    // 落ちても、次に答える。落ちた場所は標準エラーに出る。
                    let answer = || self.answer(&job.question, &job.cancelled);
                    let found = catch_unwind(AssertUnwindSafe(answer)).unwrap_or_default();
                    (job.then)(found);
                }
                Err(RecvTimeoutError::Timeout) => self.held = None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn answer(&mut self, question: &Question, cancelled: &AtomicBool) -> Option<Explained> {
        if question.name.len() > MAX_NAME {
            return None;
        }
        question.sources.iter().find_map(|source| {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            let session = self.session(source)?;
            let css = session.explain(&question.name).unwrap_or_else(|failure| {
                self.held = None;
                note(source, &failure);
                None
            })?;
            Some(Explained {
                title: source.title.clone(),
                css,
            })
        })
    }

    /// `source` の子。なければ起動する。
    fn session(&mut self, source: &Source) -> Option<&mut Session> {
        let Source { entry, version, .. } = source;
        let held = self.held.take();
        let held = held.filter(|(path, own, _)| path == entry && own == version);
        if held.is_none() {
            if self.broken.get(entry) == Some(version) {
                return None;
            }
            match self.worker.session(entry) {
                Ok(session) => self.held = Some((entry.clone(), *version, session)),
                Err(failure) => {
                    note(source, &failure);
                    self.broken.insert(entry.clone(), *version);
                }
            }
        } else {
            self.held = held;
        }
        self.held.as_mut().map(|(_, _, session)| session)
    }
}

fn note(source: &Source, failure: &Failure) {
    let entry = source.entry.display();
    log::write(&format!("cannot explain classes of {entry}: {failure}"));
}

// ここから下は、子の側。

/// 標準入力が閉じるまで答える。返るのは、用意できなかったとき。
pub(super) fn serve(arguments: impl Iterator<Item = OsString>) -> Result<(), Failure> {
    let entry = entry(arguments)?;
    // 囲いの足りないことは、抽出のときに記録している。
    set_up_process().ok();
    let (sender, names) = channel();
    watch("parent", move || {
        let mut input = BufReader::new(io::stdin());
        while let Some(line) = read_line(&mut input) {
            let Ok(name) = serde_json::from_slice(&line) else {
                break;
            };
            sender.send(name).ok();
        }
        // 親が終わると、標準入力が閉じる。
        process::exit(1);
    })?;
    watch("memory", limit_memory)?;
    runtime::explain_all(&entry, names, |css| write(&Ok(css))).map_err(Failure::Broken)
}

fn write(reply: &Reply) {
    let mut line = serde_json::to_vec(reply).unwrap_or_default();
    line.push(b'\n');
    let mut output = io::stdout().lock();
    // 親が閉じていれば、まもなく終わる。
    output.write_all(&line).and_then(|()| output.flush()).ok();
}
