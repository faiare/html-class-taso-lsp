//! QuickJS で `js/` を動かす。
//!
//! JavaScript に渡すのは、ファイルの読み取り・種類・実際の場所と、記録、それに構文の変換だけ。
//! メモリとスタックには上限を付ける。それでも、設定は処理系ごと落としたり、いつまでも終わらなかったりできる
//! ので、`worker.rs` が子プロセスの中で動かす。

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::thread;

use rquickjs::context::EvalOptions;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{
    CatchResultExt, CaughtError, Context, Ctx, Exception, FromJs, Function, Module, Object,
    Promise, Runtime, Value,
};

use super::script;

/// JavaScript の使ってよいメモリ。実測は、大きなプラグインを入れても、プロセスの全体で 50 MB ほど。
const MEMORY: usize = 256 << 20;
/// JavaScript の使ってよいスタック。`rquickjs` は、16 MB を超える値を、黙って無制限にする。
const JS_STACK: usize = 16 << 20;
/// 動かすスレッドのスタック。上限に達してからの、処理系と Rust の分を足す。
const STACK: usize = 2 * JS_STACK;
/// 失敗の理由と、1 つの記録の長さ。
const MAX_TEXT: usize = 1000;
/// 1 度の抽出で残す記録の、バイト数の合計。
const MAX_LOGS: usize = 16 << 10;
/// 変わったら抽出し直すファイルの数。
const MAX_FILES: usize = 10_000;

/// `js/` の中の、互いに `taso:` を付けて読み込むもの。
const SCRIPTS: [(&str, &str); 5] = [
    ("taso:paths", include_str!("js/paths.js")),
    ("taso:node", include_str!("js/node.js")),
    ("taso:packages", include_str!("js/packages.js")),
    ("taso:modules", include_str!("js/modules.js")),
    ("taso:tailwind", include_str!("js/tailwind.js")),
];

type Files = Rc<RefCell<BTreeSet<PathBuf>>>;

/// `modules.js` の置いた関数。
fn hook<'js>(ctx: &Ctx<'js>, name: &str) -> rquickjs::Result<Function<'js>> {
    ctx.globals().get::<_, Object>("__taso")?.get(name)
}

fn own_script(name: &str) -> Option<&'static str> {
    let mut scripts = SCRIPTS.iter();
    scripts.find_map(|(own, source)| (*own == name).then_some(*source))
}

struct Find;

impl Resolver for Find {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if own_script(name).is_some() {
            return Ok(name.to_owned());
        }
        hook(ctx, "resolveImport")?.call((base, name))
    }
}

struct Load;

impl Loader for Load {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, Declared>> {
        if let Some(source) = own_script(name) {
            return Module::declare(ctx.clone(), name, source);
        }
        let source: String = hook(ctx, "moduleSource")?.call((name,))?;
        let module = Module::declare(ctx.clone(), name, source)?;
        hook(ctx, "describe")?.call::<_, ()>((module.meta()?, name))?;
        Ok(module)
    }
}

/// 入口 `path` での結果の JSON と、読んだファイル。いつまでも終わらないことがある。
pub fn run(path: &Path) -> Result<(String, Vec<PathBuf>), String> {
    let (written, files, real) = on_own_stack(path, |main| {
        let run: Function = main.get("default")?;
        finish(&run.call(())?)
    })?;
    let mut files: Vec<_> = files
        .iter()
        .map(|file| as_given(file, path, &real))
        .collect();
    files.push(path.to_owned());
    files.sort_unstable();
    files.dedup();
    Ok((written, files))
}

/// 入口 `path` の Tailwind を用意し、`names` に届くクラスの CSS を、1 つずつ `reply` に渡す。名前は JSON の文字列で、
/// 読めないものが届いたら終わる。
///
/// `reply` には、用意ができたときに、まず `None` を渡す。Tailwind のクラスでないものも `None`。
pub fn explain_all(
    path: &Path,
    names: Receiver<Vec<u8>>,
    mut reply: impl FnMut(Option<String>) + Send + 'static,
) -> Result<(), String> {
    let (failure, _, _) = on_own_stack(path, move |main| {
        let open: Function = main.get("open")?;
        let failure: Option<String> = finish(&open.call(())?)?;
        if failure.is_none() {
            let explain: Function = main.get("explainClass")?;
            reply(None);
            for name in names {
                let Ok(name) = serde_json::from_slice::<String>(&name) else {
                    break;
                };
                reply(explain.call((name,))?);
            }
        }
        Ok(failure)
    })?;
    failure.map_or(Ok(()), |cause| Err(clarify(&cause)))
}

