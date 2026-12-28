//! スタイルシートの `@import`・`@use`・`@forward` をたどる。
//!
//! 書かれた場所から見たパスと、依存パッケージの名前を読む。ビルドの道具の設定で決まる別名（`@/a.css` など）と、
//! 名前を決められないもの（`#{$name}` など）と、URL は、たどらない。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rayon::prelude::*;
use serde_json::Value;

use super::{Changes, Opened, only_imports, page_sheet, read, read_within, sheet, syntax};
use crate::folders::Folders;
use crate::index::{External, Imported, Index, Link, Summary, is_module};
use crate::language::Syntax;
use crate::log;

/// 作業フォルダーの一覧にないファイルを読む、数と大きさの合計の上限。
const MAX_FILES: usize = 2000;
const MAX_TOTAL: u64 = 64 << 20;
/// たどる `@import` などの数の上限。1 つごとに、いくつものパスを確かめる。
const MAX_IMPORTS: usize = 20_000;
/// 書かれたパスの長さの上限。
const MAX_TARGET: usize = 1024;
/// 読む `package.json` の、1 つの大きさと、合計の上限。読んだものは、この何倍ものメモリを使う。
const MAX_MANIFEST: u64 = 1 << 20;
const MAX_MANIFESTS: usize = 8 << 20;
/// `package.json` の `exports` の、条件の入れ子の上限。
const MAX_DEPTH: usize = 8;

/// 同じファイルを指すパスを、1 つに揃える。
struct Places<'a> {
    /// 作業フォルダーの、リンクをたどった先。
    real: Vec<(PathBuf, &'a Path)>,
}

impl<'a> Places<'a> {
    fn new(folders: &'a Folders) -> Self {
        let real = folders.iter();
        let real = real.filter_map(|folder| Some((real_path(folder)?, folder)));
        let mut real: Vec<_> = real.collect();
        // 内側のものを先に見る。
        real.sort_by_key(|(real, _)| std::cmp::Reverse(real.components().count()));
        Self { real }
    }

    /// リンクをたどった先のパス `real` の、作業フォルダーから見た名前。どの中でもなければ、そのまま。
    fn name(&self, real: &Path) -> PathBuf {
        let real = without_prefix(real.to_owned());
        let mut folders = self.real.iter();
        let found = folders.find_map(|(at, folder)| Some(folder.join(real.strip_prefix(at).ok()?)));
        found.unwrap_or(real)
    }
}

fn real_path(path: &Path) -> Option<PathBuf> {
    fs::canonicalize(path).ok().map(without_prefix)
}

