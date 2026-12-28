//! 標準入力の 1 行ごとの JSON（`[拡張子, 内容]`）から見つけた、クラス名の書かれた範囲を、1 行ずつ JSON で
//! 書き出す。範囲はバイトで数え、`[範囲, 式の範囲の配列, 1 つの名前だけか]` の配列にする。
//!
//! TypeScript などの構文木との突き合わせ（`tools/oracle/classes/compare.mjs`）に使う。

use std::io::{self, BufWriter, Write};
use std::path::Path;

use html_class_taso_lsp::classes::{self, Shape};
use html_class_taso_lsp::language::Language;
use html_class_taso_lsp::text::TextRange;

fn main() -> io::Result<()> {
    let pair = |range: &TextRange| [range.start, range.end];
    let mut output = BufWriter::new(io::stdout().lock());
    for line in io::stdin().lines() {
        let (extension, source): (String, String) = serde_json::from_str(&line?)?;
        let lists = match Language::of(Path::new(&format!("a.{extension}"))) {
            Some(Language::Host(host)) => classes::lists(&source, host),
            _ => Vec::new(),
        };
        let lists = lists.iter().map(|list| {
            let holes: Vec<_> = list.holes.iter().map(pair).collect();
            (pair(&list.range), holes, list.shape == Shape::Name)
        });
        let lists = lists.collect::<Vec<_>>();
        writeln!(output, "{}", serde_json::json!(lists))?;
    }
    output.flush()
}