/// 入口 `path` の `js/tailwind.js` で、`work` を動かした結果と、読んだファイルと、入口の実際の場所。
fn on_own_stack<T: Send + 'static>(
    path: &Path,
    work: impl FnOnce(&Object) -> rquickjs::Result<T> + Send + 'static,
) -> Result<(T, BTreeSet<PathBuf>, PathBuf), String> {
    let real = path.canonicalize().map_err(|error| error.to_string())?;
    let entry = to_script(&real).ok_or("the path is not valid Unicode")?;
    let run = thread::Builder::new()
        .name("tailwind".into())
        .stack_size(STACK)
        .spawn(move || run_here(&entry, work))
        .map_err(|error| error.to_string())?;
    let result = run.join();
    let (result, files) = result.map_err(|_| "the extraction panicked")??;
    Ok((result, files, real))
}

fn run_here<T>(
    entry: &str,
    work: impl FnOnce(&Object) -> rquickjs::Result<T>,
) -> Result<(T, BTreeSet<PathBuf>), String> {
    let files = Files::default();
    let runtime = Runtime::new().map_err(|error| error.to_string())?;
    runtime.set_max_stack_size(JS_STACK);
    runtime.set_memory_limit(MEMORY);
    runtime.set_loader(Find, Load);
    let context = Context::full(&runtime).map_err(|error| error.to_string())?;
    let result = context.with(|ctx| {
        import(&ctx, entry, &files)
            .and_then(|main| work(&main))
            .catch(&ctx)
            .map_err(|error| clarify(&explain(&error)))
    })?;
    Ok((result, files.take()))
}

/// `js/tailwind.js` の公開するもの。
fn import<'js>(ctx: &Ctx<'js>, entry: &str, files: &Files) -> rquickjs::Result<Object<'js>> {
    ctx.globals().set("__host", host(ctx, entry, files)?)?;
    finish(&Module::import(ctx, "taso:tailwind")?)
}

/// 約束が決まるまで、待っている仕事とタイマーを動かす。
fn finish<'js, T: FromJs<'js>>(promise: &Promise<'js>) -> rquickjs::Result<T> {
    let ctx = promise.ctx();
    loop {
        if let Some(result) = promise.result() {
            return result;
        }
        if let Err(error) = ctx.drain_jobs() {
            let thrown = error.into_value(ctx)?;
            return Err(ctx.throw(thrown));
        }
        if promise.result::<Value>().is_none() && !hook(ctx, "tick")?.call::<_, bool>(())? {
            return Err(Exception::throw_message(
                ctx,
                "the configuration waits for a promise that never settles",
            ));
        }
    }
}

fn explain(error: &CaughtError) -> String {
    match error {
        CaughtError::Exception(exception) => match exception.message() {
            Some(message) => message,
            None => exception.to_string(),
        },
        // メモリがなく、例外も作れなかった。
        CaughtError::Value(value) if value.is_null() => OUT_OF_MEMORY.to_owned(),
        error => error.to_string(),
    }
}

/// 処理系の文。
const OUT_OF_MEMORY: &str = "out of memory";

/// 処理系だけの言い方を直し、長すぎるものを切る。
pub fn clarify(cause: &str) -> String {
    if cause.contains(OUT_OF_MEMORY) {
        return too_much_memory(MEMORY as u64);
    }
    shorten(cause).into_owned()
}

/// `limit` バイトを超えたときの文。
pub fn too_much_memory(limit: u64) -> String {
    let limit = limit >> 20;
    format!("the configuration used more than {limit} MB of memory")
}

/// 初めの [`MAX_TEXT`] 文字。
fn shorten(text: &str) -> Cow<'_, str> {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]).into(),
        None => text.into(),
    }
}