/// Windows の `canonicalize` の付ける `\\?\` を除く。相手の書くパスには付かない。
fn without_prefix(path: PathBuf) -> PathBuf {
    let inner = path.to_str().and_then(|path| path.strip_prefix(r"\\?\"));
    match inner {
        Some(inner) if cfg!(windows) && !inner.starts_with("UNC") => inner.into(),
        _ => path,
    }
}

/// 索引 `index` のスタイルシートからたどれるファイル。
pub fn follow(index: &Index, changes: &Changes, opened: &Opened) -> Imported {
    let walk = Walk {
        index,
        opened,
        changes,
        places: Places::new(index.folders()),
        manifests: Mutex::default(),
        manifests_size: AtomicUsize::new(0),
        modules: Mutex::default(),
        found: Mutex::default(),
    };
    walk.run()
}

struct Walk<'a> {
    index: &'a Index,
    opened: &'a Opened,
    changes: &'a Changes,
    places: Places<'a>,
    /// 読んだ `package.json`。
    manifests: Mutex<HashMap<PathBuf, Option<Arc<Value>>>>,
    /// その長さの合計。
    manifests_size: AtomicUsize,
    /// ディレクトリから見える `node_modules`。近いものが先。
    modules: Mutex<HashMap<PathBuf, Arc<[PathBuf]>>>,
    /// 探し終えたもの。同じものは、何度書かれていても、1 度だけ探す。
    found: Mutex<HashMap<Wanted, Option<PathBuf>>>,
}

/// 書かれたディレクトリと、`?` などを除いたものと、書き方。
type Wanted = (PathBuf, String, Syntax);

impl Walk<'_> {
    fn run(&self) -> Imported {
        let mut imported = Imported::default();
        let files = self.index.files();
        let sheets = files.filter(|(path, _)| !is_module(path));
        let mut next: Vec<(Arc<Path>, Arc<Summary>)> = sheets
            .filter(|(_, summary)| !targets(summary).is_empty())
            .map(|(path, summary)| (path.clone(), summary.clone()))
            .collect();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let (mut imports, mut total) = (0, 0);
        while !next.is_empty() {
            let mut asked = Vec::new();
            for (at, (_, summary)) in next.iter().enumerate() {
                let targets = targets(summary);
                imports += targets.len();
                asked.extend(targets.into_iter().map(|(target, uses)| (at, target, uses)));
                if imports > MAX_IMPORTS {
                    let text = format!("too many imports: following only the first {MAX_IMPORTS}");
                    log::write(&text);
                    break;
                }
            }
            let answers: Vec<_> = asked
                .par_iter()
                .filter_map(|&(at, target, uses)| {
                    let importer = &next[at].0;
                    let found = self.resolve(importer, target)?;
                    Some((importer.clone(), target, uses, found))
                })
                .collect();
            let mut targets = Vec::new();
            for (importer, target, (is_current, is_stored), found) in answers {
                let Some(found) = found else {
                    imported.has_missing = true;
                    continue;
                };
                let link = Link {
                    path: found.as_path().into(),
                    is_current,
                    is_stored,
                };
                let links = imported.links.entry(importer).or_default();
                links.insert(target.into(), link);
                // 作業フォルダーのファイルは、初めからすべてたどっている。
                let is_known = self.index.file(&found).is_some() || is_module(&found);
                if is_known || !seen.insert(found.clone()) {
                    continue;
                }
                let size = fs::metadata(&found).map_or(0, |file| file.len());
                if seen.len() > MAX_FILES || total + size > MAX_TOTAL {
                    let found = found.display();
                    log::write(&format!("too many imported files: skipped {found}"));
                    continue;
                }
                total += size;
                targets.push(found);
            }
            let read: Vec<(Arc<Path>, External)> = targets
                .into_par_iter()
                .filter_map(|path| Some((path.as_path().into(), self.read(&path)?)))
                .collect();
            next = read
                .iter()
                .map(|(path, external)| (path.clone(), external.summary.clone()))
                .collect();
            imported.files.extend(read);
            if imports > MAX_IMPORTS {
                break;
            }
        }
        imported.reached = self.reached(&imported.links);
        imported
    }

    /// 作業フォルダーごとの、たどれるファイル。
    fn reached(
        &self,
        links: &BTreeMap<Arc<Path>, BTreeMap<Box<str>, Link>>,
    ) -> BTreeMap<PathBuf, BTreeSet<Arc<Path>>> {
        let folders = self.index.folders();
        let mut reached = BTreeMap::new();
        for folder in folders.iter() {
            let is_own = |path: &Path| {
                self.index.file(path).is_some() && folders.containing(path) == Some(folder)
            };
            let mut found: BTreeSet<Arc<Path>> = BTreeSet::new();
            let own = links.keys().filter(|path| is_own(path));
            let mut left: Vec<&Arc<Path>> = own.collect();
            while let Some(path) = left.pop() {
                let links = links.get(path).into_iter().flat_map(BTreeMap::values);
                for target in links.filter(|link| link.is_current).map(|link| &link.path) {
                    let is_new = !is_own(target) && !is_module(target);
                    if is_new && found.insert(target.clone()) {
                        left.push(target);
                    }
                }
            }
            if !found.is_empty() {
                reached.insert(folder.to_owned(), found);
            }
        }
        reached
    }

    /// 見つけたファイル `path` の名前。リンクの先が同じなら、同じ名前になる。
    fn named(&self, path: &Path) -> Option<PathBuf> {
        Some(self.places.name(&real_path(path)?))
    }

    fn read(&self, path: &Path) -> Option<External> {
        let syntax = syntax(path)?;
        if let Some(page) = self.opened.get(path) {
            let stored = read(path).map(|source| only_imports(&sheet(&source, syntax)));
            let summary = Summary {
                sheet: page_sheet(page),
                stored: Some(stored.unwrap_or_default()),
            };
            return Some(External {
                summary: summary.into(),
                stamp: None,
            });
        }
        let file = fs::metadata(path).ok()?;
        let stamp = file.modified().ok().map(|time| (time, file.len()));
        let known = self.index.imported().files.get(path);
        let known = known.filter(|known| {
            stamp.is_some() && known.stamp == stamp && !self.changes.stored.contains(path)
        });
        if let Some(known) = known {
            return Some(known.clone());
        }
        let summary = Summary {
            sheet: sheet(&read(path)?, syntax).into(),
            stored: None,
        };
        Some(External {
            summary: summary.into(),
            stamp,
        })
    }

    /// `importer` に書かれた `target` のファイルの名前。たどらない書き方なら `None`、見つからなければ `Some(None)`。
    fn resolve(&self, importer: &Path, target: &str) -> Option<Option<PathBuf>> {
        let syntax = syntax(importer)?;
        let directory = importer.parent()?;
        let target = target.trim();
        let is_url =
            target.contains("://") || target.starts_with("//") || target.starts_with("data:");
        let is_unknown =
            target.contains("#{") || target.contains("@{") || target.starts_with("sass:");
        if is_url || is_unknown || target.len() > MAX_TARGET {
            return None;
        }
        // `a.css?inline` など。
        let target = target.split(['?', '#']).next().unwrap_or_default();
        let package = target.strip_prefix('~');
        let package = package.or_else(|| target.strip_prefix("pkg:"));
        let is_alias = |target: &str| target.starts_with('/') || target.starts_with("@/");
        if target.is_empty() || is_alias(target) || package.is_some_and(is_alias) {
            return None;
        }
        let wanted = (directory.to_owned(), target.to_owned(), syntax);
        let found = &self.found;
        let known = found.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = known.get(&wanted) {
            return Some(known.clone());
        }
        drop(known);
        let path = match package {
            Some(package) => self.package(directory, package, syntax),
            None => below(directory, target)
                .and_then(|path| file(&path, syntax))
                .or_else(|| {
                    let is_relative = target.starts_with('.');
                    (!is_relative).then(|| self.package(directory, target, syntax))?
                }),
        };
        let path = path.and_then(|path| self.named(&path));
        let mut known = found.lock().unwrap_or_else(PoisonError::into_inner);
        known.insert(wanted, path.clone());
        Some(path)
    }

    /// `directory` から見える依存パッケージの中の `target`。`target` は、パッケージの名前から始まる。
    fn package(&self, directory: &Path, target: &str, syntax: Syntax) -> Option<PathBuf> {
        let mut parts = target.split('/');
        let mut length = parts.next()?.len();
        if target.starts_with('@') {
            length += 1 + parts.next()?.len();
        }
        let (name, inner) = target.split_at(length);
        // `..` などで、`node_modules` の外に出ない。
        if matches!(name, "" | "." | "..") {
            return None;
        }
        self.modules(directory).iter().find_map(|modules| {
            let root = below(modules, name)?;
            root.is_dir().then(|| self.inside(&root, inner, syntax))?
        })
    }

    /// `directory` から見える `node_modules`。見つからない名前ごとに、上のディレクトリのすべてを確かめない。
    fn modules(&self, directory: &Path) -> Arc<[PathBuf]> {
        let mut known = self.modules.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(modules) = known.get(directory) {
            return modules.clone();
        }
        let above = directory.ancestors();
        let modules = above.map(|above| above.join("node_modules"));
        let modules: Arc<[PathBuf]> = modules.filter(|modules| modules.is_dir()).collect();
        known.insert(directory.to_owned(), modules.clone());
        modules
    }

    /// パッケージ `root` の中の `inner`。空なら、パッケージの全体を指すもの。
    fn inside(&self, root: &Path, inner: &str, syntax: Syntax) -> Option<PathBuf> {
        let conditions: &[&str] = match syntax {
            Syntax::Css => &["style", "default"],
            Syntax::Scss => &["sass", "style", "default"],
            Syntax::Less => &["less", "style", "default"],
        };
        let existing = |target: &str| {
            let path = below(root, target.strip_prefix("./").unwrap_or(target))?;
            // `main` や `default` は、ふつうは JavaScript。
            (super::syntax(&path).is_some() && path.is_file()).then_some(path)
        };
        let manifest = self.manifest(root);
        let manifest = manifest.as_deref().unwrap_or(&Value::Null);
        let exports = &manifest["exports"];
        let mut targets = Vec::new();
        if inner.is_empty() {
            let main = exports.get(".").unwrap_or(exports);
            exported(main, conditions, MAX_DEPTH, &mut targets);
            let fields = conditions.iter().map(|condition| match *condition {
                "default" => "main",
                field => field,
            });
            targets.extend(fields.filter_map(|field| manifest[field].as_str().map(str::to_owned)));
            let found = targets.iter().find_map(|target| existing(target));
            return found.or_else(|| file(root, syntax));
        }
        let inner = inner.trim_start_matches('/');
        let extensions = extensions(syntax).iter();
        let names = extensions.map(|extension| format!("./{inner}.{extension}"));
        for name in [format!("./{inner}")].into_iter().chain(names) {
            subpath(exports, &name, conditions, &mut targets);
        }
        let found = targets.iter().find_map(|target| existing(target));
        // ビルドの道具の多くは、`exports` に書かれていないファイルも読む。
        found.or_else(|| file(&below(root, inner)?, syntax))
    }

    fn manifest(&self, root: &Path) -> Option<Arc<Value>> {
        let known = |manifests: &Mutex<HashMap<PathBuf, Option<Arc<Value>>>>| {
            let manifests = manifests.lock().unwrap_or_else(PoisonError::into_inner);
            manifests.get(root).cloned()
        };
        if let Some(manifest) = known(&self.manifests) {
            return manifest;
        }
        let path = root.join("package.json");
        let is_full = self.manifests_size.load(Ordering::Relaxed) >= MAX_MANIFESTS;
        let source = (!is_full)
            .then(|| read_within(&path, MAX_MANIFEST))
            .flatten();
        let length = source.as_ref().map_or(0, String::len);
        // 並んで読んでいるスレッドの数だけ、上限を超えることがある。
        self.manifests_size.fetch_add(length, Ordering::Relaxed);
        let manifest = source.and_then(|source| serde_json::from_str(&source).ok());
        let manifest: Option<Arc<Value>> = manifest.map(Arc::new);
        let mut manifests = self
            .manifests
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        manifests.insert(root.to_owned(), manifest.clone());
        manifest
    }
}

