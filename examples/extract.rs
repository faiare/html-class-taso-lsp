//! Tailwind の入口から抽出した一覧の、クラスの数・ハッシュ・バリアントの数を書き出す。
//!
//! `cargo run --release --example extract -- [--names] <入口>...`
//!
//! ハッシュは Node.js の結果との照合に使う。`--names` は、名前そのものを 1 行ずつ書き出す。

use std::env;
use std::path::Path;
use std::process::ExitCode;

use html_class_taso_lsp::tailwind::extract;

fn main() -> ExitCode {
    let mut code = ExitCode::SUCCESS;
    let (options, entries): (Vec<_>, Vec<_>) = env::args()
        .skip(1)
        .partition(|argument| argument == "--names");
    for entry in entries {
        match extract(Path::new(&entry)) {
            Ok(catalog) if options.is_empty() => {
                let units = catalog.classes.iter().flat_map(|name| name.encode_utf16());
                let hash = units.fold(0_i32, |hash, unit| {
                    hash.wrapping_mul(31).wrapping_add(i32::from(unit))
                });
                let (classes, variants) = (catalog.classes.len(), catalog.variants.len());
                println!("{classes} {hash} {variants}");
            }
            Ok(catalog) => catalog.classes.iter().for_each(|name| println!("{name}")),
            Err(failure) => {
                eprintln!("{entry}: {failure}");
                code = ExitCode::FAILURE;
            }
        }
    }
    code
}