/// `js/` の使う関数。
fn host<'js>(ctx: &Ctx<'js>, entry: &str, files: &Files) -> rquickjs::Result<Object<'js>> {
    let host = Object::new(ctx.clone())?;
    host.set("entry", entry)?;
    host.set("windows", cfg!(windows))?;
    let seen = files.clone();
    let own = entry.to_owned();
    let read = move |path: String| {
        let real = readable(&path, &own)?;
        let text = crate::project::read(&real)?;
        // リンクをたどって読んだ、`node_modules` の外のものも含める。
        if is_watched(&real) {
            let real = to_script(&real).unwrap_or(path);
            note(&seen, from_script(&real));
        }
        Some(text)
    };
    host.set("read", Function::new(ctx.clone(), read)?)?;
    let seen = files.clone();
    let watch = move |path: String| note(&seen, from_script(&path));
    host.set("watch", Function::new(ctx.clone(), watch)?)?;
    // 0: なし、1: ファイル、2: ディレクトリ
    let own = entry.to_owned();
    let stat = move |path: String| {
        let found = readable(&path, &own).and_then(|real| fs::metadata(real).ok());
        found.map_or(0, |found| 1 + i32::from(found.is_dir()))
    };
    host.set("stat", Function::new(ctx.clone(), stat)?)?;
    let own = entry.to_owned();
    let real = move |path: String| {
        let real = readable(&path, &own);
        real.and_then(|real| to_script(&real)).unwrap_or(path)
    };
    host.set("real", Function::new(ctx.clone(), real)?)?;
    let mut left = MAX_LOGS;
    let log = move |text: String| {
        let text = shorten(&text);
        if let Some(rest) = left.checked_sub(text.len()) {
            left = rest;
            // 相手が閉じていれば、書けなくてよい。
            writeln!(io::stderr(), "{text}").ok();
        }
    };
    host.set(
        "log",
        Function::new(ctx.clone(), rquickjs::function::MutFn::from(log))?,
    )?;
    host.set("strip", Function::new(ctx.clone(), strip)?)?;
    host.set("imports", Function::new(ctx.clone(), imports)?)?;
    host.set("evaluate", Function::new(ctx.clone(), evaluate)?)?;
    host.set("importNow", Function::new(ctx.clone(), import_now)?)?;
    Ok(host)
}

fn note(files: &Files, path: PathBuf) {
    let mut files = files.borrow_mut();
    if files.len() < MAX_FILES {
        files.insert(path);
    }
}

/// 装置と、ほかのプロセスの様子の置き場所。`/proc` からは、サーバーの環境変数が読める。
const SYSTEM: [&str; 3] = ["/dev", "/proc", "/sys"];

/// 入口 `entry` の設定に見せる `path` の、リンクをたどった先。ないものと、見せないものは `None`。
fn readable(path: &str, entry: &str) -> Option<PathBuf> {
    // 確かめるだけで、相手につながる。
    if cfg!(windows) && is_elsewhere(path, entry) {
        return None;
    }
    let real = fs::canonicalize(from_script(path)).ok()?;
    let is_refused = if cfg!(windows) {
        is_elsewhere(&to_script(&real)?, entry)
    } else {
        SYSTEM.iter().any(|top| real.starts_with(top))
    };
    (!is_refused).then_some(real)
}

/// Windows の `path` が、`entry` のあるのとは違う、ほかの機械の共有か、装置を指すか。
fn is_elsewhere(path: &str, entry: &str) -> bool {
    // `//機械/共有/…` の、機械と共有。`//./…` と `//?/…` は、装置か、書かれたままのパス。
    let share = |path: &str| {
        let path = path.replace('\\', "/").to_lowercase();
        let rest = path.strip_prefix("//")?;
        let mut parts = rest.splitn(3, '/').map(str::to_owned);
        Some((parts.next(), parts.next()))
    };
    let wanted = share(path);
    // `/??/` は、Windows の中での書き方。
    path.replace('\\', "/").starts_with("/??/") || wanted.is_some() && wanted != share(entry)
}

#[allow(clippy::needless_pass_by_value, reason = "rquickjs の引数の形")]
fn strip(ctx: Ctx, path: String, source: String) -> rquickjs::Result<String> {
    script::strip(&path, &source).map_err(|error| Exception::throw_syntax(&ctx, &error))
}

/// `import` と `export` が読み込むもの。どちらも使っていなければ `undefined`。
#[allow(clippy::needless_pass_by_value, reason = "rquickjs の引数の形")]
fn imports(ctx: Ctx, path: String, source: String) -> rquickjs::Result<Option<Vec<String>>> {
    script::imports(&path, &source).map_err(|error| Exception::throw_syntax(&ctx, &error))
}

/// ファイル `path` のものとして動かした値。
fn evaluate<'js>(ctx: Ctx<'js>, path: String, source: String) -> rquickjs::Result<Value<'js>> {
    let mut options = EvalOptions::default();
    options.strict = false;
    options.filename = Some(path);
    ctx.eval_with_options(source, options)
}