/// `directory` から見た `target`。`/` や、Windows の `\\機械\共有` で始まるものは、`directory` に関わらないので `None`。
fn below(directory: &Path, target: &str) -> Option<PathBuf> {
    let first = Path::new(target).components().next();
    let is_elsewhere = matches!(first, Some(Component::Prefix(_) | Component::RootDir));
    (!is_elsewhere).then(|| directory.join(target))
}

/// 読み込むものと、それが今の内容と保存した内容に書かれているか。
pub fn targets(summary: &Summary) -> BTreeMap<&str, (bool, bool)> {
    let mut targets: BTreeMap<&str, (bool, bool)> = BTreeMap::new();
    for import in &summary.sheet.imports {
        targets.entry(&import.target).or_default().0 = true;
    }
    for import in &summary.stored().imports {
        targets.entry(&import.target).or_default().1 = true;
    }
    targets
}

/// 省ける拡張子。
fn extensions(syntax: Syntax) -> &'static [&'static str] {
    match syntax {
        Syntax::Css => &["css"],
        Syntax::Scss => &["scss", "css"],
        Syntax::Less => &["less", "css"],
    }
}

/// `path` の指すスタイルシート。拡張子や、SCSS の `_` を省いたものと、ディレクトリの `index` も探す。
fn file(path: &Path, syntax: Syntax) -> Option<PathBuf> {
    let is_file = |path: PathBuf| path.is_file().then_some(path);
    let has_partials = syntax == Syntax::Scss;
    let named = |directory: &Path, name: &str| {
        let partial = || has_partials.then(|| directory.join(format!("_{name}")));
        is_file(directory.join(name)).or_else(|| is_file(partial()?))
    };
    let with_extensions = |directory: &Path, name: &str| {
        let mut names = extensions(syntax).iter();
        names.find_map(|extension| named(directory, &format!("{name}.{extension}")))
    };
    // `..` で終わるものには、名前がない。
    let name = path.file_name().and_then(|name| name.to_str());
    let own = name.zip(path.parent()).and_then(|(name, directory)| {
        if super::syntax(path).is_some() {
            named(directory, name)
        } else {
            with_extensions(directory, name)
        }
    });
    own.or_else(|| path.is_dir().then(|| with_extensions(path, "index"))?)
}

