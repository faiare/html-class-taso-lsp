//! 標準入出力で話す言語サーバー。
//!
//! 状態を変えるのはメインループだけで、入力と裏の仕事の結果を 1 本の列（[`Event`]）で受け取る。
//! 要求には、その時点の写し（[`Snapshot`]）を渡し、専用のスレッドで答えを作る。

mod capabilities;
mod completion;
mod definition;
mod folders;
mod hover;
mod position;
mod query;
mod uri;

use std::collections::{BTreeMap, HashSet};
use std::io::{self, BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use lsp_server::{ErrorCode, Message, Notification, Request, RequestId, Response, ResponseError};
use lsp_types::notification::{
    Cancel, DidChangeTextDocument, DidChangeWatchedFiles, DidChangeWorkspaceFolders,
    DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument, Exit, Initialized,
    Notification as _,
};
use lsp_types::request::{Initialize, RegisterCapability, Request as _, Shutdown};
use lsp_types::{FileChangeType, NumberOrString, Uri, VersionedTextDocumentIdentifier};
use rayon::{ThreadPool, ThreadPoolBuilder};
use serde_json::{Value, json};
use taso_lsp_base::text::Text;
use taso_lsp_base::transport::{self, Incoming, Marked, Outgoing};

use crate::index::Index;
use crate::language::Language;
use crate::locale::{Locale, localized};
use crate::log;
use crate::page::Page;
use crate::project::{
    Changes, Extracted, Opened, Update, extract, installed, is_indexed, load, reload,
};
use crate::tailwind::{Explainer, Failure, IDLE, Worker};
use query::{Answer, Asked, Client, Document, Outcome, Query, Snapshot, error};

/// 入れ子の深いファイルでも足りるように、広めに取る。
const STACK: usize = 8 << 20;

/// 操作への応答に使うスレッドの数。ホバーと定義を同時に尋ねられても待たせない。
const RESPONDERS: usize = 2;

/// ファイルの変更を知らせてもらう登録の印。登録の要求の番号にも使う。
const WATCHING: &str = "html-class-taso-lsp/watching";

/// Tailwind の入口に関わる変更が、これだけ途切れたら抽出し直す。`npm install` などでは、次々に届く。
const QUIET: Duration = Duration::from_millis(300);
/// 途切れなくても、初めの変更からこれだけ経ったら抽出し直す。
const LONGEST: Duration = Duration::from_secs(5);

/// メインループが受け取るもの。
enum Event {
    Message(Incoming),
    /// 標準入力が閉じた。
    Disconnected,
    Indexed(Box<Index>),
    Reloaded(Update),
    /// Tailwind の入口の抽出が終わった。
    Extracted {
        entry: PathBuf,
        extracted: Extracted,
    },
    Answered {
        ticket: u64,
        /// 索引を待つなら `None`。
        answer: Result<Option<Answer>, ResponseError>,
    },
}

/// 標準入出力で、終わるまで話す。
///
/// # Errors
///
/// スレッドを作れないとき。
pub fn run() -> io::Result<ExitCode> {
    log::record_panics();
    let (events, incoming) = channel();
    let (outgoing, messages) = channel::<Outgoing>();
    let input = events.clone();
    thread::Builder::new()
        .name("reader".into())
        .spawn(move || read(&mut BufReader::new(io::stdin()), &input))?;
    let writer = thread::Builder::new()
        .name("writer".into())
        .spawn(move || {
            let mut output = io::stdout().lock();
            messages
                .into_iter()
                .try_for_each(|message| message.write(&mut output))
        })?;
    let main = thread::Builder::new()
        .name("main loop".into())
        .stack_size(STACK)
        .spawn(move || serve(events, &incoming, outgoing))?;
    let code = main
        .join()
        .map_err(|_| io::Error::other("the main loop panicked"))??;
    // 残りの応答を書き終えてから終わる。相手が先に閉じていれば、書けなくてよい。
    writer.join().ok();
    log::finish();
    Ok(code)
}

/// 入力が閉じるまで読み、最後に必ず [`Event::Disconnected`] を送る。
fn read(input: &mut impl BufRead, events: &Sender<Event>) {
    // 途中で落ちても知らせないと、メインループが、もう来ない入力を待ち続ける。落ちた場所は標準エラーに出る。
    catch_unwind(AssertUnwindSafe(|| read_messages(input, events))).ok();
    events.send(Event::Disconnected).ok();
}

fn read_messages(input: &mut impl BufRead, events: &Sender<Event>) {
    loop {
        match transport::read(input) {
            Ok(Some(incoming)) => {
                if events.send(Event::Message(incoming)).is_err() {
                    return;
                }
            }
            // 壊れたメッセージは飛ばす。番号も読めないので、応えようがない。
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                log::write(&format!("skipped an unreadable message: {error}"));
            }
            Ok(None) | Err(_) => return,
        }
    }
}