/// ESM のファイル `path` を、待たずに読み込む。
#[allow(clippy::needless_pass_by_value, reason = "rquickjs の引数の形")]
fn import_now<'js>(ctx: Ctx<'js>, path: String) -> rquickjs::Result<Value<'js>> {
    let quoted = serde_json::to_string(&path).unwrap_or_default();
    let source = format!("import * as all from {quoted}; export {{ all }};");
    let name = format!("taso:require/{path}");
    let (module, promise) = Module::declare(ctx.clone(), name, source)?.eval()?;
    match promise.result::<Value>() {
        Some(result) => result.and_then(|_| module.get("all")),
        None => Err(Exception::throw_message(
            &ctx,
            &format!("cannot require() {path}: it uses top-level await"),
        )),
    }
}

/// 変わったら抽出し直すファイルか。
fn is_watched(path: &Path) -> bool {
    !path.iter().any(|name| name == OsStr::new("node_modules"))
        || path.ends_with("node_modules/tailwindcss/package.json")
}

/// JavaScript の側のパス。区切りはいつも `/` で、Windows の `\\?\` は付けない。Unicode でなければ `None`。
fn to_script(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    Some(if cfg!(windows) {
        plain_windows(path)
    } else {
        path.to_owned()
    })
}

fn plain_windows(path: &str) -> String {
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    };
    path.replace('\\', "/")
}

