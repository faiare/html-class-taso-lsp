//! 作業フォルダーのスタイルシートと Tailwind の入口と、そこから読み込まれるファイルを集めて、索引に入れる。

mod imports;
mod mentions;

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Read as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use rayon::Scope;
use rayon::prelude::*;

use crate::folders::{Folders, is_skipped};
use crate::index::{Imported, Index, Summary};
use crate::language::{Language, Syntax};
use crate::log;
use crate::page::Page;
use crate::styles::{self, Sheet};
use crate::tailwind::{self, Catalog, Failure, Worker};
use imports::targets;

/// 読むファイルの大きさの上限。
const MAX_SIZE: u64 = 16 << 20;

/// 依存パッケージを入れ終えると変わるファイル。`node_modules` の中に書くものと、その隣に書くもの。
const INSTALLED_INSIDE: [&str; 3] = [".package-lock.json", ".modules.yaml", ".yarn-state.yml"];
const INSTALLED_BESIDE: [&str; 6] = [
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
];

/// 開いているスタイルシート。
pub type Opened = HashMap<PathBuf, Arc<Page>>;

/// 読み直すもの。
#[derive(Clone, Debug, Default)]
pub struct Changes {
    /// 開いている文書の、編集した内容。
    pub edited: HashSet<PathBuf>,
    /// ディスクの内容。ディレクトリなら、その下のすべて。
    pub stored: HashSet<PathBuf>,
}

impl Changes {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.edited.is_empty() && self.stored.is_empty()
    }
}

/// 読み直した結果。
#[derive(Clone, Debug, Default)]
pub struct Update {
    /// もうないものは `None`。
    pub files: Vec<(PathBuf, Option<Arc<Summary>>)>,
    /// 変わりうるときだけ。
    pub imported: Option<Imported>,
}

impl Update {
    /// `index` に入れる。変わったかもしれなければ真。
    pub fn apply(self, index: &mut Index) -> bool {
        index.apply(self.files, self.imported)
    }
}

/// 索引に入れるファイルか。開いているだけのファイルは、ここに当たらなくても答える。
#[must_use]
pub fn is_indexed(path: &Path) -> bool {
    syntax(path).is_some() || tailwind::is_config(path)
}

fn syntax(path: &Path) -> Option<Syntax> {
    match Language::of(path) {
        Some(Language::Style(syntax)) => Some(syntax),
        _ => None,
    }
}

/// `path` が依存パッケージを入れ直した印なら、その `node_modules` のあるディレクトリ。
#[must_use]
pub fn installed(path: &Path) -> Option<&Path> {
    let name = path.file_name().and_then(OsStr::to_str)?;
    let directory = path.parent()?;
    if INSTALLED_INSIDE.contains(&name) {
        directory.parent()
    } else {
        INSTALLED_BESIDE.contains(&name).then_some(directory)
    }
}

/// ファイルの内容。読めないか、[`MAX_SIZE`] を超えるなら `None`。UTF-8 でない所は、置き換え文字にする。
#[must_use]
pub fn read(path: &Path) -> Option<String> {
    read_within(path, MAX_SIZE)
}