fn serve(
    events: Sender<Event>,
    incoming: &Receiver<Event>,
    outgoing: Sender<Outgoing>,
) -> io::Result<ExitCode> {
    let Some((id, params)) = await_initialize(incoming, &outgoing) else {
        return Ok(ExitCode::FAILURE);
    };
    let mut server = Server::new(&params, events, outgoing)?;
    let result =
        capabilities::initialize_result(server.client, server.has_folders, server.sends_saves);
    server.respond(id, Ok(result.to_string()));
    server.start_indexing();
    loop {
        let event = match server.wakes_in() {
            None => incoming.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(rest) => incoming.recv_timeout(rest),
        };
        match event {
            Ok(event) => {
                if let Some(code) = server.handle(event) {
                    return Ok(code);
                }
            }
            Err(RecvTimeoutError::Timeout) => server.start_extracting(),
            Err(RecvTimeoutError::Disconnected) => return Ok(ExitCode::FAILURE),
        }
    }
}

/// `initialize` を待つ。その前に終わったら `None`。
///
/// パラメーターは、届いたままの形で返す。`lsp-types` は 3.17 までで、3.18 の値を断ってしまう。使わない
/// 項目のために話を始められなくならないよう、要るものだけを読む。
fn await_initialize(
    incoming: &Receiver<Event>,
    outgoing: &Sender<Outgoing>,
) -> Option<(RequestId, Value)> {
    for event in incoming {
        let message = match event {
            Event::Message(incoming) => incoming.message,
            Event::Disconnected => break,
            _ => continue,
        };
        let (id, code, message) = match message {
            Message::Request(request) if request.method == Initialize::METHOD => {
                if request.params["capabilities"].is_object() {
                    return Some((request.id, request.params));
                }
                let message = localized!(
                    query::locale(&request.params),
                    "`capabilities` is missing",
                    "capabilities がない"
                );
                (request.id, ErrorCode::InvalidParams, message)
            }
            Message::Request(request) => (
                request.id,
                ErrorCode::ServerNotInitialized,
                // 相手の言語は、まだ分からない。
                "The server is not initialized".into(),
            ),
            Message::Notification(sent) if sent.method == Exit::METHOD => break,
            _ => continue,
        };
        let response = Response::new_err(id, code as i32, message);
        outgoing.send(Outgoing::Message(response.into())).ok();
    }
    None
}

/// まだ応えていない要求。
struct Pending {
    id: RequestId,
    query: Query,
    /// 届いた時点で知らされていた、ファイルの変更の回。
    needs: u64,
    /// 答えを作り始めたときの状態の版。待っていれば `None`。
    revision: Option<u64>,
    /// クラス名の中を尋ねていて、索引が要ると分かったか。
    needs_index: bool,
    cancelled: Arc<AtomicBool>,
}

struct Server {
    client: Client,
    events: Sender<Event>,
    outgoing: Sender<Outgoing>,
    responders: ThreadPool,
    background: ThreadPool,
    /// Tailwind の抽出。1 つずつ動かし、メモリを使いすぎない。
    extractor: ThreadPool,
    worker: Worker,
    /// Tailwind のクラスの CSS を尋ねる先。
    explainer: Explainer,

    snapshot: Snapshot,
    /// `snapshot` が変わるたびに増やす（[`Self::snapshot_changed`]）。
    revision: u64,

    /// 届いた順。待っていたものも、この順に答えを作り始める。
    requests: BTreeMap<u64, Pending>,
    next_ticket: u64,