fn from_script(path: &str) -> PathBuf {
    if cfg!(windows) {
        path.replace('/', r"\").into()
    } else {
        path.into()
    }
}

/// `file` を、入口が `real` でなく `given` と書かれたときの、同じ場所のパスにする。
///
/// 作業フォルダーがリンクの先にあると、相手の知らせるパスは、実際の場所のものと違う。
fn as_given(file: &Path, given: &Path, real: &Path) -> PathBuf {
    let real = to_script(real).map_or_else(|| real.to_owned(), |real| from_script(&real));
    let parts = given.iter().rev().zip(real.iter().rev());
    // 終わりの同じ部分を除いた残りが、リンクと、その先。
    let same = parts.take_while(|(given, real)| given == real).count();
    let mut above = given.ancestors().zip(real.ancestors());
    match above.nth(same) {
        // 入口のファイルそのものがリンクなら、隣のファイルは、リンクの先の隣にある。
        Some((given, real)) if same > 0 => match file.strip_prefix(real) {
            Ok(inner) => given.join(inner),
            Err(_) => file.to_owned(),
        },
        _ => file.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 設定だけを動かす、偽の Tailwind。
    fn project(name: &str, config: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("taso-tailwind-{}-{name}", std::process::id()));
        let home = root.join("node_modules/tailwindcss");
        fs::create_dir_all(home.join("lib/lib")).unwrap();
        let package = r#"{ "name": "tailwindcss", "version": "3.0.0" }"#;
        fs::write(home.join("package.json"), package).unwrap();
        fs::write(home.join("resolveConfig.js"), "module.exports = x => x").unwrap();
        let context =
            "exports.createContext = () => ({ getClassList: () => ['a'], getVariants: () => [] })";
        fs::write(home.join("lib/lib/setupContextUtils.js"), context).unwrap();
        let extension = if config.starts_with("//ts") {
            "ts"
        } else {
            "js"
        };
        let entry = root.join(format!("tailwind.config.{extension}"));
        fs::write(&entry, config).unwrap();
        entry
    }

    /// 設定 `config` での失敗の理由。動けば空。
    fn run_config(name: &str, config: &str) -> String {
        let entry = project(name, config);
        let result = run(&entry);
        fs::remove_dir_all(entry.parent().unwrap()).unwrap();
        match result {
            Ok((written, _)) if written.contains("\"failure\"") => clarify(&written),
            Ok(_) => String::new(),
            Err(cause) => cause,
        }
    }

    #[test]
    fn unsettled_promises_are_reported_at_once() {
        let cause = run_config("unsettled", "await new Promise(() => {});");
        assert!(cause.contains("never settles"), "{cause}");
    }

    #[test]
    fn memory_and_recursion_are_limited() {
        let deep = |open: &str, middle: &str, close: &str| {
            let (open, close) = (open.repeat(100_000), close.repeat(100_000));
            format!("module.exports = {open}{middle}{close};")
        };
        for (at, (config, part)) in [
            (
                "const all = []; for (;;) all.push(new Array(1e6).fill(0));".to_owned(),
                "MB of memory",
            ),
            (
                "let text = 'a'; for (;;) text += text + 'b';".to_owned(),
                "",
            ),
            ("new Uint8Array(1e10);".to_owned(), "RangeError"),
            ("const down = () => down() + 1; down();".to_owned(), "stack"),
            (
                "let a = []; for (let i = 0; i < 1e5; i++) a = [a]; JSON.stringify(a);".to_owned(),
                "stack",
            ),
            (deep("[", "", "]"), "stack"),
            (deep("(", "1", ")"), "stack"),
        ]
        .into_iter()
        .enumerate()
        {
            let cause = run_config(&format!("limited-{at}"), &config);
            let head: String = config.chars().take(60).collect();
            assert!(!cause.is_empty() && cause.contains(part), "{head}: {cause}");
        }
    }

    #[test]
    fn deep_typescript_does_not_overflow_the_stack() {
        for (at, (open, middle, close)) in [
            ("[", "", "]"),
            ("(", "1", ")"),
            ("{a:", "1", "}"),
            ("!", "1", ""),
            ("a=>", "1", ""),
            ("1+", "1", ""),
            ("`${", "1", "}`"),
            ("(()=>{", "", "})"),
            ("<A>", "1", ""),
        ]
        .into_iter()
        .enumerate()
        {
            let (open, close) = (open.repeat(20_000), close.repeat(20_000));
            let config = format!("//ts\nexport default {open}{middle}{close};");
            // 動いても、失敗してもよい。落ちなければ、ここに戻る。
            run_config(&format!("deep-{at}"), &config);
        }
        // 閉じないものが、いちばん多くのスタックを使う。
        let config = format!("//ts\ntype T={}", "[".repeat(100_000));
        assert!(!run_config("deep-type", &config).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn system_files_are_not_read() {
        let config = "const fs = require('fs');
            const paths = ['/dev/null', '/dev', '/proc/self/environ', '/sys', __dirname + '/link'];
            const seen = paths.filter(path => fs.existsSync(path) || fs.statSync(path, { throwIfNoEntry: false }));
            throw new Error('seen: ' + JSON.stringify(seen));";
        let entry = project("system", config);
        std::os::unix::fs::symlink("/dev", entry.with_file_name("link")).unwrap();
        let (written, _) = run(&entry).unwrap();
        fs::remove_dir_all(entry.parent().unwrap()).unwrap();
        assert!(written.contains("seen: []"), "{written}");
    }

    #[test]
    fn other_machines_are_not_asked_on_windows() {
        let local = "C:/a/tailwind.config.js";
        let shared = "//Server/Share/a/tailwind.config.js";
        for (path, entry, expected) in [
            ("C:/b.js", local, false),
            ("/b.js", local, false),
            ("//server/share/b.js", local, true),
            (r"\\server\share\b.js", local, true),
            (r"/\server/share", local, true),
            ("//./pipe/x", local, true),
            ("//?/UNC/server/share", local, true),
            ("/??/UNC/server/share", local, true),
            ("//server/share/b.js", shared, false),
            ("//server/other/b.js", shared, true),
            ("//other/share/b.js", shared, true),
        ] {
            assert_eq!(is_elsewhere(path, entry), expected, "{path} {entry}");
        }
    }

    #[test]
    fn windows_paths_are_plain() {
        for (path, plain) in [
            (r"\\?\C:\a b\c.js", "C:/a b/c.js"),
            (r"\\?\UNC\server\share\c.js", "//server/share/c.js"),
            (r"C:\a\c.js", "C:/a/c.js"),
        ] {
            assert_eq!(plain_windows(path), plain);
        }
    }

    #[test]
    fn files_are_shown_where_the_entry_was_given() {
        for (file, given, real, shown) in [
            ("/r/p/a.js", "/l/p/t.js", "/r/p/t.js", "/l/p/a.js"),
            ("/r/p/a.js", "/l/t.js", "/r/p/t.js", "/l/a.js"),
            ("/other/a.js", "/l/p/t.js", "/r/p/t.js", "/other/a.js"),
            ("/r/a.js", "/l/one.js", "/r/two.js", "/r/a.js"),
            ("/r/a.js", "/r/t.js", "/r/t.js", "/r/a.js"),
        ] {
            let shown_at = as_given(Path::new(file), Path::new(given), Path::new(real));
            assert_eq!(shown_at, Path::new(shown), "{file} {given}");
        }
    }

    #[test]
    fn long_texts_are_shortened() {
        assert_eq!(shorten("あい"), "あい");
        let long = "あ".repeat(MAX_TEXT + 1);
        assert_eq!(shorten(&long).chars().count(), MAX_TEXT + 1);
        assert!(shorten(&long).ends_with('…'));
    }
}
