//! QuickJS で `boot.js` を動かす。
//!
//! JavaScript に渡すのは、ファイルの読み取り・種類・実際の場所と、記録だけ。

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::{CatchResultExt, Context, Ctx, Function, Module, Promise, Runtime};

use super::typescript;

/// 1 度の抽出にかけてよい時間。
const TIME: Duration = Duration::from_secs(20);
/// JavaScript の使ってよいメモリ。
const MEMORY: usize = 512 << 20;
/// JavaScript の使ってよいスタックと、動かすスレッドのスタック。
const JS_STACK: usize = 48 << 20;
const STACK: usize = 64 << 20;
/// 記録に残す、失敗の理由の長さ。
const MAX_CAUSE: usize = 1000;

struct Find;

impl Resolver for Find {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        let resolve: Function = ctx.globals().get("__resolve")?;
        resolve.call((base, name))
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
        let source: Function = ctx.globals().get("__source")?;
        let source: String = source.call((name,))?;
        let module = Module::declare(ctx.clone(), name, source)?;
        module.meta()?.set("url", format!("file://{name}"))?;
        Ok(module)
    }
}

/// 入口 `path` での結果の JSON と、読んだファイル。
pub fn run(path: &Path) -> Result<(String, Vec<PathBuf>), String> {
    let entry = path.canonicalize().map_err(|error| error.to_string())?;
    let entry = entry.to_str().ok_or("the path is not UTF-8")?.to_owned();
    let run = thread::Builder::new()
        .name("tailwind".into())
        .stack_size(STACK)
        .spawn(move || run_here(&entry))
        .map_err(|error: io::Error| error.to_string())?;
    let (written, mut files) = run.join().map_err(|_| "the extraction panicked")??;
    files.push(path.to_owned());
    files.sort_unstable();
    files.dedup();
    Ok((written, files))
}

fn run_here(entry: &str) -> Result<(String, Vec<PathBuf>), String> {
    let files = Rc::new(RefCell::new(BTreeSet::new()));
    let runtime = Runtime::new().map_err(|error| error.to_string())?;
    runtime.set_max_stack_size(JS_STACK);
    runtime.set_memory_limit(MEMORY);
    let end = Instant::now() + TIME;
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() > end)));
    runtime.set_loader(Find, Load);
    let context = Context::full(&runtime).map_err(|error| error.to_string())?;
    let written = context.with(|ctx| {
        provide(&ctx, entry, &files)
            .catch(&ctx)
            .map_err(|error| error.to_string())?;
        ctx.eval::<Promise, _>(include_str!("boot.js"))
            .catch(&ctx)
            .and_then(|promise| promise.finish::<String>().catch(&ctx))
            .map_err(|error| error.to_string())
    });
    let written = written.map_err(|cause| {
        if Instant::now() > end {
            return format!("took longer than {} seconds", TIME.as_secs());
        }
        cause.chars().take(MAX_CAUSE).collect()
    })?;
    let files = files.take().into_iter().collect();
    Ok((written, files))
}

/// `boot.js` の使う関数を置く。
fn provide(ctx: &Ctx, entry: &str, files: &Rc<RefCell<BTreeSet<PathBuf>>>) -> rquickjs::Result<()> {
    let globals = ctx.globals();
    let files = files.clone();
    let read = move |path: String| {
        let text = crate::project::read(Path::new(&path))?;
        if is_watched(Path::new(&path)) {
            files.borrow_mut().insert(path.into());
        }
        Some(text)
    };
    // 0: なし、1: ファイル、2: ディレクトリ
    let stat = |path: String| fs::metadata(path).map_or(0, |found| 1 + i32::from(found.is_dir()));
    let real = |path: String| match fs::canonicalize(&path) {
        Ok(real) => real.to_string_lossy().into_owned(),
        Err(_) => path,
    };
    globals.set("__read", Function::new(ctx.clone(), read)?)?;
    globals.set("__stat", Function::new(ctx.clone(), stat)?)?;
    globals.set("__real", Function::new(ctx.clone(), real)?)?;
    globals.set(
        "__log",
        Function::new(ctx.clone(), |text: String| eprintln!("tailwind: {text}"))?,
    )?;
    globals.set(
        "__strip",
        Function::new(ctx.clone(), |path: String, source: String| {
            typescript::strip(&path, &source)
        })?,
    )?;
    globals.set(
        "__isesm",
        Function::new(ctx.clone(), |path: String, source: String| {
            typescript::is_module(&path, &source)
        })?,
    )?;
    globals.set("__entry", entry)
}

/// 変わったら抽出し直すファイルか。
fn is_watched(path: &Path) -> bool {
    !path.iter().any(|name| name == OsStr::new("node_modules"))
        || path.ends_with("node_modules/tailwindcss/package.json")
}
