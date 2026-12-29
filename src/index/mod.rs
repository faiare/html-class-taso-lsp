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
use crate::page::{Page, Use};
use crate::styles::{Class, Sheet};
use crate::tailwind::{self, Catalog, is_config};

/// すべての入口の一覧を合わせた、[`Catalog::size`] の上限。
const MAX_CATALOGS: usize = 256 << 20;

/// 1 つのファイルの要約。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Tailwind の設定ファイルなら空。
    pub sheet: Arc<Sheet>,
    /// 開いている文書の、保存した内容の `imports`。`classes` は空。開いていなければ `None` で、`sheet` と同じ。
    ///
    /// Tailwind の抽出はディスクの内容で行うので、入口はこちらで決める。
    pub stored: Option<Sheet>,
}

impl Summary {
    /// 保存した内容。`imports` だけを使う。
    #[must_use]
    pub fn stored(&self) -> &Sheet {
        self.stored.as_ref().unwrap_or(&self.sheet)
    }
}

/// 変わらない写しを、安く作れる。
#[derive(Clone, Debug, Default)]
pub struct Index {
    folders: Folders,
    files: BTreeMap<Arc<Path>, Arc<Summary>>,
    imported: Arc<Imported>,
    /// 入口ごとの、抽出の様子。
    entries: BTreeMap<Arc<Path>, Entry>,
    /// 最後に付けた [`Entry::version`]。
    last_version: u64,
}

/// スタイルシートの読み込む、作業フォルダーの一覧にないファイル。`node_modules` の中のものなど。
#[derive(Clone, Debug, Default)]
pub struct Imported {
    pub files: BTreeMap<Arc<Path>, External>,
    /// 作業フォルダーごとの、その中のスタイルシートからたどれるファイル。ほかの作業フォルダーのものもある。
    pub reached: BTreeMap<PathBuf, BTreeSet<Arc<Path>>>,
    /// ファイルごとの、書かれたものと、その指す先。
    pub links: BTreeMap<Arc<Path>, BTreeMap<Box<str>, Link>>,
    /// 見つからなかったものがあるか。後から作られることがある。
    pub has_missing: bool,
}

/// 1 つの `@import` などの指す先。
#[derive(Clone, Debug)]
pub struct Link {
    pub path: Arc<Path>,
    /// 今の内容に書かれているか。
    pub is_current: bool,
    /// 保存した内容に書かれているか。
    pub is_stored: bool,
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
    /// `catalog` の [`Catalog::size`]。
    size: usize,
    /// 変わったら抽出し直すファイル。最後の抽出が失敗したなら、直すと動くかもしれないもの。
    pub files: Arc<[PathBuf]>,
    /// これから抽出するか。
    pub is_pending: bool,
    /// 抽出しているか。その間に変わったら、`is_pending` も真になる。
    pub is_running: bool,
    /// 使うファイルが変わるか、抽出が成功するたびに、これまでにない値にする。
    ///
    /// 依存パッケージの入れ直しの途中では、変更が届いてから抽出するまでに、中身がさらに変わる。
    pub version: u64,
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
        if self.folders != folders {
            self.folders = folders;
            self.find_entries();
        }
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

    /// 読んだファイルを入れ、なくなったもの（`None`）を除く。`imported` は、変わりうるときだけ渡す。
    /// 変わったかを返す。
    pub fn apply(
        &mut self,
        files: impl IntoIterator<Item = (PathBuf, Option<Arc<Summary>>)>,
        imported: Option<Imported>,
    ) -> bool {
        // 入口は全体を見ないと決まらないが、何も読み込まないスタイルシートには関わらない。クラスを書き換える
        // たびに、決め直さない。
        let mut is_changed = imported.is_some();
        let mut are_entries_changed = is_changed;
        for (path, summary) in files {
            let known = self.file(&path);
            if known == summary.as_deref() {
                continue;
            }
            is_changed = true;
            are_entries_changed |= known.is_some() != summary.is_some() && is_config(&path)
                || !stored_targets(known).eq(stored_targets(summary.as_deref()));
            match summary {
                Some(summary) => self.files.insert(path.into(), summary),
                None => self.files.remove(&*path),
            };
        }
        if let Some(imported) = imported {
            self.imported = imported.into();
        }
        if are_entries_changed {
            self.find_entries();
        }
        is_changed
    }

    #[must_use]
    pub fn imported(&self) -> &Imported {
        &self.imported
    }

