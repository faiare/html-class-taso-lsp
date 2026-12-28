//! 作業フォルダーのスタイルシートと、Tailwind から抽出した一覧。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::folders::Folders;
use crate::styles::{Class, Sheet};
use crate::tailwind::{self, Catalog};

/// 1 つのファイルの要約。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Tailwind の設定ファイルなら空。
    pub sheet: Sheet,
}

/// 変わらない写しを、安く作れる。
#[derive(Clone, Debug, Default)]
pub struct Index {
    folders: Folders,
    files: BTreeMap<PathBuf, Arc<Summary>>,
    /// 入口ごとの、抽出の様子。
    entries: BTreeMap<PathBuf, Entry>,
}

/// Tailwind の入口の、抽出の様子。
#[derive(Clone, Debug)]
pub struct Entry {
    /// 最後に抽出できた一覧。まだ 1 度もできていなければ `None`。
    pub catalog: Option<Arc<Catalog>>,
    /// これから抽出するか。
    pub is_pending: bool,
    /// 抽出しているか。その間に変わったら、`is_pending` も真になる。
    pub is_running: bool,
}

/// 宣言の場所。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declared<'a> {
    pub path: &'a Path,
    pub class: &'a Class,
}

impl Index {
    #[must_use]
    pub fn new(folders: Folders) -> Self {
        Self {
            folders,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn folders(&self) -> &Folders {
        &self.folders
    }

    pub fn set_folders(&mut self, folders: Folders) {
        self.folders = folders;
    }

    pub fn files(&self) -> impl Iterator<Item = (&Path, &Summary)> {
        let files = self.files.iter();
        files.map(|(path, summary)| (path.as_path(), &**summary))
    }

    /// 読んだファイルを入れ、なくなったもの（`None`）を除く。変わったかを返す。
    pub fn apply(&mut self, files: impl IntoIterator<Item = (PathBuf, Option<Summary>)>) -> bool {
        let mut is_changed = false;
        for (path, summary) in files {
            is_changed |= match summary {
                Some(summary) => {
                    let is_same = self
                        .files
                        .get(&path)
                        .is_some_and(|known| **known == summary);
                    if !is_same {
                        self.files.insert(path, summary.into());
                    }
                    !is_same
                }
                None => self.files.remove(&path).is_some(),
            };
        }
        if is_changed {
            self.find_entries();
        }
        is_changed
    }

    /// 入口の増減を、`entries` に写す。
    fn find_entries(&mut self) {
        let mut before = std::mem::take(&mut self.entries);
        let entries = self
            .files
            .iter()
            .filter(|(path, summary)| tailwind::is_entry(path, &summary.sheet));
        let entries = entries.map(|(path, _)| {
            let entry = before.remove(path).unwrap_or(Entry {
                catalog: None,
                is_pending: true,
                is_running: false,
            });
            (path.clone(), entry)
        });
        self.entries = entries.collect();
    }

    /// Tailwind の入口。
    pub fn entries(&self) -> impl Iterator<Item = (&Path, &Entry)> {
        let entries = self.entries.iter();
        entries.map(|(path, entry)| (path.as_path(), entry))
    }

    /// `is_outdated` に当たる入口を、抽出し直すものにする。それまでは、前の一覧を使う。
    pub fn expire(&mut self, is_outdated: impl Fn(&Path, &Entry) -> bool) {
        for (path, entry) in &mut self.entries {
            entry.is_pending |= is_outdated(path, entry);
        }
    }

    /// 入口 `path` の抽出を始めた。
    pub fn started(&mut self, path: &Path) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.is_pending = false;
            entry.is_running = true;
        }
    }

    /// 入口 `path` の抽出が終わった。できなければ `None` で、前の一覧を残す。もう入口でなければ捨てる。
    pub fn extracted(&mut self, path: &Path, catalog: Option<Arc<Catalog>>) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.is_running = false;
            if catalog.is_some() {
                entry.catalog = catalog;
            }
        }
    }

    /// ファイル `path` で使う一覧が、まだ変わりうるか。
    #[must_use]
    pub fn is_extracting(&self, path: &Path) -> bool {
        let folder = self.folder(path);
        let mut entries = self.entries.iter();
        entries.any(|(entry, state)| {
            (state.is_pending || state.is_running) && self.folder(entry) == folder
        })
    }

    /// ファイル `path` で使える、スタイルシートのクラス。同じ名前が何度も現れることがある。
    pub fn classes(&self, path: &Path) -> impl Iterator<Item = Declared<'_>> + use<'_> {
        let folder = self.folder(path).map(Path::to_owned);
        let files = self.files.iter().filter(move |(sheet, _)| {
            // CSS Modules は、`class` に名前を直に書かない。
            self.folder(sheet) == folder.as_deref() && !is_module(sheet)
        });
        files.flat_map(|(path, summary)| {
            let classes = summary.sheet.classes.iter();
            classes.map(|class| Declared { path, class })
        })
    }

    /// ファイル `path` に当てる一覧。いちばん近い入口のもので、同じ近さならそのすべて。
    #[must_use]
    pub fn catalogs_for(&self, path: &Path) -> Vec<&Arc<Catalog>> {
        let folder = self.folder(path);
        let near = self
            .entries
            .iter()
            .filter(|(entry, _)| self.folder(entry) == folder)
            // 抽出できなかった入口は、使っていない古い設定かもしれない。
            .filter_map(|(entry, state)| Some((shared(entry, path), state.catalog.as_ref()?)));
        let near: Vec<_> = near.collect();
        let nearest = near.iter().map(|(depth, _)| *depth).max();
        let near = near
            .into_iter()
            .filter(|(depth, _)| Some(*depth) == nearest);
        near.map(|(_, catalog)| catalog).collect()
    }

    fn folder<'a>(&'a self, path: &'a Path) -> Option<&'a Path> {
        self.folders.split(path).map(|(folder, _)| folder)
    }
}

/// 同じディレクトリをたどる深さ。
fn shared(one: &Path, other: &Path) -> usize {
    let above = |path: &Path| path.parent().map(Path::to_owned).unwrap_or_default();
    let (one, other) = (above(one), above(other));
    let pairs = one.components().zip(other.components());
    pairs.take_while(|(one, other)| one == other).count()
}

/// `a.module.css` など。
fn is_module(path: &Path) -> bool {
    let stem = path.file_stem().map(Path::new);
    stem.and_then(Path::extension)
        .is_some_and(|inner| inner == "module")
}
