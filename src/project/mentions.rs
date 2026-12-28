//! 抽出できなかった入口の、直すと動くかもしれないファイル。
//!
//! 抽出が失敗すると、何を読んだかが分からない。関わりのないファイルを保存するたびに、同じ失敗を繰り返さない
//! ように、入口とその読み込むファイルに書かれたパスを、文字列として拾う。

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use super::read;

/// 読むファイルの数と、1 つの大きさと、挙げるパスの数の上限。書かれたパスの数も、同じ数まで見る。
const MAX_FILES: usize = 200;
const MAX_SIZE: usize = 1 << 20;
const MAX_CAUSES: usize = 4000;
/// 文字列に書かれたパスの長さの上限。
const MAX_LENGTH: usize = 300;

/// 省かれることのある、書かれたパスの終わり。
const ENDS: [&str; 11] = [
    "",
    ".js",
    ".cjs",
    ".mjs",
    ".ts",
    ".cts",
    ".mts",
    ".json",
    ".css",
    "/index.js",
    "/index.ts",
];

pub fn causes(entry: &Path) -> Vec<PathBuf> {
    let mut found: HashSet<PathBuf> = HashSet::new();
    for above in entry.ancestors().skip(1) {
        // 入れ直すか、版を変えると動くもの。
        found.insert(above.join("node_modules/tailwindcss/package.json"));
        found.insert(above.join("package.json"));
    }
    found.insert(entry.to_owned());
    let mut left = vec![entry.to_owned()];
    let (mut count, mut seen) = (0, 0);
    while let Some(path) = left.pop() {
        count += 1;
        if count > MAX_FILES || found.len() > MAX_CAUSES {
            break;
        }
        let Some(source) = read(&path).filter(|source| source.len() <= MAX_SIZE) else {
            continue;
        };
        let directory = path.parent().unwrap_or(&path);
        for written in mentioned(&source) {
            seen += 1;
            if seen > MAX_CAUSES || found.len() > MAX_CAUSES {
                break;
            }
            let named = ENDS.map(|end| normal(&directory.join(format!("{written}{end}"))));
            let existing = named.iter().find(|path| path.is_file());
            match existing {
                Some(path) if found.insert(path.clone()) => left.push(path.clone()),
                Some(_) => {}
                // これから作られるかもしれない。
                None => found.extend(named),
            }
        }
    }
    found.into_iter().collect()
}

/// 引用符で囲まれた、`./` か `../` で始まるもの。
fn mentioned(source: &str) -> impl Iterator<Item = &str> {
    let starts = source.match_indices(['"', '\'', '`']);
    starts.filter_map(|(at, quote)| {
        let rest = &source[at + 1..];
        if !rest.starts_with("./") && !rest.starts_with("../") {
            return None;
        }
        let end = rest
            .bytes()
            .take(MAX_LENGTH)
            .position(|byte| byte == quote.as_bytes()[0])?;
        let written = &rest[..end];
        // `content` のパターンは、読むファイルの名前ではない。
        (!written.contains(['*', '{', '$', '\n'])).then_some(written)
    })
}

/// 知らされるパスと比べられるように、`.` と `..` を畳む。
fn normal(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                normal.pop();
            }
            part => normal.push(part),
        }
    }
    normal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_written_paths_are_cut() {
        let name = format!("html-class-taso-lsp-mentions-{}", std::process::id());
        let entry = std::env::temp_dir().join(name);
        let written: Vec<_> = (0..100_000).map(|at| format!("'./{at}'")).collect();
        std::fs::write(&entry, written.join(";")).unwrap();
        let found = causes(&entry);
        std::fs::remove_file(&entry).unwrap();
        assert!(found.len() <= MAX_CAUSES + ENDS.len(), "{}", found.len());
        assert!(found.contains(&entry));
    }

    #[test]
    fn written_paths_are_found() {
        let source = r#"
            @config "../a.js"; require('./b') `./c.ts` import x from "pkg"
            content: ["./src/**/*.html", './x{a,b}.js'] "./unclosed
        "#;
        let found: Vec<_> = mentioned(source).collect();
        assert_eq!(found, ["../a.js", "./b", "./c.ts"]);
        assert_eq!(normal(Path::new("/a/./b/../../c")), Path::new("/c"));
    }
}
