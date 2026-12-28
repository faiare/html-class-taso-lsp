//! `Cargo.toml` の、手で揃えておくもの。

use std::collections::BTreeSet;

/// `[profile.release.package]` の並びが、使っている oxc のクレートと同じか。
///
/// 名前をまとめて指定する書き方がない。抜けていても動くが、実行ファイルが大きくなる。
#[test]
fn every_oxc_crate_is_optimized_for_size() {
    // 手続きマクロは、実行ファイルに入らない。
    const MACROS: &str = "oxc_ast_macros";
    let lock = include_str!("../Cargo.lock").lines();
    let used: BTreeSet<&str> = lock
        .filter_map(|line| line.strip_prefix("name = \"")?.strip_suffix('"'))
        .filter(|name| name.starts_with("oxc") && *name != MACROS)
        .collect();
    assert!(used.contains("oxc_parser"), "{used:?}");

    let mut manifest = include_str!("../Cargo.toml").lines();
    assert!(manifest.any(|line| line == "[profile.release.package]"));
    let listed: BTreeSet<&str> = manifest
        .take_while(|line| !line.starts_with('['))
        .filter_map(|line| line.strip_suffix(" = { opt-level = \"z\" }"))
        .collect();
    assert_eq!(listed, used);
}