    /// 入口の増減を、`entries` に写す。
    ///
    /// 作業フォルダーごとに決める。ほかのフォルダーから読み込まれていても、入口はフォルダーの中だけで使う。
    fn find_entries(&mut self) {
        let mut found = BTreeSet::new();
        for folder in self.folders.iter() {
            let own = self.files.iter();
            let own = own.filter(|(path, summary)| {
                (is_config(path) || !summary.stored().imports.is_empty())
                    && self.folder(path) == Some(folder)
            });
            let own: BTreeMap<&Path, &Sheet> = own
                .map(|(path, summary)| (&**path, summary.stored()))
                .collect();
            // 依存パッケージやほかのフォルダーのスタイルシートを通して、Tailwind を読み込むこともある。
            let reached = self.stored_from(own.keys().copied());
            let reached = reached.into_iter().filter(|path| !own.contains_key(path));
            let reached = reached.filter_map(|path| Some((path, self.summary(path)?.stored())));
            let files = own.iter().map(|(path, sheet)| (*path, *sheet));
            let entries = tailwind::entries(files.chain(reached), |path, import| {
                let link = self.imported.links.get(path)?.get(&import.target)?;
                link.is_stored.then_some(&*link.path)
            });
            let entries = entries.into_iter().filter(|path| own.contains_key(path));
            found
                .extend(entries.filter_map(|path| Some(self.files.get_key_value(path)?.0.clone())));
        }
        let mut before = std::mem::take(&mut self.entries);
        self.last_version += 1;
        let version = self.last_version;
        let entries = found.into_iter().map(|path| {
            let entry = before.remove(&path);
            let entry = entry.unwrap_or_else(|| Entry::new(version));
            (path, entry)
        });
        self.entries = entries.collect();
    }

    /// `starts` と、その保存した内容からたどれるファイル。
    fn stored_from<'a>(&'a self, starts: impl Iterator<Item = &'a Path>) -> BTreeSet<&'a Path> {
        let mut left: Vec<&Path> = starts.collect();
        let mut found: BTreeSet<&Path> = left.iter().copied().collect();
        while let Some(path) = left.pop() {
            for link in self.links(path).filter(|link| link.is_stored) {
                if found.insert(&link.path) {
                    left.push(&link.path);
                }
            }
        }
        found
    }

    fn links(&self, path: &Path) -> impl Iterator<Item = &Link> {
        let links = self.imported.links.get(path).into_iter();
        links.flat_map(BTreeMap::values)
    }

    fn summary(&self, path: &Path) -> Option<&Summary> {
        let external = || Some(&*self.imported.files.get(path)?.summary);
        self.file(path).or_else(external)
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
        // 抽出の使ったファイルには、依存パッケージの中のスタイルシートが含まれない。
        let mut through: BTreeSet<Arc<Path>> = BTreeSet::new();
        if changed.iter().any(|path| self.imports(path)) {
            let entries = self.entries.keys().filter(|entry| {
                let reached = self.stored_from([&***entry].into_iter());
                reached.into_iter().any(is_changed)
            });
            through.extend(entries.cloned());
        }
        let mut is_found = false;
        self.last_version += 1;
        for (path, entry) in &mut self.entries {
            let is_outdated = is_changed(path)
                || through.contains(path)
                || entry.files.iter().any(|file| is_changed(file))
                || installed.iter().any(|above| path.starts_with(above));
            if is_outdated {
                entry.is_pending = true;
                entry.version = self.last_version;
            }
            is_found |= is_outdated;
        }
        is_found
    }