/// `exports` の値の中の、`conditions` に当たるパス。望む順に加える。
fn exported(value: &Value, conditions: &[&str], depth: usize, targets: &mut Vec<String>) {
    match value {
        Value::String(target) => targets.push(target.clone()),
        Value::Array(values) if depth > 0 => {
            for value in values {
                exported(value, conditions, depth - 1, targets);
            }
        }
        Value::Object(values) if depth > 0 => {
            for value in conditions.iter().filter_map(|name| values.get(*name)) {
                exported(value, conditions, depth - 1, targets);
            }
        }
        _ => {}
    }
}

/// `exports` の、`name`（`./a/b.css` など）に当たるパス。
fn subpath(exports: &Value, name: &str, conditions: &[&str], targets: &mut Vec<String>) {
    let Some(exports) = exports.as_object() else {
        return;
    };
    if let Some(value) = exports.get(name) {
        return exported(value, conditions, MAX_DEPTH, targets);
    }
    for (pattern, value) in exports {
        let middle = pattern
            .split_once('*')
            .and_then(|(before, after)| name.strip_prefix(before)?.strip_suffix(after));
        let Some(middle) = middle else {
            continue;
        };
        let first = targets.len();
        exported(value, conditions, MAX_DEPTH, targets);
        for target in &mut targets[first..] {
            *target = target.replace('*', middle);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn exports_are_read_in_the_wanted_order() {
        let exports = json!({
            ".": {"default": "./a.js", "style": {"default": "./a.css"}, "sass": "./a.scss"},
            "./css/*": "./dist/*",
            "./b.css": ["./b1.css", {"import": "./b.js", "style": "./b2.css"}],
        });
        let of = |name: &str, conditions: &[&str]| {
            let mut targets = Vec::new();
            subpath(&exports, name, conditions, &mut targets);
            targets
        };
        let (css, scss) = (["style", "default"], ["sass", "style", "default"]);
        assert_eq!(of(".", &css), ["./a.css", "./a.js"]);
        assert_eq!(of(".", &scss), ["./a.scss", "./a.css", "./a.js"]);
        assert_eq!(of("./css/x/y.css", &css), ["./dist/x/y.css"]);
        assert_eq!(of("./b.css", &css), ["./b1.css", "./b2.css"]);
        assert_eq!(of("./c.css", &css), [""; 0]);
    }
}
