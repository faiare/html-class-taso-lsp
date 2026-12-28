//! JavaScript と TypeScript の構文の、QuickJS に任せられない所。

use std::path::Path;
use std::thread;

use oxc_allocator::Allocator;
use oxc_codegen::{Codegen, CodegenOptions};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{TransformOptions, Transformer};

/// oxc の再帰の深さには上限がなく、スタックがあふれると、プロセスごと落ちる。入れ子は長さより深くは
/// ならないので、長さに比べて十分なスタックで動かす。使わない分は、メモリを取らない。
/// いちばん使う入れ子（閉じない `type T=[[…`）の実測は、1 バイトあたり 1,600 バイトに満たない。
const STACK_PER_BYTE: usize = 2 << 10;
const MIN_STACK: usize = 1 << 20;
/// 使い切るほど深い入れ子は、書かれたプログラムにはない。あふれても、落ちるのは子プロセスだけ。
const MAX_STACK: usize = 512 << 20;

fn on_deep_stack<T: Send>(
    path: &str,
    source: &str,
    work: impl FnOnce() -> T + Send,
) -> Result<T, String> {
    let stack = MAX_STACK.min(MIN_STACK + source.len() * STACK_PER_BYTE);
    thread::scope(|scope| {
        let run = thread::Builder::new()
            .name("oxc".into())
            .stack_size(stack)
            .spawn_scoped(scope, work)
            .map_err(|error| format!("{path}: cannot convert: {error}"))?;
        run.join()
            .map_err(|_| format!("{path}: the conversion panicked"))
    })
}

fn kind_of(path: &str) -> SourceType {
    SourceType::from_path(path).unwrap_or_default()
}

/// `import` と `export` が読み込むもの。書かれた順で、重ならない。どちらも使っていなければ `None`。
///
/// 中身は、[`strip`] を済ませた JavaScript。
pub fn imports(path: &str, source: &str) -> Result<Option<Vec<String>>, String> {
    on_deep_stack(path, source, || {
        let allocator = Allocator::default();
        let options = ParseOptions {
            build_module_record: true,
            ..ParseOptions::default()
        };
        let parsed = Parser::new(&allocator, source, SourceType::mjs())
            .with_options(options)
            .parse();
        let error = parsed.diagnostics.first().filter(|_| parsed.fatal_error);
        if let Some(error) = error {
            return Err(explain(path, source, error));
        }
        let Some(record) = parsed.module_record else {
            return Err(format!("{path}: cannot find what it imports"));
        };
        if !record.has_module_syntax && record.import_metas.is_empty() {
            return Ok(None);
        }
        let mut found: Vec<_> = record
            .requested_modules
            .iter()
            .filter_map(|(name, places)| Some((places.first()?.statement_span.start, name)))
            .collect();
        found.sort_unstable_by_key(|(start, _)| *start);
        let found = found.into_iter().map(|(_, name)| name.to_string());
        Ok(Some(found.collect()))
    })?
}

/// 場所を付けた文。
fn explain(path: &str, source: &str, error: &OxcDiagnostic) -> String {
    let start = error.labels.iter().next().map_or(0, |label| label.offset());
    let before = source.bytes().take(start as usize);
    let line = before.filter(|byte| *byte == b'\n').count() + 1;
    format!("{path}:{line}: {error}")
}

/// 型を除いたもの。失敗の理由には、場所が付く。
pub fn strip(path: &str, source: &str) -> Result<String, String> {
    on_deep_stack(path, source, || {
        let allocator = Allocator::default();
        let parsed = Parser::new(&allocator, source, kind_of(path)).parse();
        if let Some(error) = parsed.diagnostics.first() {
            return Err(explain(path, source, error));
        }
        let mut program = parsed.program;
        let built = SemanticBuilder::new().with_enum_eval(true).build(&program);
        let scoping = built.semantic.into_scoping();
        Transformer::new(&allocator, Path::new(path), &TransformOptions::default())
            .build_with_scoping(scoping, &mut program);
        // 字下げをすると、入れ子の深さの 2 乗の大きさになる。
        let options = CodegenOptions {
            indent_width: 0,
            ..CodegenOptions::default()
        };
        Ok(Codegen::new().with_options(options).build(&program).code)
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_are_listed_once_in_order() {
        let source = "import b from 'b'; import 'a'; export * from 'c'; import { x } from 'b';";
        let expected = ["b", "a", "c"].map(str::to_owned).to_vec();
        assert_eq!(imports("a.js", source), Ok(Some(expected)));
        assert_eq!(imports("a.js", "import.meta.url"), Ok(Some(Vec::new())));
        assert_eq!(imports("a.js", "import('a'); 'import b'"), Ok(None));
        let error = imports("a.js", "import a from 'a';\nlet = ;").unwrap_err();
        assert!(error.starts_with("a.js:2: "), "{error}");
    }

    #[test]
    fn types_are_removed() {
        let source =
            "import type { A } from 'a';\nconst x: A = <A>1;\nenum E { B = 2 }\nexport = [x, E.B]";
        let code = strip("a.ts", source).unwrap();
        assert!(code.contains("module.exports = [x"), "{code}");
        assert!(!code.contains("'a'") && !code.contains("\"a\""), "{code}");
        let error = strip("a.ts", "let a;\nlet b: = 1;").unwrap_err();
        assert!(error.starts_with("a.ts:2: "), "{error}");
    }

    #[test]
    fn enums_are_the_same_as_typescript_makes_them() {
        let source = "enum E { A = 1 << 2, B, C = A | B, D = 'x', F = D, G = `${D}y` }";
        let code = strip("a.ts", source).unwrap();
        assert!(code.contains(r#"E["B"] = 5"#), "{code}");
        // 文字列の項目には、値から名前を引くものがない。
        assert!(code.contains("\nE[\"F\"] = \"x\";"), "{code}");
        assert!(code.contains("\nE[\"G\"] = \"xy\";"), "{code}");
    }

    #[test]
    fn large_files_are_converted() {
        let line = "export const a: number = 1;\n";
        let source = line.repeat(1 + MAX_STACK / STACK_PER_BYTE / line.len());
        // 同じ名前なので誤りになるが、終わりまで読む。
        let error = strip("a.ts", &source).unwrap_err();
        assert!(error.starts_with("a.ts:"), "{error}");
        assert!(imports("a.js", &"f();\n".repeat(source.len() / 5)).is_ok());
    }
}
