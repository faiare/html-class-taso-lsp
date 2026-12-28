//! 作業フォルダー。片方がもう片方の中にあってもよい。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 中を見ないディレクトリ。依存パッケージと、作り直せるもの。ほかに、`.` で始まるものも見ない。
const SKIPPED: [&str; 7] = [
    "node_modules",
    "vendor",
    "target",
    "build",
    "coverage",
    "dist",
    "out",
];

/// 中を見ないディレクトリの名前か。
#[must_use]
pub fn is_skipped(name: &OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with('.') || SKIPPED.contains(&&*name)
}

/// 相手の並べた順の、作業フォルダー。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folders(Arc<[PathBuf]>);

impl Folders {
    /// 同じものは 1 つにする。
    pub fn new(paths: impl IntoIterator<Item = impl Into<PathBuf>>) -> Self {
        let mut folders: Vec<PathBuf> = Vec::new();
        for path in paths {
            let path = path.into();
            if !folders.contains(&path) {
                folders.push(path);
            }
        }
        Self(folders.into())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().map(PathBuf::as_path)
    }

    /// `path` の属するフォルダーと、そこからのパス。重なっていれば、いちばん内側のもの。
    #[must_use]
    pub fn split<'a>(&'a self, path: &'a Path) -> Option<(&'a Path, &'a Path)> {
        let containing = self
            .iter()
            .filter_map(|folder| Some((folder, path.strip_prefix(folder).ok()?)));
        containing.min_by_key(|(_, inner)| inner.as_os_str().len())
    }

    /// `path` の属するフォルダー。
    #[must_use]
    pub fn containing(&self, path: &Path) -> Option<&Path> {
        let containing = self.iter().filter(|folder| path.starts_with(folder));
        // どれも `path` の上にあるので、長いものほど内側。
        containing.max_by_key(|folder| folder.components().count())
    }

    /// `path` が、どれかのフォルダーの中で、中を見ないディレクトリの外にあるか。
    #[must_use]
    pub fn shows(&self, path: &Path) -> bool {
        self.split(path).is_some_and(|(_, inner)| {
            let mut above = inner.parent().into_iter().flatten();
            !above.any(is_skipped)
        })
    }

    /// `removed` を除いて、`added` を加えたもの。
    #[must_use]
    pub fn changed(&self, removed: &[PathBuf], added: &[PathBuf]) -> Self {
        let kept = self.0.iter().filter(|folder| !removed.contains(folder));
        Self::new(kept.chain(added))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_belongs_to_the_innermost_folder() {
        let folders = Folders::new(["/a", "/a/b/", "/ab", "/a"]);
        assert_eq!(folders.iter().count(), 3);
        let folder = |path: &str| Some(folders.split(Path::new(path))?.0.to_owned());
        assert_eq!(folder("/a/c.css"), Some("/a".into()));
        assert_eq!(folder("/a/b/c.css"), Some("/a/b".into()));
        assert_eq!(folder("/ab/c.css"), Some("/ab".into()));
        assert_eq!(folder("/abc/c.css"), None);
        for path in ["/a/c.css", "/a/b/c.css", "/ab/c.css", "/abc/c.css"] {
            let path = Path::new(path);
            assert_eq!(
                folders.containing(path),
                folders.split(path).map(|(at, _)| at)
            );
        }
    }

    #[test]
    fn dependencies_and_outputs_are_not_shown() {
        let folders = Folders::new(["/a", "/a/dist/b"]);
        for (path, shown) in [
            ("/a/c.css", true),
            ("/a/dist/c.css", false),
            ("/a/.git/c.css", false),
            ("/a/x/node_modules/c.css", false),
            // 作業フォルダーそのものは、どこにあっても見る。
            ("/a/dist/b/c.css", true),
            ("/b/c.css", false),
        ] {
            assert_eq!(folders.shows(Path::new(path)), shown, "{path}");
        }
    }

    #[test]
    fn folders_are_added_and_removed() {
        let folders = Folders::new(["/a", "/b"]);
        let changed = folders.changed(&["/a/".into(), "/none".into()], &["/b".into(), "/c".into()]);
        assert_eq!(changed, Folders::new(["/b", "/c"]));
    }
}
