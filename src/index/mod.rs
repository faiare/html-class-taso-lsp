//! 作業フォルダーのスタイルシートと、そこから読み込まれるファイルと、Tailwind から抽出した一覧。
//!
//! ディスクは読まない。読んだ結果は [`crate::project`] が渡す。

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Bound;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::folders::Folders;
use crate::styles::{Class, Sheet};
use crate::tailwind::Catalog;

/// 1 つのファイルの要約。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Tailwind の設定ファイルなら空。
    pub sheet: Sheet,
    /// Tailwind の入口か。抽出はディスクの内容で行うので、開いている文書でも、保存した内容で決める。
    pub is_entry: bool,
}

/// 変わらない写しを、安く作れる。
#[derive(Clone, Debug, Default)]
pub struct Index {
    folders: Folders,
    files: BTreeMap<Arc<Path>, Arc<Summary>>,
    imported: Arc<Imported>,
    /// 入口ごとの、抽出の様子。
    entries: BTreeMap<Arc<Path>, Entry>,
}

/// スタイルシートの読み込む、作業フォルダーの一覧にないファイル。`node_modules` の中のものなど。
#[derive(Clone, Debug, Default)]
pub struct Imported {
    pub files: BTreeMap<Arc<Path>, External>,
    /// 作業フォルダーごとの、その中のスタイルシートからたどれるファイル。ほかの作業フォルダーのものもある。
    pub reached: BTreeMap<PathBuf, BTreeSet<Arc<Path>>>,
    /// 見つからなかったものがあるか。後から作られることがある。
    pub has_missing: bool,
}

#[derive(Clone, Debug)]
pub struct External {
    pub summary: Arc<Summary>,
    /// 読んだときの、ファイルの更新の時刻と大きさ。開いている文書の内容なら `None`。
    pub stamp: Option<(SystemTime, u64)>,
}

/// Tailwind の入口の、抽出の様子。
#[derive(Clone, Debug)]
pub struct Entry {
    /// 最後に抽出できた一覧。まだ 1 度もできていなければ `None`。
    pub catalog: Option<Arc<Catalog>>,
    /// 変わったら抽出し直すファイル。最後の抽出が失敗したなら、直すと動くかもしれないもの。
    pub files: Arc<[PathBuf]>,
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

    /// 作業フォルダーのファイル。
    pub fn files(&self) -> impl Iterator<Item = (&Arc<Path>, &Arc<Summary>)> {
        self.files.iter()
    }

    #[must_use]
    pub fn file(&self, path: &Path) -> Option<&Summary> {
        self.files.get(path).map(|summary| &**summary)
    }

    /// `path` か、ディレクトリ `path` の下の、作業フォルダーのファイル。
    pub fn files_below<'a>(&'a self, path: &'a Path) -> impl Iterator<Item = &'a Path> {
        below(&self.files, path)
    }

    /// `path` か、その下に、索引に入っているファイルがあるか。数によらず、すぐに分かる。
    #[must_use]
    pub fn knows(&self, path: &Path) -> bool {
        below(&self.files, path).next().is_some() || self.imports(path)
    }

    /// `path` か、その下に、読み込まれているだけのファイルがあるか。
    #[must_use]
    pub fn imports(&self, path: &Path) -> bool {
        below(&self.imported.files, path).next().is_some()
    }

    /// 読んだファイルを入れ、なくなったもの（`None`）を除く。変わったかを返す。
    pub fn apply(
        &mut self,
        files: impl IntoIterator<Item = (PathBuf, Option<Arc<Summary>>)>,
    ) -> bool {
        let mut is_changed = false;
        for (path, summary) in files {
            let Some(summary) = summary else {
                self.entries.remove(&*path);
                is_changed |= self.files.remove(&*path).is_some();
                continue;
            };
            if self.file(&path) == Some(&*summary) {
                continue;
            }
            is_changed = true;
            let path: Arc<Path> = path.into();
            if !summary.is_entry {
                self.entries.remove(&path);
            } else if !self.entries.contains_key(&path) {
                self.entries.insert(path.clone(), Entry::new());
            }
            self.files.insert(path, summary);
        }
        is_changed
    }

    #[must_use]
    pub fn imported(&self) -> &Imported {
        &self.imported
    }

    pub fn set_imported(&mut self, imported: Imported) {
        self.imported = imported.into();
    }

    /// Tailwind の入口。
    pub fn entries(&self) -> impl Iterator<Item = (&Path, &Entry)> {
        let entries = self.entries.iter();
        entries.map(|(path, entry)| (&**path, entry))
    }

    /// 入口のうち、`changed` で変わったものか、依存パッケージを入れ直したディレクトリ `installed` の下にある
    /// ものを、抽出し直すものにする。それまでは、前の一覧を使う。1 つでもあったかを返す。
    pub fn expire(&mut self, changed: &HashSet<&Path>, installed: &[&Path]) -> bool {
        let is_changed = |path: &Path| path.ancestors().any(|above| changed.contains(above));
        let mut is_found = false;
        for (path, entry) in &mut self.entries {
            let is_outdated = is_changed(path)
                || entry.files.iter().any(|file| is_changed(file))
                || installed.iter().any(|above| path.starts_with(above));
            entry.is_pending |= is_outdated;
            is_found |= is_outdated;
        }
        is_found
    }

