//! 作業フォルダーのスタイルシートと Tailwind の入口を集めて、索引に入れる。

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use rayon::Scope;
use rayon::prelude::*;

use crate::folders::{Folders, is_skipped};
use crate::index::{Index, Summary};
use crate::language::Language;
use crate::styles;
use crate::tailwind;

/// 読むファイルの大きさの上限。
const MAX_SIZE: u64 = 16 << 20;

/// 索引に入れるファイルか。開いているだけのファイルは、ここに当たらなくても答える。
#[must_use]
pub fn is_indexed(path: &Path) -> bool {
    matches!(Language::of(path), Some(Language::Style(_))) || tailwind::is_config(path)
}

/// ファイルの内容。読めないか、[`MAX_SIZE`] を超えるなら `None`。UTF-8 でない所は、置き換え文字にする。
#[must_use]
pub fn read(path: &Path) -> Option<String> {
    // 名前付きパイプは、開くだけで、書く相手が現れるまで返らない。
    if !path.is_file() {
        return None;
    }
    let mut source = Vec::new();
    // 読む間に増えても、上限までしか読まない。
    let file = File::open(path).ok()?;
    file.take(MAX_SIZE + 1).read_to_end(&mut source).ok()?;
    if source.len() as u64 > MAX_SIZE {
        return None;
    }
    Some(match String::from_utf8(source) {
        Ok(source) => source,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

/// 索引に入れる要約。入れないものと、読み取りが落ちたものは `None`。
#[must_use]
pub fn summarize(path: &Path, source: &str) -> Option<Summary> {
    if tailwind::is_config(path) {
        return Some(Summary::default());
    }
    let Some(Language::Style(syntax)) = Language::of(path) else {
        return None;
    };
    // 1 つのファイルのために、ほかを巻き込まない。落ちた場所は標準エラーに出る。
    let sheet = catch_unwind(AssertUnwindSafe(|| styles::read(source, syntax))).ok()?;
    Some(Summary { sheet })
}

/// 作業フォルダーの索引を作る。
#[must_use]
pub fn load(folders: Folders) -> Index {
    let mut found = Vec::new();
    for folder in folders.iter() {
        found.append(&mut find_below(folder));
    }
    let mut index = Index::new(folders);
    index.apply(summarize_all(found));
    index
}

/// `paths` を読み直した結果。もうないものは `None`。消えたディレクトリの下のものも含む。
#[must_use]
pub fn reload(index: &Index, paths: &HashSet<PathBuf>) -> Vec<(PathBuf, Option<Summary>)> {
    let folders = index.folders();
    let mut found = Vec::new();
    for path in paths {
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
    let read = summarize_all(found);
    let known: HashSet<&Path> = read.iter().map(|(path, _)| path.as_path()).collect();
    let is_changed = |path: &Path| path.ancestors().any(|above| paths.contains(above));
    let gone = index.files().map(|(path, _)| path);
    let gone = gone.filter(|path| is_changed(path) && !known.contains(path));
    let gone: Vec<_> = gone.map(|path| (path.to_owned(), None)).collect();
    read.into_iter().chain(gone).collect()
}

fn summarize_all(mut paths: Vec<PathBuf>) -> Vec<(PathBuf, Option<Summary>)> {
    paths.sort_unstable();
    paths.dedup();
    let read = paths.into_par_iter().filter_map(|path| {
        let summary = summarize(&path, &read(&path)?)?;
        Some((path, Some(summary)))
    });
    read.collect()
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
            eprintln!("cannot open the directory {}: {error}", directory.display());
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
