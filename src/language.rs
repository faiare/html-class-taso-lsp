//! 扱うファイルの種類。

use std::ffi::OsStr;
use std::path::Path;

/// 扱うファイルの種類。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    /// クラスを使う側。
    Host(Host),
    /// クラスを宣言する側。
    Style(Syntax),
}

/// クラスを使うファイルの書き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Host {
    Html,
    Vue,
    Svelte,
    Astro,
    /// Blade も含む。
    Php,
    /// JSX のないもの。`<T>x` は型の変換。
    Script,
    ScriptWithJsx,
}

/// スタイルシートの書き方。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Syntax {
    Css,
    Scss,
    Less,
}

impl Language {
    /// 拡張子で決める。扱わないものは `None`。
    #[must_use]
    pub fn of(path: &Path) -> Option<Self> {
        let extension = path.extension().and_then(OsStr::to_str)?;
        Some(match extension.to_ascii_lowercase().as_str() {
            "html" | "htm" => Self::Host(Host::Html),
            "vue" => Self::Host(Host::Vue),
            "svelte" => Self::Host(Host::Svelte),
            "astro" => Self::Host(Host::Astro),
            "php" => Self::Host(Host::Php),
            "ts" | "mts" | "cts" => Self::Host(Host::Script),
            // JavaScript には `<T>x` がないので、JSX があるものとして読める。
            "tsx" | "jsx" | "js" | "mjs" | "cjs" => Self::Host(Host::ScriptWithJsx),
            "css" => Self::Style(Syntax::Css),
            "scss" => Self::Style(Syntax::Scss),
            "less" => Self::Style(Syntax::Less),
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_decides() {
        let of = |name: &str| Language::of(Path::new(name));
        assert_eq!(of("a/b.blade.php"), Some(Language::Host(Host::Php)));
        assert_eq!(of("A.HTML"), Some(Language::Host(Host::Html)));
        assert_eq!(of("a.module.css"), Some(Language::Style(Syntax::Css)));
        for name in ["a", ".css", "a.sass", "a.txt"] {
            assert_eq!(of(name), None, "{name}");
        }
    }
}
