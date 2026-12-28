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
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use lsp_server::{ErrorCode, Message, Notification, Request, RequestId, Response, ResponseError};
use lsp_types::notification::{
    Cancel, DidChangeTextDocument, DidChangeWatchedFiles, DidChangeWorkspaceFolders,
    DidCloseTextDocument, DidOpenTextDocument, Exit, Initialized, Notification as _,
};
use lsp_types::request::{Initialize, RegisterCapability, Request as _, Shutdown};
use lsp_types::{NumberOrString, Uri, VersionedTextDocumentIdentifier};
use rayon::{ThreadPool, ThreadPoolBuilder};
use serde_json::{Value, json};
use taso_lsp_base::text::Text;
use taso_lsp_base::transport::{self, Incoming, Marked, Outgoing};

use crate::index::{Entry, Index, Summary};
use crate::language::Language;
use crate::locale::{Locale, localized};
use crate::page::Page;
use crate::project::{is_indexed, load, reload, summarize};
use crate::tailwind::{self, Catalog, Failure};
use query::{Answer, Asked, Client, Document, Query, Snapshot, error};

/// 入れ子の深いファイルでも足りるように、広めに取る。
const STACK: usize = 8 << 20;

/// 操作への応答に使うスレッドの数。ホバーと定義を同時に尋ねられても待たせない。
const RESPONDERS: usize = 2;

/// ファイルの変更を知らせてもらう登録の印。登録の要求の番号にも使う。
const WATCHING: &str = "html-class-taso-lsp/watching";

/// メインループが受け取るもの。
enum Event {
    Message(Incoming),
    /// 標準入力が閉じた。
    Disconnected,
    Indexed(Box<Index>),
    Reloaded(Vec<(PathBuf, Option<Summary>)>),
    /// Tailwind の入口の抽出が終わった。
    Extracted {
        entry: PathBuf,
        result: Result<Catalog, Failure>,
    },
    Answered {
        ticket: u64,
        answer: Result<Answer, ResponseError>,
    },
}