    /// ディスクから読む回。最初の索引作りが 1 回目。
    received: u64,
    applied: u64,
    /// 読んでいる回。1 度に 1 つずつ読み、古い内容で上書きしない。
    reading: Option<u64>,
    /// 次の回で読み直すもの。
    changes: Changes,

    /// 知らせてほしいファイルの登録を、相手が受け付けるか。
    registers_watchers: bool,
    /// 抽出しているか。
    is_extracting: bool,
    /// 抽出の間に変わったもの。どのファイルを使うかは、終わるまで分からない。
    changed_meanwhile: HashSet<PathBuf>,
    /// 待っている入口の、変更の届いた初めと終わりの時刻。すぐに抽出してよければ `None`。
    disturbed: Option<(Instant, Instant)>,
    /// 作業フォルダーを、相手が扱うか。
    has_folders: bool,
    /// 文書の保存を、相手が知らせてくるか。
    sends_saves: bool,
    shut_down: bool,
}

impl Server {
    fn new(params: &Value, events: Sender<Event>, outgoing: Sender<Outgoing>) -> io::Result<Self> {
        let capabilities = &params["capabilities"];
        let workspace = &capabilities["workspace"];
        let folders = folders::initial(params);
        let worker = Worker::own()?;
        Ok(Self {
            client: Client::new(params),
            events,
            outgoing,
            responders: pool("responder", RESPONDERS)?,
            // 0 は、CPU の数だけ。
            background: pool("background", 0)?,
            extractor: pool("extractor", 1)?,
            explainer: Explainer::new(worker.clone(), IDLE)?,
            worker,
            snapshot: Snapshot {
                index: Arc::new(Index::new(folders)),
                documents: Arc::default(),
            },
            revision: 0,
            requests: BTreeMap::new(),
            next_ticket: 0,
            received: 0,
            applied: 0,
            reading: None,
            changes: Changes::default(),
            registers_watchers: workspace["didChangeWatchedFiles"]["dynamicRegistration"] == true,
            is_extracting: false,
            changed_meanwhile: HashSet::new(),
            disturbed: None,
            has_folders: workspace["workspaceFolders"] == true,
            sends_saves: capabilities["textDocument"]["synchronization"]["didSave"] == true,
            shut_down: false,
        })
    }

    /// 起きたことを 1 つ扱う。終わるときは、終了コードを返す。
    fn handle(&mut self, event: Event) -> Option<ExitCode> {
        match event {
            Event::Message(Incoming { message, marked }) => match message {
                Message::Request(request) => self.request(request),
                Message::Notification(sent) if sent.method == Exit::METHOD => {
                    return Some(self.exit_code());
                }
                Message::Notification(sent) => self.notified(sent, &marked),
                // こちらから送る要求は登録だけ。断られても、開いたファイルの変更は分かる。
                Message::Response(_) => {}
            },
            Event::Disconnected => return Some(self.exit_code()),
            Event::Indexed(index) => self.indexed(*index),
            Event::Reloaded(update) => self.reloaded(update),
            Event::Extracted { entry, extracted } => self.extracted(&entry, extracted),
            Event::Answered { ticket, answer } => self.answered(ticket, answer),
        }
        None
    }

