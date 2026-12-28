//! プロジェクトに入っている Tailwind を動かして、クラスとバリアントの一覧を抽出する。
//!
//! クラスの知識は持たない。版ごとの違いは、すべて `js/` の中で吸収する。

mod runtime;
mod script;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use crate::styles::{Import, Sheet};

/// 1 つの入口から抽出した一覧。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    pub version: String,
    /// Tailwind の並べた順。一覧にない有効なクラス（`p-[3px]` など）もある。
    pub classes: Vec<Box<str>>,
    pub variants: Vec<Variant>,
    /// 抽出に使ったファイル。変わったら抽出し直す。`node_modules` の中は、Tailwind の `package.json` だけ。
    /// 入口がリンクの先にあっても、入口と同じ書き方のパスにする。
    pub files: Vec<PathBuf>,
    /// v4 の `prefix(tw)` の `tw`。`classes` の名前には付いていない。v3 の `prefix` は名前に付いているので `None`。
    pub prefix: Option<Box<str>>,
    /// `/` の後ろに書ける値。同じ値の組を取るクラスを、1 つにまとめる。
    pub modifiers: Vec<Modifiers>,
}

/// `bg-red-500/50` の `50` など、`/` の後ろに書ける値の組。
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Modifiers {
    pub values: Vec<Box<str>>,
    /// [`Catalog::classes`] での番号。小さい順。
    pub classes: Vec<u32>,
}

/// `hover:` など、クラスの前に重ねるもの。
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variant {
    /// `:` を含まない。
    pub name: Box<str>,
    /// `data-[…]` のように、自由な値を取れるか。
    pub is_arbitrary: bool,
    /// 名前と値を `-` でつなぐか。
    pub has_dash: bool,
    /// 取れる値。`group` の `hover` など。
    pub values: Vec<Box<str>>,
}

impl Variant {
    /// 値を付けた名前。値がなく、自由な値だけを取るものは空。
    pub fn names(&self) -> impl Iterator<Item = String> {
        let dash = if self.has_dash { "-" } else { "" };
        let alone = self.values.is_empty() && !self.is_arbitrary;
        let alone = alone.then(|| self.name.to_string());
        let valued = self.values.iter().map(move |value| match &**value {
            "DEFAULT" => self.name.to_string(),
            value => format!("{}{dash}{value}", self.name),
        });
        alone.into_iter().chain(valued)
    }
}

/// 抽出できない理由。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// 入口に見えたが、入っている Tailwind の版では使われない。設定が残っているだけの v4 など。
    NotUsed,
    /// Tailwind か設定が動かなかった。記録に残す文。
    Broken(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NotUsed => formatter.write_str("not used by the installed Tailwind CSS"),
            Self::Broken(cause) => formatter.write_str(cause),
        }
    }
}

/// v3 の設定ファイルの名前か。
#[must_use]
pub fn is_config(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    let rest = name.and_then(|name| name.strip_prefix("tailwind.config."));
    rest.is_some_and(|extension| ["js", "cjs", "mjs", "ts", "cts", "mts"].contains(&extension))
}

fn is_stylesheet(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "css")
}

/// Tailwind のクラスか、その値を読み込むか。`preflight` は、要素の見た目を揃えるだけ。
fn is_tailwind(import: &Import) -> bool {
    let rest = import.target.strip_prefix("tailwindcss");
    let part = rest.map(|rest| rest.strip_suffix(".css").unwrap_or(rest));
    part.is_some_and(|part| part.is_empty() || part.starts_with('/') && part != "/preflight")
}