/// [`read`] と同じで、上限は `limit` バイト。
fn read_within(path: &Path, limit: u64) -> Option<String> {
    // 装置には、開くだけで何かが起こるものがある。
    if !path.is_file() {
        return None;
    }
    let mut source = Vec::new();
    // 読む間に増えても、上限までしか読まない。
    let mut file = open(path)?.take(limit + 1);
    file.read_to_end(&mut source).ok()?;
    if source.len() as u64 > limit {
        return None;
    }
    Some(match String::from_utf8(source) {
        Ok(source) => source,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

/// 普通のファイルなら開く。
///
/// 名前付きパイプは、開くだけで、書く相手が現れるまで返らない。確かめてから開くまでに替わっても待たない。
fn open(path: &Path) -> Option<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = if cfg!(target_os = "linux") {
            0o4000
        } else {
            0x4
        };
        options.custom_flags(O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}

/// スタイルシートの要約。読み取りが落ちたものは空。
fn sheet(source: &str, syntax: Syntax) -> Sheet {
    guarded(|| styles::read(source, syntax))
}

/// 開いている文書の要約。補完などと同じものを使い、読み直さない。
fn page_sheet(page: &Page) -> Arc<Sheet> {
    guarded(|| page.sheet())
}

/// 1 つのファイルのために、ほかを巻き込まない。落ちた場所は標準エラーに出る。
fn guarded<T: Default>(read: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(read)).unwrap_or_default()
}

/// `sheet` の読み込むものだけ。
fn only_imports(sheet: &Sheet) -> Sheet {
    Sheet {
        imports: sheet.imports.clone(),
        ..Sheet::default()
    }
}

/// ディスクのファイルの要約。読めないものと、索引に入れないものは `None`。
fn stored(path: &Path) -> Option<Summary> {
    let sheet = match syntax(path) {
        Some(syntax) => sheet(&read(path)?, syntax).into(),
        None if tailwind::is_config(path) && path.is_file() => Arc::default(),
        None => return None,
    };
    let stored = None;
    Some(Summary { sheet, stored })
}

/// 作業フォルダーの索引を作る。
#[must_use]
pub fn load(folders: Folders) -> Index {
    let changes = Changes {
        stored: folders.iter().map(Path::to_owned).collect(),
        ..Changes::default()
    };
    let mut index = Index::new(folders);
    let update = reload(&index, &changes, &Opened::new());
    update.apply(&mut index);
    index
}

/// `changes` を読み直した結果。開いている文書は、ディスクの内容より `opened` を優先する。
#[must_use]
pub fn reload(index: &Index, changes: &Changes, opened: &Opened) -> Update {
    let folders = index.folders();
    let mut found = Vec::new();
    for path in &changes.stored {
        let inner = folders.iter().filter(|folder| folder.starts_with(path));
        for folder in inner {
            found.append(&mut find_below(folder));
        }
        if !folders.shows(path) {
            continue;
        }
        match fs::symlink_metadata(path) {
            Ok(file) if file.is_dir() && !path.file_name().is_some_and(is_skipped) => {
                found.append(&mut find_below(path));
            }
            Ok(file) if file.is_file() && is_indexed(path) => found.push(path.clone()),
            _ => {}
        }
    }
    let is_stored = |path: &Path| path.ancestors().any(|above| changes.stored.contains(above));
    // 保存していない文書は、ディスクになくてもよい。
    let edited = opened
        .keys()
        .filter(|path| folders.shows(path) && (changes.edited.contains(*path) || is_stored(path)));
    found.extend(edited.cloned());
    found.sort_unstable();
    found.dedup();

    let read = found.into_par_iter().filter_map(|path| {
        let page = opened.get(&path).filter(|_| syntax(&path).is_some());
        let summary = match page {
            None => stored(&path)?,
            Some(page) => Summary {
                sheet: page_sheet(page),
                stored: Some(if is_stored(&path) {
                    let summary = stored(&path);
                    summary.map_or_else(Sheet::default, |summary| only_imports(&summary.sheet))
                } else {
                    let known = index.file(&path).map(Summary::stored);
                    known.map_or_else(Sheet::default, only_imports)
                }),
            },
        };
        Some((path, Some(Arc::new(summary))))
    });
    let mut files: Vec<(PathBuf, Option<Arc<Summary>>)> = read.collect();
    let known: HashSet<&Path> = files.iter().map(|(path, _)| path.as_path()).collect();
    let gone = changes.stored.iter();
    let gone = gone.flat_map(|path| index.files_below(path));
    let gone = gone.filter(|path| !known.contains(path));
    let gone: HashSet<PathBuf> = gone.map(Path::to_owned).collect();
    files.extend(gone.into_iter().map(|path| (path, None)));

    let imported = is_import_affected(index, changes, &files).then(|| {
        let mut index = index.clone();
        index.apply(files.iter().cloned(), None);
        imports::follow(&index, changes, opened)
    });
    Update { files, imported }
}

/// 読み込まれるファイルが、変わりうるか。
fn is_import_affected(
    index: &Index,
    changes: &Changes,
    files: &[(PathBuf, Option<Arc<Summary>>)],
) -> bool {
    let has_missing = index.imported().has_missing;
    changes.edited.iter().any(|path| index.imports(path))
        || changes.stored.iter().any(|path| {
            let mut folders = index.folders().iter();
            index.imports(path)
                || has_missing && syntax(path).is_some()
                || installed(path).is_some()
                || folders.any(|folder| folder.starts_with(path))
        })
        || files.iter().any(|(path, summary)| {
            let known = index.file(path);
            // なくなったファイルを、ほかの作業フォルダーから読み込んでいるかもしれない。
            summary.is_none() || known.map(targets) != summary.as_deref().map(targets)
        })
}

/// `directory` の下の、索引に入れるファイル。シンボリックリンクはたどらない。読めないディレクトリは飛ばす。
fn find_below(directory: &Path) -> Vec<PathBuf> {
    let found = Mutex::new(Vec::new());
    rayon::scope(|scope| collect(directory, &found, scope));
    found.into_inner().unwrap_or_else(PoisonError::into_inner)
}

fn collect<'scope>(directory: &Path, found: &'scope Mutex<Vec<PathBuf>>, scope: &Scope<'scope>) {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            let directory = directory.display();
            log::write(&format!("cannot open the directory {directory}: {error}"));
            return;
        }
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            if !is_skipped(&entry.file_name()) {
                scope.spawn(move |scope| collect(&path, found, scope));
            }
        } else if kind.is_file() && is_indexed(&path) {
            files.push(path);
        }
    }
    let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
    found.append(&mut files);
}

/// 抽出の結果と、変わったら抽出し直すファイル。
#[derive(Clone, Debug)]
pub struct Extracted {
    pub result: Result<Catalog, Failure>,
    pub files: Vec<PathBuf>,
}

/// 入口 `path` の Tailwind を動かす。時間がかかるので、裏のスレッドで呼ぶ。
#[must_use]
pub fn extract(worker: &Worker, path: &Path) -> Extracted {
    let result = worker.extract(path);
    let files = match &result {
        Ok(catalog) => catalog.files.clone(),
        Err(_) => mentions::causes(path),
    };
    Extracted { result, files }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn named_pipes_do_not_block() {
        let name = format!("html-class-taso-lsp-pipe-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
        let opened = open(&path);
        fs::remove_file(&path).unwrap();
        assert!(opened.is_none());
    }
}