/// 標準入出力で、終わるまで話す。
///
/// # Errors
///
/// スレッドを作れないとき。
pub fn run() -> io::Result<ExitCode> {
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
                eprintln!("skipped an unreadable message: {error}");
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
    let result = capabilities::initialize_result(server.client, server.has_folders);
    server.respond(id, Ok(result.to_string()));
    server.start_indexing();
    loop {
        let Ok(event) = incoming.recv() else {
            return Ok(ExitCode::FAILURE);
        };
        if let Some(code) = server.handle(event) {
            return Ok(code);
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
    /// 次の回で読み直すパス。
    changed: Vec<PathBuf>,

    /// 知らせてほしいファイルの登録を、相手が受け付けるか。
    registers_watchers: bool,
    /// 抽出している入口。
    extracting: Option<PathBuf>,
    /// 作業フォルダーを、相手が扱うか。
    has_folders: bool,
    shut_down: bool,
}

impl Server {
    fn new(params: &Value, events: Sender<Event>, outgoing: Sender<Outgoing>) -> io::Result<Self> {
        let capabilities = &params["capabilities"];
        let workspace = &capabilities["workspace"];
        let folders = folders::initial(params);
        Ok(Self {
            client: Client::new(params),
            events,
            outgoing,
            responders: pool("responder", RESPONDERS)?,
            // 0 は、CPU の数だけ。
            background: pool("background", 0)?,
            extractor: pool("extractor", 1)?,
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
            changed: Vec::new(),
            registers_watchers: workspace["didChangeWatchedFiles"]["dynamicRegistration"] == true,
            extracting: None,
            has_folders: workspace["workspaceFolders"] == true,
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
            Event::Reloaded(files) => self.reloaded(files),
            Event::Extracted { entry, result } => self.extracted(&entry, result),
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
            _ => query::read(method, request.params, &self.snapshot, self.client.encoding)
                .unwrap_or_else(|| {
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
                cancelled: Arc::default(),
            },
        );
        self.start_ready();
    }

    /// 待っていた変更が索引に入った要求の、答えを作り始める。
    fn start_ready(&mut self) {
        for (ticket, request) in &mut self.requests {
            if request.revision.is_some() || request.needs > self.applied {
                continue;
            }
            request.revision = Some(self.revision);
            let ticket = *ticket;
            let query = request.query.clone();
            let cancelled = request.cancelled.clone();
            let snapshot = self.snapshot.clone();
            let client = self.client;
            let events = self.events.clone();
            self.responders.spawn(move || {
                let answer = guarded(client.locale, || {
                    query.answer(&snapshot, client, &cancelled)
                });
                // 写しを先に手放し、メインループが索引を複製せずに書き換えられるようにする。
                drop(snapshot);
                // 取り消された要求なら、メインループが捨てる。
                events.send(Event::Answered { ticket, answer }).ok();
            });
        }
    }

    fn answered(&mut self, ticket: u64, answer: Result<Answer, ResponseError>) {
        // 取り消したか、内容が変わったもの。応え終えている。
        let Some(request) = self.requests.get_mut(&ticket) else {
            return;
        };
        if request.revision != Some(self.revision) {
            // ほかのファイルが変わった。尋ねられた位置は変わらないので、作り直す。
            request.revision = None;
            request.cancelled = Arc::default();
            return self.start_ready();
        }
        if let Some(request) = self.requests.remove(&ticket) {
            let answer = answer.map(|Answer(result)| result);
            self.respond(request.id, answer);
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
            eprintln!("cannot read {method}: {error}");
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
                    self.reload([path]);
                }
            }
            DidChangeWatchedFiles::METHOD => {
                let changes = params::<DidChangeWatchedFiles>(sent)?.changes;
                let paths = changes
                    .iter()
                    .filter_map(|change| uri::to_path(&change.uri));
                self.files_changed(paths.collect());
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
        let before = before.map(|document| &document.text);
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
        let page = Page::new(text.as_str(), language);
        // 答えを作っている間は、書き換えるときに索引が複製される。要らないときは触れない。
        if is_shared(&self.snapshot, &path)
            && let Some(summary) = summarize(&path, &page.source)
        {
            Arc::make_mut(&mut self.snapshot.index).apply([(path.clone(), Some(summary))]);
        }
        let document = Document {
            uri: uri.clone(),
            version,
            text,
            page: Arc::new(page),
        };
        Arc::make_mut(&mut self.snapshot.documents).insert(path.clone(), document);
        self.content_changed(&path);
        self.start_extracting();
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
            let index = Box::new(load(folders));
            events.send(Event::Indexed(index)).ok();
        });
    }

    fn indexed(&mut self, mut index: Index) {
        index.set_folders(self.snapshot.index.folders().clone());
        // 開いている文書は、ディスクより優先する。
        let documents = self.snapshot.documents.iter();
        let opened = documents.filter(|(path, _)| is_shared(&self.snapshot, path));
        let opened = opened.filter_map(|(path, document)| {
            Some((path.clone(), Some(summarize(path, &document.page.source)?)))
        });
        index.apply(opened.collect::<Vec<_>>());
        self.snapshot.index = Arc::new(index);
        self.finish_reading();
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

    /// ディスクのファイルが変わった。
    fn files_changed(&mut self, paths: Vec<PathBuf>) {
        let index = &self.snapshot.index;
        let is_known = |changed: &Path| {
            // 消えたディレクトリの下のものも含む。
            let mut files = index.files();
            files.any(|(path, _)| path.starts_with(changed))
        };
        let wanted = paths.iter().filter(|path| {
            let is_new = is_indexed(path) || path.is_dir();
            is_new && index.folders().shows(path) || is_known(path)
        });
        let wanted: Vec<_> = wanted.cloned().collect();
        self.expire(&paths);
        self.reload(wanted);
    }

    /// 作業フォルダーを足し引きし、除いたものと加えたものの下を読み直す。
    fn change_folders(&mut self, removed: &[PathBuf], added: &[PathBuf]) {
        let folders = self.snapshot.index.folders().changed(removed, added);
        if folders == *self.snapshot.index.folders() {
            return;
        }
        Arc::make_mut(&mut self.snapshot.index).set_folders(folders);
        self.snapshot_changed();
        self.reload(removed.iter().chain(added).cloned());
    }

    /// `paths` をディスクから読み直す。
    fn reload(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let before = self.changed.len();
        self.changed.extend(paths);
        if self.changed.len() > before {
            self.received += 1;
            self.start_reading();
        }
    }

    fn start_reading(&mut self) {
        if self.reading.is_some() || self.changed.is_empty() {
            return;
        }
        self.reading = Some(self.received);
        let changed: HashSet<PathBuf> = self.changed.drain(..).collect();
        let index = self.snapshot.index.clone();
        let events = self.events.clone();
        self.background.spawn(move || {
            let files = reload(&index, &changed);
            // 写しを先に手放し、メインループが索引を複製せずに書き換えられるようにする。
            drop(index);
            events.send(Event::Reloaded(files)).ok();
        });
    }

    fn reloaded(&mut self, mut files: Vec<(PathBuf, Option<Summary>)>) {
        // 開いている文書は、ディスクより優先する。
        files.retain(|(path, _)| {
            let is_open = self.snapshot.documents.contains_key(path);
            !is_open || !is_shared(&self.snapshot, path)
        });
        Arc::make_mut(&mut self.snapshot.index).apply(files);
        self.finish_reading();
    }

    fn finish_reading(&mut self) {
        self.snapshot_changed();
        if let Some(read) = self.reading.take() {
            self.applied = read;
        }
        self.start_reading();
        self.start_ready();
        self.start_extracting();
    }

    // Tailwind の抽出。

    /// 変わった `paths` を使う入口を、抽出し直す。
    fn expire(&mut self, paths: &[PathBuf]) {
        let paths: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let is_outdated = |path: &Path, entry: &Entry| {
            let files = entry.catalog.iter().flat_map(|catalog| &catalog.files);
            // 失敗した入口は、何を直せばよいか分からないので、いつでも試し直す。
            entry.catalog.is_none()
                || paths.contains(path)
                || files.map(PathBuf::as_path).any(|file| paths.contains(file))
        };
        let index = &self.snapshot.index;
        if index
            .entries()
            .any(|(path, entry)| is_outdated(path, entry))
        {
            Arc::make_mut(&mut self.snapshot.index).expire(is_outdated);
            self.start_extracting();
        }
    }

    /// 待っている入口があれば、1 つを抽出し始める。
    fn start_extracting(&mut self) {
        if self.extracting.is_some() || self.shut_down {
            return;
        }
        let mut entries = self.snapshot.index.entries();
        let Some((entry, _)) = entries.find(|(_, entry)| entry.is_pending) else {
            return;
        };
        let entry = entry.to_owned();
        drop(entries);
        // 抽出の間に届いた変更は、終わった後にもう 1 度抽出させる。
        Arc::make_mut(&mut self.snapshot.index).started(&entry);
        self.extracting = Some(entry.clone());
        let events = self.events.clone();
        self.extractor.spawn(move || {
            let result = tailwind::extract(&entry);
            events.send(Event::Extracted { entry, result }).ok();
        });
    }

    fn extracted(&mut self, entry: &Path, result: Result<Catalog, Failure>) {
        let shown = entry.display();
        match &result {
            Ok(catalog) => eprintln!(
                "read {} classes of Tailwind CSS {} from {shown}",
                catalog.classes.len(),
                catalog.version
            ),
            Err(failure) => eprintln!("cannot use {shown}: {failure}"),
        }
        self.extracting = None;
        let index = Arc::make_mut(&mut self.snapshot.index);
        index.extracted(entry, result.ok().map(Arc::new));
        self.snapshot_changed();
        self.start_extracting();
    }
}

/// ほかのファイルからも使われるもの。索引に入れる。
fn is_shared(snapshot: &Snapshot, path: &Path) -> bool {
    is_indexed(path) && snapshot.index.folders().shows(path)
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