/// `files` のうちの、抽出の入口。v3 の設定と、Tailwind を読み込むスタイルシート。
///
/// Tailwind を読み込むスタイルシートが、ほかから `@import` で読み込まれていれば、読み込む側だけを入口に
/// する。テーマの続きは、たいてい読み込む側に書かれている。
///
/// `link` は、書かれた `@import` の指す先。分からなければ `None` で、相対の指定だけをたどる。
#[must_use]
pub fn entries<'a>(
    files: impl IntoIterator<Item = (&'a Path, &'a Sheet)>,
    link: impl Fn(&Path, &Import) -> Option<&'a Path>,
) -> BTreeSet<&'a Path> {
    let mut found = BTreeSet::new();
    let mut sheets = BTreeMap::new();
    for (path, sheet) in files {
        if is_config(path) {
            found.insert(path);
        } else if is_stylesheet(path) {
            sheets.insert(path, sheet);
        }
    }
    let mut above: BTreeMap<&Path, Vec<&Path>> = BTreeMap::new();
    for (path, sheet) in &sheets {
        for import in &sheet.imports {
            let target = link(path, import).filter(|target| sheets.contains_key(target));
            let target = target.or_else(|| imported(path, import, &sheets));
            if let Some(target) = target.filter(|target| target != path) {
                above.entry(target).or_default().push(path);
            }
        }
    }
    let uses = |path: &Path| sheets[path].imports.iter().any(is_tailwind);
    // それぞれから上にたどる。値は、どこからたどったときに着いたか。
    let mut seen: BTreeMap<&Path, &Path> = BTreeMap::new();
    for start in sheets.keys().copied().filter(|path| uses(path)) {
        // 前にたどった所には、もう入口がある。
        let mut has_root = seen.contains_key(start);
        let mut waiting = vec![start];
        while let Some(path) = waiting.pop() {
            if let Some(walk) = seen.get(path) {
                has_root |= *walk != start;
                continue;
            }
            seen.insert(path, start);
            match above.get(path) {
                Some(more) => waiting.extend(more),
                None => {
                    has_root = true;
                    found.insert(path);
                }
            }
        }
        // 輪になって読み込み合っていて、いちばん上がない。
        if !has_root {
            found.insert(start);
        }
    }
    found
}

/// `path` の `import` が相対の指定で読み込む、`sheets` の中のもの。
fn imported<'a>(
    path: &Path,
    import: &Import,
    sheets: &BTreeMap<&'a Path, &Sheet>,
) -> Option<&'a Path> {
    let mut target = path.parent()?.to_owned();
    for part in Path::new(&*import.target).components() {
        match part {
            Component::Normal(name) => target.push(name),
            Component::ParentDir => {
                target.pop();
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let find = |target: &Path| sheets.get_key_value(target).map(|(path, _)| *path);
    find(&target).or_else(|| {
        target.as_mut_os_string().push(".css");
        find(&target)
    })
}

/// 入口 `path` の Tailwind を動かす。時間がかかるので、裏のスレッドで呼ぶ。
///
/// # Errors
///
/// Tailwind が入っていないか、設定が動かないとき。
pub fn extract(path: &Path) -> Result<Catalog, Failure> {
    /// `js/tailwind.js` の `run` の返すもの。
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Answer {
        Failed {
            failure: String,
        },
        Found(Written),
        #[serde(rename_all = "camelCase")]
        Unused {
            #[allow(dead_code, reason = "見分けるためだけの項目")]
            is_entry: bool,
        },
    }

    #[derive(Deserialize)]
    struct Written {
        version: String,
        classes: Vec<Box<str>>,
        variants: Vec<Variant>,
        prefix: Option<Box<str>>,
        modifiers: Vec<Modifiers>,
    }

    let (written, files) = runtime::run(path).map_err(Failure::Broken)?;
    let answer = serde_json::from_str(&written)
        .map_err(|error| Failure::Broken(format!("unreadable class list: {error}")))?;
    let written = match answer {
        Answer::Found(written) => written,
        Answer::Unused { .. } => return Err(Failure::NotUsed),
        Answer::Failed { failure } => return Err(Failure::Broken(runtime::clarify(&failure))),
    };
    Ok(Catalog {
        version: written.version,
        classes: written.classes,
        variants: written.variants,
        files,
        prefix: written.prefix.filter(|prefix| !prefix.is_empty()),
        modifiers: written.modifiers,
    })
}