    fn exit_code(&self) -> ExitCode {
        if self.shut_down {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }

    fn send(&self, message: impl Into<Message>) {
        // 相手が閉じていれば、まもなく `Disconnected` が届く。
        self.outgoing.send(Outgoing::Message(message.into())).ok();
    }

    /// `answer` は、結果を JSON にしたもの。
    fn respond(&self, id: RequestId, answer: Result<String, ResponseError>) {
        match answer {
            Ok(result) => {
                self.outgoing.send(Outgoing::Answer { id, result }).ok();
            }
            Err(error) => self.send(Response {
                id,
                response_result: Err(error),
            }),
        }
    }

    // 要求。

    fn request(&mut self, request: Request) {
        let id = request.id;
        if self.shut_down {
            let message = localized!(
                self.client.locale,
                "The server is shutting down",
                "shutdown の後の要求"
            );
            let error = error(ErrorCode::InvalidRequest, &message);
            return self.respond(id, Err(error));
        }
        let method = request.method.as_str();
        let asked = match method {
            Initialize::METHOD => {
                let message = localized!(
                    self.client.locale,
                    "`initialize` can be sent only once",
                    "initialize は 1 度だけ送れる"
                );
                Err(error(ErrorCode::InvalidRequest, &message))
            }
            Shutdown::METHOD => {
                self.shut_down = true;
                Ok(Asked::Known(Value::Null))
            }
            _ => query::read(method, request.params, &self.snapshot).unwrap_or_else(|| {
                let message = localized!(
                    self.client.locale,
                    "Unsupported request: {method}",
                    "扱わない要求: {method}"
                );
                Err(error(ErrorCode::MethodNotFound, &message))
            }),
        };
        match asked {
            Ok(Asked::Query(query)) => self.start(id, query),
            Ok(Asked::Known(value)) => self.respond(id, Ok(value.to_string())),
            Err(error) => self.respond(id, Err(error)),
        }
    }

    fn start(&mut self, id: RequestId, query: Query) {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.requests.insert(
            ticket,
            Pending {
                id,
                query,
                needs: self.received,
                revision: None,
                needs_index: false,
                cancelled: Arc::default(),
            },
        );
        self.start_ready();
    }

    /// 待っていた変更が索引に入った要求の、答えを作り始める。
    ///
    /// ほかの言語サーバーと一緒に使われるので、クラス名の外を尋ねたものには、索引を待たずに答える。外か
    /// どうかは文書を読むと分かるが、時間がかかりうるので、これも別のスレッドで確かめる。
    fn start_ready(&mut self) {
        for (ticket, request) in &mut self.requests {
            let has_index = request.needs <= self.applied;
            if request.revision.is_some() || request.needs_index && !has_index {
                continue;
            }
            request.revision = Some(self.revision);
            let ticket = *ticket;
            let query = request.query.clone();
            let cancelled = request.cancelled.clone();
            let snapshot = self.snapshot.clone();
            let client = self.client;
            let events = self.events.clone();
            let explainer = self.explainer.clone();
            self.responders.spawn(move || {
                let outcome = guarded(client.locale, || {
                    query.answer(&snapshot, client, has_index, &cancelled)
                });
                // 写しを先に手放し、メインループが索引を複製せずに書き換えられるようにする。
                drop(snapshot);
                // 取り消された要求なら、メインループが捨てる。
                let send = move |answer| {
                    events.send(Event::Answered { ticket, answer }).ok();
                };
                match outcome {
                    Ok(Outcome::Ready(answer)) => send(Ok(Some(answer))),
                    Ok(Outcome::Waits) => send(Ok(None)),
                    Err(error) => send(Err(error)),
                    // 用意に時間がかかりうるので、ここでは待たず、補完などを止めない。
                    Ok(Outcome::Asks(question, draft)) => {
                        explainer.ask(question, cancelled, move |found| {
                            let finish = || Some(draft.finish(found.as_ref()).into());
                            send(guarded(client.locale, finish));
                        });
                    }
                }
            });
        }
    }

    fn answered(&mut self, ticket: u64, answer: Result<Option<Answer>, ResponseError>) {
        // 取り消したか、内容が変わったもの。応え終えている。
        let Some(request) = self.requests.get_mut(&ticket) else {
            return;
        };
        let answer = answer.transpose();
        if answer.is_none() || request.revision != Some(self.revision) {
            // 索引を待つか、ほかのファイルが変わった。尋ねられた位置は変わらないので、作り直す。
            request.needs_index |= answer.is_none();
            request.revision = None;
            request.cancelled = Arc::default();
            return self.start_ready();
        }
        if let Some((request, answer)) = self.requests.remove(&ticket).zip(answer) {
            self.respond(request.id, answer.map(|Answer(result)| result));
        }
    }

    /// `snapshot` が変わった。作りかけの答えは、もう使えないので、やめさせる（[`Self::answered`] で作り直す）。
    fn snapshot_changed(&mut self) {
        self.revision += 1;
        let requests = self.requests.values();
        for request in requests.filter(|request| request.revision.is_some()) {
            request.cancelled.store(true, Ordering::Relaxed);
        }
    }

    /// `matches` に当たる要求をやめ、`code` で応える。
    fn abandon(&mut self, code: ErrorCode, message: &str, matches: impl Fn(&Pending) -> bool) {
        let abandoned: Vec<Pending> = self
            .requests
            .extract_if(.., |_, request| matches(request))
            .map(|(_, request)| request)
            .collect();
        for request in abandoned {
            request.cancelled.store(true, Ordering::Relaxed);
            self.respond(request.id, Err(error(code, message)));
        }
    }

    // 知らせ。

    fn notified(&mut self, sent: Notification, marked: &Marked) {
        let method = sent.method.clone();
        if let Err(error) = self.notification(sent, marked) {
            log::write(&format!("cannot read {method}: {error}"));
        }
    }

    /// `marked` は、`sent` と一緒に読んだもの。
    fn notification(&mut self, sent: Notification, marked: &Marked) -> serde_json::Result<()> {
        fn params<N: lsp_types::notification::Notification>(
            sent: Notification,
        ) -> serde_json::Result<N::Params> {
            serde_json::from_value(sent.params)
        }

        match sent.method.as_str() {
            Initialized::METHOD => {
                self.ask_to_watch();
            }
            Cancel::METHOD => {
                let id = match params::<Cancel>(sent)?.id {
                    NumberOrString::Number(id) => id.into(),
                    NumberOrString::String(id) => id.into(),
                };
                let message = localized!(self.client.locale, "Cancelled", "取り消された");
                self.abandon(ErrorCode::RequestCanceled, &message, |request| {
                    request.id == id
                });
            }
            DidOpenTextDocument::METHOD => {
                let document = params::<DidOpenTextDocument>(sent)?.text_document;
                let path = uri::opened(&document.uri, &document.language_id);
                let edit = |_: Option<&Text>| Some(Text::open(document.text, marked));
                self.edit(path, &document.uri, document.version, edit);
            }
            DidChangeTextDocument::METHOD => {
                let params = params::<DidChangeTextDocument>(sent)?;
                let encoding = self.client.encoding;
                let VersionedTextDocumentIdentifier { uri, version } = &params.text_document;
                self.edit(self.snapshot.path(uri), uri, *version, |before| {
                    let mut text = before?.clone();
                    encoding.apply(&mut text, &params.content_changes, marked);
                    Some(text)
                });
            }
            DidCloseTextDocument::METHOD => {
                let uri = params::<DidCloseTextDocument>(sent)?.text_document.uri;
                if let Some(path) = self.snapshot.path(&uri)
                    && Arc::make_mut(&mut self.snapshot.documents)
                        .remove(&path)
                        .is_some()
                {
                    self.content_changed(&path);
                    self.reload([], self.is_shared(&path).then_some(path));
                }
            }
            DidSaveTextDocument::METHOD => {
                let uri = params::<DidSaveTextDocument>(sent)?.text_document.uri;
                let path = uri::to_path(&uri).into_iter();
                self.files_changed(path.map(|path| (path, true)).collect());
            }
            DidChangeWatchedFiles::METHOD => {
                let changes = params::<DidChangeWatchedFiles>(sent)?.changes;
                let changes = changes.iter().filter_map(|change| {
                    let is_there = change.typ != FileChangeType::DELETED;
                    Some((uri::to_path(&change.uri)?, is_there))
                });
                self.files_changed(changes.collect());
            }
            DidChangeWorkspaceFolders::METHOD => {
                let event = params::<DidChangeWorkspaceFolders>(sent)?.event;
                self.change_folders(
                    &folders::paths(&event.removed),
                    &folders::paths(&event.added),
                );
            }
            _ => {}
        }
        Ok(())
    }

    /// 開いている文書 `path` の内容を、`edit` の返すものにする。`path` がなければ、扱わない文書。
    fn edit(
        &mut self,
        path: Option<PathBuf>,
        uri: &Uri,
        version: i32,
        edit: impl FnOnce(Option<&Text>) -> Option<Text>,
    ) {
        let Some(path) = path else {
            return;
        };
        let before = self.snapshot.documents.get(&path);
        let before = before.map(|document| &*document.text);
        let Some(text) = edit(before) else {
            return;
        };
        // Taso Code は、索引ができると全体を送り直してくる。答えを作っている要求を捨てない。
        // 文字列でなく [`Text`] で比べる。片側だけの文字の値は、文字列には表れない。
        if before == Some(&text) {
            if let Some(document) = Arc::make_mut(&mut self.snapshot.documents).get_mut(&path) {
                document.version = version;
            }
            return;
        }
        let Some(language) = Language::of(&path) else {
            return;
        };
        let document = Document {
            uri: uri.clone(),
            version,
            page: Arc::new(Page::new(text.as_str(), language)),
            text: Arc::new(text),
        };
        Arc::make_mut(&mut self.snapshot.documents).insert(path.clone(), document);
        self.content_changed(&path);
        // 大きなスタイルシートを読む間、ほかの要求を待たせない。
        self.reload(self.is_shared(&path).then_some(path), []);
    }

    /// ほかのファイルからも使われるもの。索引に入れる。
    fn is_shared(&self, path: &Path) -> bool {
        let index = &self.snapshot.index;
        is_indexed(path) && index.folders().shows(path) || index.imports(path)
    }

    /// 開いているファイルの内容が変わった。前の内容の位置を尋ねた要求には、もう答えられない。
    fn content_changed(&mut self, path: &Path) {
        self.snapshot_changed();
        let message = localized!(self.client.locale, "Content modified", "内容が変わった");
        self.abandon(ErrorCode::ContentModified, &message, |request| {
            request.query.path == path
        });
    }

    // ディスクの内容。

    fn start_indexing(&mut self) {
        let folders = self.snapshot.index.folders().clone();
        self.received += 1;
        self.reading = Some(self.received);
        let events = self.events.clone();
        self.background.spawn(move || {
            // 落ちても、開いている文書の中だけのことには答える。
            let index = catch_unwind(AssertUnwindSafe(|| load(folders))).unwrap_or_default();
            events.send(Event::Indexed(Box::new(index))).ok();
        });
    }

    fn indexed(&mut self, mut index: Index) {
        index.set_folders(self.snapshot.index.folders().clone());
        self.snapshot.index = Arc::new(index);
        self.snapshot_changed();
        // 読み込まれているだけのファイルは、索引ができるまで分からない。
        let documents = self.snapshot.documents.keys();
        let imported = documents.filter(|path| self.snapshot.index.imports(path));
        let imported: Vec<_> = imported.cloned().collect();
        self.finish_reading();
        self.reload(imported, []);
    }

    /// 索引に関わるファイルの変更を、知らせるように頼む。断られても、開いたファイルの変更は分かる。
    fn ask_to_watch(&self) {
        if !self.registers_watchers {
            return;
        }
        // 種類の 4 は、消えたことだけ。
        let watchers = json!([
            { "globPattern": "**/*.{css,scss,less}" },
            // Tailwind の設定は、ほかのファイルを読み込める。
            { "globPattern": "**/*.{js,cjs,mjs,ts,cts,mts,json}" },
            // 依存パッケージを入れ直した印。`package-lock.json` は、上に含まれる。
            { "globPattern": "**/{pnpm-lock.yaml,yarn.lock,bun.lock,bun.lockb,.modules.yaml,.yarn-state.yml}" },
            // ディレクトリごと消えると、中のファイルは知らされないことがある。
            { "globPattern": "**", "kind": 4 },
        ]);
        self.send(Request::new(
            WATCHING.to_owned().into(),
            RegisterCapability::METHOD.into(),
            json!({ "registrations": [{
                "id": WATCHING,
                "method": DidChangeWatchedFiles::METHOD,
                "registerOptions": { "watchers": watchers },
            }]}),
        ));
    }

    /// ディスクのファイルが変わった。組の片方は、消えたのでないか。
    ///
    /// `npm install` やブランチの切り替えでは、何万も届く。ディスクは見ず、1 つごとの手間も、索引の大きさに
    /// よらないようにする。
    fn files_changed(&mut self, changes: Vec<(PathBuf, bool)>) {
        let index = &self.snapshot.index;
        let has_missing = index.imported().has_missing;
        // 今の回で読んでいるものは、まだ索引にない。消えたのなら、読んだ後に消す。
        let is_reading = self.reading.is_some();
        let is_wanted = |path: &Path, is_there: bool| {
            // 知らない種類の名前は、ディレクトリかもしれない。
            let is_shown =
                (is_indexed(path) || Language::of(path).is_none()) && index.folders().shows(path);
            // `node_modules` に、読み込めなかったものができたかもしれない。
            let is_import = (has_missing && is_there || is_reading) && is_indexed(path);
            is_shown && (is_there || is_reading)
                || is_import
                || installed(path).is_some()
                || index.knows(path)
        };
        let wanted = changes
            .iter()
            .filter(|(path, is_there)| is_wanted(path, *is_there));
        let wanted: Vec<_> = wanted.map(|(path, _)| path.clone()).collect();

        let paths: HashSet<&Path> = changes.iter().map(|(path, _)| path.as_path()).collect();
        let directories: HashSet<&Path> = paths.iter().filter_map(|path| installed(path)).collect();
        let directories: Vec<_> = directories.into_iter().collect();
        if index.entries().next().is_some()
            && Arc::make_mut(&mut self.snapshot.index).expire(&paths, &directories)
        {
            let now = Instant::now();
            let first = self.disturbed.map_or(now, |(first, _)| first);
            self.disturbed = Some((first, now));
        }
        if self.is_extracting {
            let paths = changes.into_iter().map(|(path, _)| path);
            self.changed_meanwhile.extend(paths);
        }
        self.reload([], wanted);
    }

    /// 作業フォルダーを足し引きし、除いたものと加えたものの下を読み直す。
    fn change_folders(&mut self, removed: &[PathBuf], added: &[PathBuf]) {
        let folders = self.snapshot.index.folders().changed(removed, added);
        if folders == *self.snapshot.index.folders() {
            return;
        }
        Arc::make_mut(&mut self.snapshot.index).set_folders(folders);
        self.snapshot_changed();
        self.reload([], removed.iter().chain(added).cloned());
    }

    /// 開いている文書の編集 `edited` と、ディスクの変わった `stored` を、索引に入れる。
    fn reload(
        &mut self,
        edited: impl IntoIterator<Item = PathBuf>,
        stored: impl IntoIterator<Item = PathBuf>,
    ) {
        let (mut edited, mut stored) =
            (edited.into_iter().peekable(), stored.into_iter().peekable());
        if edited.peek().is_some() || stored.peek().is_some() {
            self.changes.edited.extend(edited);
            self.changes.stored.extend(stored);
            self.received += 1;
            self.start_reading();
        }
    }

    fn start_reading(&mut self) {
        if self.reading.is_some() || self.changes.is_empty() {
            return;
        }
        self.reading = Some(self.received);
        let changes = std::mem::take(&mut self.changes);
        let documents = self.snapshot.documents.iter();
        let opened = documents
            .filter(|(_, document)| matches!(document.page.language, Language::Style(_)))
            .map(|(path, document)| (path.clone(), document.page.clone()));
        let opened: Opened = opened.collect();
        let index = self.snapshot.index.clone();
        let events = self.events.clone();
        self.background.spawn(move || {
            // 落ちても、次の回と、待っている要求を止めない。
            let update = catch_unwind(AssertUnwindSafe(|| reload(&index, &changes, &opened)));
            // 写しを先に手放し、メインループが索引を複製せずに書き換えられるようにする。
            drop(index);
            events
                .send(Event::Reloaded(update.unwrap_or_default()))
                .ok();
        });
    }

    fn reloaded(&mut self, update: Update) {
        if update.apply(Arc::make_mut(&mut self.snapshot.index)) {
            self.snapshot_changed();
        }
        self.finish_reading();
    }

    fn finish_reading(&mut self) {
        if let Some(read) = self.reading.take() {
            self.applied = read;
        }
        self.start_reading();
        self.start_ready();
        self.start_extracting();
    }

    // Tailwind の抽出。

    /// 変更が途切れるのを待っている入口を、抽出し始めるまでの時間。待っていなければ `None`。
    fn wakes_in(&self) -> Option<Duration> {
        let (first, last) = self.disturbed.filter(|_| !self.is_extracting)?;
        let due = (last + QUIET).min(first + LONGEST);
        Some(due.saturating_duration_since(Instant::now()))
    }

    /// 待っている入口があれば、1 つを抽出し始める。
    fn start_extracting(&mut self) {
        let is_early = self.wakes_in().is_some_and(|rest| !rest.is_zero());
        if self.is_extracting || self.shut_down || is_early {
            return;
        }
        let documents = self.snapshot.documents.keys();
        let next = self
            .snapshot
            .index
            .next_entry(documents.map(PathBuf::as_path));
        let Some(entry) = next.map(Path::to_owned) else {
            self.disturbed = None;
            return;
        };
        // 抽出の間に届いた変更は、終わった後にもう 1 度抽出させる。
        Arc::make_mut(&mut self.snapshot.index).started(&entry);
        self.is_extracting = true;
        self.disturbed = None;
        let events = self.events.clone();
        let worker = self.worker.clone();
        self.extractor.spawn(move || {
            let extracted = catch_unwind(AssertUnwindSafe(|| extract(&worker, &entry)));
            let extracted = extracted.unwrap_or_else(|_| Extracted {
                result: Err(Failure::Broken("the extraction panicked".into())),
                files: vec![entry.clone()],
            });
            events.send(Event::Extracted { entry, extracted }).ok();
        });
    }

    fn extracted(&mut self, entry: &Path, Extracted { result, files }: Extracted) {
        let index = &self.snapshot.index;
        let result = result.and_then(|catalog| {
            let has_room = index.has_room(entry, &catalog);
            let cause = "the class lists of all entries together are too large";
            has_room
                .then_some(catalog)
                .ok_or_else(|| Failure::Broken(cause.into()))
        });
        let shown = entry.display();
        log::write(&match &result {
            Ok(catalog) => format!(
                "read {} classes of Tailwind CSS {} from {shown}",
                catalog.classes.len(),
                catalog.version
            ),
            Err(failure) => format!("cannot use {shown}: {failure}"),
        });
        self.is_extracting = false;
        let index = Arc::make_mut(&mut self.snapshot.index);
        index.extracted(entry, result.ok().map(Arc::new), files);
        let changed = std::mem::take(&mut self.changed_meanwhile);
        index.expire(&changed.iter().map(PathBuf::as_path).collect(), &[]);
        self.snapshot_changed();
        self.start_extracting();
    }
}

fn pool(name: &'static str, threads: usize) -> io::Result<ThreadPool> {
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(move |number| format!("{name} {number}"))
        .stack_size(STACK)
        .build()
        .map_err(io::Error::other)
}

/// `work` が落ちても、サーバーを続ける。落ちた場所は標準エラーに出る。
fn guarded<T>(locale: Locale, work: impl FnOnce() -> T) -> Result<T, ResponseError> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| {
        let message = localized!(
            locale,
            "The server crashed while preparing the answer",
            "答えを作る途中で落ちた"
        );
        error(ErrorCode::InternalError, &message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 読もうとすると落ちる入力。
    struct Panicking;

    impl io::Read for Panicking {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("わざと落とす");
        }
    }

    impl BufRead for Panicking {
        fn fill_buf(&mut self) -> io::Result<&[u8]> {
            panic!("わざと落とす");
        }

        fn consume(&mut self, _: usize) {}
    }

    #[test]
    fn a_panic_while_reading_disconnects() {
        let (events, incoming) = channel();
        read(&mut Panicking, &events);
        assert!(matches!(incoming.try_recv(), Ok(Event::Disconnected)));
        assert!(incoming.try_recv().is_err());
    }

    #[test]
    fn a_panic_becomes_an_error_and_the_thread_survives() {
        let (sender, results) = channel();
        let pool = pool("test", 1).unwrap();
        for panics in [true, false] {
            let sender = sender.clone();
            pool.spawn(move || {
                let result = guarded(Locale::default(), || {
                    assert!(!panics, "わざと落とす");
                    1
                });
                sender.send(result.map_err(|error| error.code)).unwrap();
            });
        }
        assert_eq!(
            results.recv().unwrap(),
            Err(ErrorCode::InternalError as i32)
        );
        assert_eq!(results.recv().unwrap(), Ok(1));
    }
}
