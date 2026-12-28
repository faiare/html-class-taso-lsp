//! スタイルシートの宣言するクラスと、読み込むファイルを書き出す。
//!
//! `cargo run --release --example sheets -- [--repeat=<回数>] <ファイル>...`
//!
//! ファイルごとに、クラスの数・読み込むファイルの数・パスを書き出す。`--repeat` は、計測のために、同じものを
//! 何度も読む。
//!
//! `--json` なら、標準入力の `[[書き方, 内容], …]`（書き方は `css`・`scss`・`less`）のそれぞれを、JSON で
//! 書き出す。範囲はバイトで数える。突き合わせの道具（`tools/oracle/styles/`）に使う。

use std::env;
use std::io;
use std::path::Path;
use std::process::ExitCode;

use html_class_taso_lsp::language::{Host, Language, Syntax};
use html_class_taso_lsp::project;
use html_class_taso_lsp::styles::{Class, Sheet, embedded, read};
use html_class_taso_lsp::text::TextRange;
use serde_json::{Value, json};

fn main() -> ExitCode {
    let (options, paths): (Vec<_>, Vec<_>) = env::args()
        .skip(1)
        .partition(|argument| argument.starts_with("--"));
    if options.iter().any(|option| option == "--json") {
        return write_json();
    }
    let repeat = options
        .iter()
        .find_map(|option| option.strip_prefix("--repeat=")?.parse().ok())
        .unwrap_or(1);
    let mut code = ExitCode::SUCCESS;
    for path in paths {
        let path = Path::new(&path);
        let (Some(language), Some(source)) = (Language::of(path), project::read(path)) else {
            eprintln!("cannot read {}", path.display());
            code = ExitCode::FAILURE;
            continue;
        };
        let mut sheet = Sheet::default();
        for _ in 0..repeat {
            sheet = match language {
                Language::Style(syntax) => read(&source, syntax),
                Language::Host(host) => Sheet {
                    classes: classes(&source, host),
                    imports: Vec::new(),
                },
            };
        }
        let (classes, imports) = (sheet.classes.len(), sheet.imports.len());
        println!("{classes} {imports} {}", path.display());
    }
    code
}

/// `<style>` の宣言する、`class` に書けるクラス。
fn classes(source: &str, host: Host) -> Vec<Class> {
    let styles = embedded(source, host).into_iter();
    let styles = styles.filter(|style| !style.block.is_module);
    styles
        .flat_map(|style| style.sheet.classes.clone())
        .collect()
}

fn write_json() -> ExitCode {
    let sources: Vec<(String, String)> = match serde_json::from_reader(io::stdin().lock()) {
        Ok(sources) => sources,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let pair = |range: TextRange| [range.start, range.end];
    let sheets = sources.iter().map(|(syntax, source)| {
        let syntax = match syntax.as_str() {
            "scss" => Syntax::Scss,
            "less" => Syntax::Less,
            _ => Syntax::Css,
        };
        let sheet = read(source, syntax);
        let classes = sheet.classes.iter();
        let classes = classes.map(|class| json!([class.name, pair(class.range), pair(class.rule)]));
        let imports = sheet.imports.iter();
        let imports = imports.map(|import| json!([import.target, pair(import.range)]));
        json!({
            "classes": classes.collect::<Vec<_>>(),
            "imports": imports.collect::<Vec<_>>(),
        })
    });
    println!("{}", Value::from(sheets.collect::<Vec<_>>()));
    ExitCode::SUCCESS
}
