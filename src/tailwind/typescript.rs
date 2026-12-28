//! TypeScript の設定とプラグインを、JavaScript にする。

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_codegen::Codegen;
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{TransformOptions, Transformer};

/// `import` か `export` を使っているか。
pub fn is_module(path: &str, source: &str) -> bool {
    let allocator = Allocator::default();
    let kind = SourceType::from_path(path).unwrap_or_default();
    let options = ParseOptions {
        build_module_record: true,
        ..ParseOptions::default()
    };
    let parsed = Parser::new(&allocator, source, kind.with_module(true))
        .with_options(options)
        .parse();
    let record = parsed.module_record;
    record.is_some_and(|record| record.has_module_syntax)
}

/// 型を除いたもの。
pub fn strip(path: &str, source: &str) -> String {
    let allocator = Allocator::default();
    let kind = SourceType::from_path(path).unwrap_or_default();
    let mut program = Parser::new(&allocator, source, kind).parse().program;
    let built = SemanticBuilder::new().with_enum_eval(true).build(&program);
    let scoping = built.semantic.into_scoping();
    let options = TransformOptions::default();
    Transformer::new(&allocator, Path::new(path), &options)
        .build_with_scoping(scoping, &mut program);
    Codegen::new().build(&program).code
}
