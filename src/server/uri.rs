//! 文書の URI と、索引などで使う名前（パス）の対応。
//!
//! `file:` の文書の名前は、ディスクのパス。ほかの文書（保存していないものなど）の名前は、URI の `/` を NUL に
//! 替え、書き方の決まる拡張子を付けたもの。NUL はディスクのパスにも URI にも書けないので、どのファイルとも
//! 重ならず、読もうとしても必ず失敗する。`/` で始まらないので、どのディレクトリの中でもない。

use std::path::{Path, PathBuf};

use lsp_types::Uri;
use taso_lsp_base::uri::is_file;

pub use taso_lsp_base::uri::{from_path, to_path};

/// `languageId` と、その言語で開いた `file:` でない文書の名前の終わり。
const LANGUAGES: [(&str, &str); 13] = [
    ("html", "\0.html"),
    ("vue", "\0.vue"),
    ("svelte", "\0.svelte"),
    ("astro", "\0.astro"),
    ("php", "\0.php"),
    ("blade", "\0.blade.php"),
    ("typescript", "\0.ts"),
    ("typescriptreact", "\0.tsx"),
    ("javascript", "\0.js"),
    ("javascriptreact", "\0.jsx"),
    ("css", "\0.css"),
    ("scss", "\0.scss"),
    ("less", "\0.less"),
];

/// `language` の文書として開いたものの名前。扱わないものは `None`。
///
/// `file:` では、言語をパスで決める。
pub fn opened(uri: &Uri, language: &str) -> Option<PathBuf> {
    if is_file(uri) {
        return to_path(uri);
    }
    let mut languages = LANGUAGES.iter();
    let (_, end) = languages.find(|(known, _)| *known == language)?;
    Some(named(uri, end))
}

/// `uri` の指す文書の名前。`file:` でないものは、開いている（`is_open`）ときだけ。
pub fn name(uri: &Uri, is_open: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    if is_file(uri) {
        return to_path(uri);
    }
    let mut names = LANGUAGES.iter().map(|(_, end)| named(uri, end));
    names.find(|name| is_open(name))
}

fn named(uri: &Uri, end: &str) -> PathBuf {
    let name = uri.as_str().replace('/', "\0");
    PathBuf::from(name + end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::Language;

    #[test]
    fn other_documents_have_names_that_no_file_has() {
        let mut names = Vec::new();
        for uri in [
            "untitled:Untitled-1",
            "untitled:/p/a.html",
            "git:/p/a.vue?ref=~#1",
        ] {
            let uri: Uri = uri.parse().unwrap();
            for (language, _) in LANGUAGES {
                let name = opened(&uri, language).unwrap();
                assert!(name.is_relative() && name.iter().count() == 1, "{name:?}");
                assert!(std::fs::read(&name).is_err());
                assert!(Language::of(&name).is_some(), "{name:?}");
                assert_eq!(super::name(&uri, |open| open == name).as_ref(), Some(&name));
                names.push(name);
            }
            assert_eq!(opened(&uri, "plaintext"), None);
            assert_eq!(super::name(&uri, |_| false), None);
        }
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
    }

    #[test]
    fn the_path_decides_the_language_of_files() {
        let uri = "file:///a/b.vue".parse().unwrap();
        assert_eq!(opened(&uri, "plaintext"), Some("/a/b.vue".into()));
        assert_eq!(name(&uri, |_| false), Some("/a/b.vue".into()));
    }
}