    /// 次に抽出する入口。開いている文書 `opened` に近いものを先にする。
    #[must_use]
    pub fn next_entry<'a>(&self, opened: impl Iterator<Item = &'a Path>) -> Option<&Path> {
        let opened = opened.filter_map(|path| Some((path, self.folder(path)?)));
        let opened: Vec<_> = opened.collect();
        let near = |entry: &Path| {
            let folder = self.folder(entry);
            let same = opened.iter().filter(|(_, own)| Some(*own) == folder);
            same.map(|(path, _)| shared(entry, path)).max()
        };
        let pending = self.entries().filter(|(_, entry)| entry.is_pending);
        // 同じ近さなら、名前の順。
        let next = pending.min_by_key(|(path, _)| Reverse(near(path)));
        next.map(|(path, _)| path)
    }

    /// 入口 `path` の一覧を `catalog` にしても、全体が大きすぎないか。
    #[must_use]
    pub fn has_room(&self, path: &Path, catalog: &Catalog) -> bool {
        let others = self.entries.iter().filter(|(entry, _)| ***entry != *path);
        let others: usize = others.map(|(_, entry)| entry.size).sum();
        others + catalog.size() <= MAX_CATALOGS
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
        self.last_version += 1;
        if let Some(entry) = self.entries.get_mut(path) {
            entry.is_running = false;
            entry.files = files.into();
            if catalog.is_some() {
                entry.version = self.last_version;
                entry.size = catalog.as_deref().map_or(0, Catalog::size);
                entry.catalog = catalog;
            }
        }
    }

    /// ファイル `path` で使う一覧が、まだ変わりうるか。
    #[must_use]
    pub fn is_extracting(&self, path: &Path) -> bool {
        let entries: Vec<_> = self.entries_for(path).collect();
        let done = entries
            .iter()
            .filter(|(_, _, entry)| entry.catalog.is_some());
        let nearest = done.map(|(depth, _, _)| *depth).max();
        let mut entries = entries.iter();
        entries.any(|(depth, _, entry)| {
            (entry.is_pending || entry.is_running) && Some(*depth) >= nearest
        })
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

    /// `page` の `used_for` に書ける、スタイルシートのクラスと、宣言しているファイル。`page` の中のものは
    /// `None` で、先に並ぶ。
    ///
    /// `@apply` に書けるただのクラスは、v3 の、同じスタイルシートのものだけ。
    pub fn usable<'a>(
        &'a self,
        path: &Path,
        page: &'a Page,
        used_for: Use<'a>,
    ) -> impl Iterator<Item = (Option<&'a Path>, &'a Class)> {
        let is_class = matches!(used_for, Use::Class);
        let has_own = is_class || self.catalogs_for(path).iter().any(|found| found.is_v3());
        let own = has_own.then(|| page.own_classes(used_for));
        let own = own.into_iter().flatten().map(|class| (None, class));
        let shared = is_class.then(|| self.classes(path));
        let shared = shared.into_iter().flatten();
        own.chain(shared.map(|found| (Some(found.path), found.class)))
    }

    /// ファイル `path` に当てる一覧。いちばん近い入口のもので、同じ近さならそのすべて。
    #[must_use]
    pub fn catalogs_for(&self, path: &Path) -> Vec<&Arc<Catalog>> {
        let near = self.nearest_entries(path).into_iter();
        near.map(|(_, _, catalog)| catalog).collect()
    }

    /// ファイル `path` に当てる入口と、その一覧。[`Self::catalogs_for`] と同じ順。
    #[must_use]
    pub fn nearest_entries(&self, path: &Path) -> Vec<(&Path, &Entry, &Arc<Catalog>)> {
        let entries = self.entries_for(path);
        // 抽出できなかった入口は、使っていない古い設定かもしれない。
        let done = entries.filter_map(|(depth, path, entry)| {
            Some((depth, (path, entry, entry.catalog.as_ref()?)))
        });
        let done: Vec<_> = done.collect();
        let nearest = done.iter().map(|(depth, _)| *depth).max();
        let near = done.into_iter();
        let near = near.filter(|(depth, _)| Some(*depth) == nearest);
        near.map(|(_, found)| found).collect()
    }

    /// 同じ作業フォルダーの入口と、その近さ。
    fn entries_for(&self, path: &Path) -> impl Iterator<Item = (usize, &Path, &Entry)> {
        let folder = self.folder(path);
        let entries = self.entries.iter();
        let entries =
            entries.filter(move |(entry, _)| folder.is_some() && self.folder(entry) == folder);
        entries.map(move |(entry, state)| (shared(entry, path), &**entry, state))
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
    fn new(version: u64) -> Self {
        Self {
            catalog: None,
            size: 0,
            files: Arc::default(),
            is_pending: true,
            is_running: false,
            version,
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

fn stored_targets(summary: Option<&Summary>) -> impl Iterator<Item = &str> {
    let imports = summary
        .into_iter()
        .flat_map(|summary| &summary.stored().imports);
    imports.map(|import| &*import.target)
}

/// `a.module.css` など。`class` に名前を直に書かない。
#[must_use]
pub fn is_module(path: &Path) -> bool {
    let stem = path.file_stem().map(Path::new);
    stem.and_then(Path::extension)
        .is_some_and(|inner| inner == "module")
}
