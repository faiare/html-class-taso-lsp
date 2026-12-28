//! プロジェクトに入っている Tailwind を動かして、クラスとバリアントの一覧を抽出する。
//!
//! クラスの知識は持たない。版ごとの違いは、すべて `boot.js` の中で吸収する。

mod runtime;
mod typescript;

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::styles::Sheet;

/// 1 つの入口から抽出した一覧。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    pub version: String,
    /// Tailwind の並べた順。一覧にない有効なクラス（`p-[3px]` など）もある。
    pub classes: Vec<Box<str>>,
    pub variants: Vec<Variant>,
    /// 抽出に使ったファイル。変わったら抽出し直す。`node_modules` の中は、Tailwind の `package.json` だけ。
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

/// 抽出の入口になりうるファイルか。v3 の設定か、Tailwind を読み込むスタイルシート。
#[must_use]
pub fn is_entry(path: &Path, sheet: &Sheet) -> bool {
    let mut imports = sheet.imports.iter().map(|import| &*import.target);
    is_config(path)
        || path.extension().is_some_and(|extension| extension == "css")
            && imports.any(|target| target == "tailwindcss" || target.starts_with("tailwindcss/"))
}

/// 入口 `path` の Tailwind を動かす。時間がかかるので、裏のスレッドで呼ぶ。
///
/// # Errors
///
/// Tailwind が入っていないか、設定が動かないとき。
pub fn extract(path: &Path) -> Result<Catalog, Failure> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Written {
        version: String,
        is_entry: bool,
        classes: Vec<Box<str>>,
        variants: Vec<Variant>,
        prefix: Option<Box<str>>,
        modifiers: Vec<Modifiers>,
    }

    let (written, files) = runtime::run(path).map_err(Failure::Broken)?;
    let written: Written = serde_json::from_str(&written)
        .map_err(|error| Failure::Broken(format!("unreadable class list: {error}")))?;
    if !written.is_entry {
        return Err(Failure::NotUsed);
    }
    Ok(Catalog {
        version: written.version,
        classes: written.classes,
        variants: written.variants,
        files,
        prefix: written.prefix.filter(|prefix| !prefix.is_empty()),
        modifiers: written.modifiers,
    })
}
