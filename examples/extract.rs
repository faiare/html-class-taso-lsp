//! Tailwind の入口から抽出した一覧の、クラスの数・ハッシュ・バリアントの数を書き出す。
//!
//! `cargo run --release --example extract -- [--names | --json | --files] [--server=<実行ファイル>] <入口>...`
//!
//! `--names` はクラスの名前を 1 行ずつ、`--json` はすべての項目を JSON で、`--files` は変わったら抽出し直す
//! ファイルを書き出す。JSON は、`tools/oracle/tailwind/` で Node.js の結果との照合に使う。`--server` があれば、
//! サーバーと同じように、その子プロセスの中で抽出する。

use std::env;
use std::path::Path;
use std::process::ExitCode;

use html_class_taso_lsp::log;
use html_class_taso_lsp::tailwind::{Catalog, Worker, extract};
use serde_json::json;

fn main() -> ExitCode {
    let mut code = ExitCode::SUCCESS;
    let (options, entries): (Vec<_>, Vec<_>) = env::args()
        .skip(1)
        .partition(|argument| argument.starts_with("--"));
    let mut servers = options.iter();
    let worker = servers.find_map(|option| option.strip_prefix("--server=").map(Worker::new));
    let mut options = options.iter().map(String::as_str);
    let option = options.find(|option| !option.starts_with("--server="));
    for entry in entries {
        let path = Path::new(&entry);
        let result = match &worker {
            Some(worker) => worker.extract(path),
            None => extract(path),
        };
        match result {
            Ok(catalog) => write(&catalog, option),
            Err(failure) => {
                eprintln!("{entry}: {failure}");
                code = ExitCode::FAILURE;
            }
        }
    }
    log::finish();
    code
}

fn write(catalog: &Catalog, option: Option<&str>) {
    match option {
        Some("--names") => catalog.classes.iter().for_each(|name| println!("{name}")),
        Some("--files") => {
            let files = catalog.files.iter();
            files.for_each(|file| println!("{}", file.display()));
        }
        Some("--json") => println!("{}", to_json(catalog)),
        _ => {
            let units = catalog.classes.iter().flat_map(|name| name.encode_utf16());
            let hash = units.fold(0_i32, |hash, unit| {
                hash.wrapping_mul(31).wrapping_add(i32::from(unit))
            });
            let (classes, variants) = (catalog.classes.len(), catalog.variants.len());
            println!("{classes} {hash} {variants}");
        }
    }
}

fn to_json(catalog: &Catalog) -> serde_json::Value {
    let modifiers = catalog.modifiers.iter();
    let modifiers: Vec<_> = modifiers
        .map(|group| json!({"classes": group.classes, "values": group.values}))
        .collect();
    let variants = catalog.variants.iter();
    let variants: Vec<_> = variants
        .map(|variant| {
            json!({
                "name": variant.name,
                "isArbitrary": variant.is_arbitrary,
                "hasDash": variant.has_dash,
                "values": variant.values,
            })
        })
        .collect();
    json!({
        "version": catalog.version,
        "prefix": catalog.prefix,
        "classes": catalog.classes,
        "modifiers": modifiers,
        "variants": variants,
    })
}