    /// 入口 `path` の抽出を始めた。
    pub fn started(&mut self, path: &Path) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.is_pending = false;
            entry.is_running = true;
        }
    }

    /// 入口 `path` の抽出が終わった。できなければ `None` で、前の一覧を残す。もう入口でなければ捨てる。
    ///
    /// `files` は、変わったら抽出し直すファイル。
    pub fn extracted(
        &mut self,
        path: &Path,
        catalog: Option<Arc<Catalog>>,
        files: impl Into<Arc<[PathBuf]>>,
    ) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.is_running = false;
            entry.files = files.into();
            if catalog.is_some() {
                entry.catalog = catalog;
            }
        }
    }

    /// ファイル `path` で使う一覧が、まだ変わりうるか。
    #[must_use]
    pub fn is_extracting(&self, path: &Path) -> bool {
        let entries: Vec<_> = self.entries_for(path).collect();
        let done = entries.iter().filter(|(_, entry)| entry.catalog.is_some());
        let nearest = done.map(|(depth, _)| *depth).max();
        let mut entries = entries.iter();
        entries
            .any(|(depth, entry)| (entry.is_pending || entry.is_running) && Some(*depth) >= nearest)
    }

    /// ファイル `path` で使える、スタイルシートのクラス。同じ名前が何度も現れることがある。
    ///
    /// 近くのファイルのものが先で、読み込まれているだけのファイルのものは後。
    pub fn classes(&self, path: &Path) -> impl Iterator<Item = Declared<'_>> + use<'_> {
        let folder = self.folder(path);
        let own = self.files.iter().filter(|(sheet, _)| {
            folder.is_some() && self.folder(sheet) == folder && !is_module(sheet)
        });
        let reached = folder.and_then(|folder| self.imported.reached.get(folder));
        let reached = reached.into_iter().flatten().filter_map(|sheet| {
            let external = self.imported.files.get(sheet);
            let summary = external.map(|external| &external.summary);
            Some((sheet, summary.or_else(|| self.files.get(sheet))?))
        });
        let mut sheets: Vec<_> = own
            .map(|(sheet, summary)| (Some(Reverse(shared(sheet, path))), sheet, summary))
            .chain(reached.map(|(sheet, summary)| (None, sheet, summary)))
            .collect();
        // どちらも、もとから名前の順。`None` を後にする。
        sheets.sort_by_key(|(near, _, _)| (near.is_none(), *near));
        sheets.into_iter().flat_map(|(_, path, summary)| {
            let classes = summary.sheet.classes.iter();
            classes.map(|class| Declared { path, class })
        })
    }

    /// ファイル `path` に当てる一覧。いちばん近い入口のもので、同じ近さならそのすべて。
    #[must_use]
    pub fn catalogs_for(&self, path: &Path) -> Vec<&Arc<Catalog>> {
        let entries = self.entries_for(path);
        // 抽出できなかった入口は、使っていない古い設定かもしれない。
        let done = entries.filter_map(|(depth, entry)| Some((depth, entry.catalog.as_ref()?)));
        let done: Vec<_> = done.collect();
        let nearest = done.iter().map(|(depth, _)| *depth).max();
        let near = done.into_iter();
        let near = near.filter(|(depth, _)| Some(*depth) == nearest);
        near.map(|(_, catalog)| catalog).collect()
    }

    /// 同じ作業フォルダーの入口と、その近さ。
    fn entries_for(&self, path: &Path) -> impl Iterator<Item = (usize, &Entry)> {
        let folder = self.folder(path);
        let entries = self.entries.iter();
        let entries =
            entries.filter(move |(entry, _)| folder.is_some() && self.folder(entry) == folder);
        entries.map(move |(entry, state)| (shared(entry, path), state))
    }

    /// 利用者に見せる、ファイルの短い名前。区切りは `/`。
    ///
    /// 作業フォルダーからのパス。依存パッケージの中なら、パッケージの名前から始める。
    #[must_use]
    pub fn shown_name(&self, path: &Path) -> String {
        let inner = self.folders.split(path).map_or(path, |(_, inner)| inner);
        let name = inner.to_string_lossy();
        let name = if cfg!(windows) {
            name.replace('\\', "/")
        } else {
            name.into_owned()
        };
        match name.rsplit_once("node_modules/") {
            Some((_, inner)) => inner.to_owned(),
            None => name,
        }
    }

    fn folder(&self, path: &Path) -> Option<&Path> {
        self.folders.containing(path)
    }
}

impl Entry {
    fn new() -> Self {
        Self {
            catalog: None,
            files: Arc::default(),
            is_pending: true,
            is_running: false,
        }
    }
}

/// `path` か、その下にあるもの。パスは要素ごとに比べられるので、続けて並んでいる。
fn below<'a, T>(
    files: &'a BTreeMap<Arc<Path>, T>,
    path: &'a Path,
) -> impl Iterator<Item = &'a Path> {
    let found = files.range::<Path, _>((Bound::Included(path), Bound::Unbounded));
    let found = found.map(|(file, _)| &**file);
    found.take_while(move |file| file.starts_with(path))
}

/// 同じディレクトリをたどる深さ。
fn shared(one: &Path, other: &Path) -> usize {
    fn above(path: &Path) -> impl Iterator<Item = Component<'_>> {
        path.parent().into_iter().flat_map(Path::components)
    }
    let pairs = above(one).zip(above(other));
    pairs.take_while(|(one, other)| one == other).count()
}

/// `a.module.css` など。`class` に名前を直に書かない。
#[must_use]
pub fn is_module(path: &Path) -> bool {
    let stem = path.file_stem().map(Path::new);
    stem.and_then(Path::extension)
        .is_some_and(|inner| inner == "module")
}
