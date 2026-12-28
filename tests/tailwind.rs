//! 偽の Tailwind（`tests/fixtures/tailwind/`）を入れたプロジェクトからの、抽出の試験。
//!
//! 本物との照合は `tools/oracle/tailwind/` にある。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use html_class_taso_lsp::language::Syntax;
use html_class_taso_lsp::styles::{self, Sheet};
use html_class_taso_lsp::tailwind::{Catalog, Failure, entries, extract};

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

fn install(version: &str, directory: &Path) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tailwind");
    copy(&fixtures.join(version), &directory.join("tailwindcss"));
}

/// `files` と、偽の Tailwind `version`（`three` か `four`）だけのプロジェクト。
fn project(name: &str, version: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("tailwind")
        .join(name);
    if root.exists() {
        fs::remove_dir_all(&root).unwrap();
    }
    install(version, &root.join("node_modules"));
    write(&root.join("package.json"), "{}");
    for (path, text) in files {
        write(&root.join(path), text);
    }
    root
}

fn classes(root: &Path, entry: &str) -> Vec<String> {
    names(&extract(&root.join(entry)).unwrap())
}

fn names(catalog: &Catalog) -> Vec<String> {
    catalog.classes.iter().map(ToString::to_string).collect()
}

fn failure(root: &Path, entry: &str) -> String {
    match extract(&root.join(entry)) {
        Err(Failure::Broken(cause)) => cause,
        other => panic!("{other:?}"),
    }
}

/// クラス `name` を足すプラグインの式。
fn adding(name: &str) -> String {
    format!("({{ addUtilities }}) => addUtilities({{ '.{name}': {{}} }})")
}

#[test]
fn both_versions_give_the_same_shape() {
    let config = "module.exports = { prefix: 'tw-', colors: { red: 1, blue: 1 }, plugins: [a => a.addUtilities({ '.x': {} })] }";
    let root = project("shape-3", "three", &[("tailwind.config.js", config)]);
    let catalog = extract(&root.join("tailwind.config.js")).unwrap();
    assert_eq!(catalog.version, "3.9.0");
    assert_eq!(names(&catalog), ["tw-bg-red", "tw-bg-blue", "tw-x"]);
    assert_eq!(catalog.prefix, None);
    assert_eq!(catalog.modifiers.len(), 1);
    assert_eq!(catalog.modifiers[0].classes, [0, 1]);
    assert_eq!(*catalog.modifiers[0].values, ["50".into(), "100".into()]);
    assert_eq!(&*catalog.variants[0].name, "hover");

    let css = "\u{feff}@import \"tailwindcss\" prefix(tw);\r\n@class own;\r\n";
    let root = project("shape-4", "four", &[("app.css", css)]);
    let catalog = extract(&root.join("app.css")).unwrap();
    assert_eq!(catalog.version, "4.9.0");
    assert_eq!(names(&catalog), ["flex", "own"]);
    assert_eq!(catalog.prefix.as_deref(), Some("tw"));
    assert_eq!(catalog.modifiers, []);
}

#[test]
fn the_other_versions_entry_is_not_used() {
    let files = [
        ("tailwind.config.js", "throw 1"),
        ("app.css", "@import \"tailwindcss\";"),
    ];
    let root = project("unused-3", "three", &files);
    assert_eq!(extract(&root.join("app.css")), Err(Failure::NotUsed));
    let root = project("unused-4", "four", &files);
    assert_eq!(
        extract(&root.join("tailwind.config.js")),
        Err(Failure::NotUsed)
    );
}

#[test]
fn configurations_are_read_in_every_module_format() {
    let esm = "import { one } from './one.mjs';\nimport two from './two.cjs';\nexport default { plugins: [one, two] };";
    let mixed = "import one from './inner';\nconst two = require('./two.cjs');\nexport default { plugins: [one, two], dir: __dirname };";
    let typed = "import type { Config } from 'nowhere';\nimport one from './inner.js';\nenum Kind { A = 'two' }\nexport default { plugins: [one, a => a.addUtilities({ [`.${Kind.A}`]: {} })] } satisfies Config;";
    let written = "import one from './inner';\nmodule.exports = { plugins: [one, require('./two.cjs')] } as const;";
    let assigned =
        "import one = require('./one.cjs');\nexport = { plugins: [one, require('./two.cjs')] };";
    let awaited = "const { one } = await import('./one.mjs');\nconst { default: two } = await import('./two.cjs');\nawait new Promise(done => setTimeout(done, 60_000));\nexport default { plugins: [one, two] };";
    // Node.js は `type` を見て断るが、Tailwind は jiti で読み直すので動く。
    let mismatched = "module.exports = { plugins: [require('./one.cjs'), require('./two.cjs')] };";
    let one = adding("one");
    let two = adding("two");
    let (one_mjs, one_cjs) = (
        format!("export const one = {one};"),
        format!("module.exports = {one};"),
    );
    let (two_cjs, inner) = (
        format!("module.exports = {two};"),
        format!("export default {one};"),
    );
    for (name, config) in [
        ("tailwind.config.mjs", esm),
        ("tailwind.config.js", esm),
        ("tailwind.config.js", mixed),
        ("tailwind.config.ts", mixed),
        ("tailwind.config.ts", typed),
        ("tailwind.config.mts", typed),
        ("tailwind.config.ts", written),
        ("tailwind.config.cts", assigned),
        ("tailwind.config.mjs", awaited),
        ("tailwind.config.js", mismatched),
    ] {
        let files = [
            (name, config),
            ("package.json", r#"{ "type": "module" }"#),
            ("one.mjs", &one_mjs),
            ("one.cjs", &one_cjs),
            ("two.cjs", &two_cjs),
            ("inner.ts", &inner),
        ];
        let root = project("formats", "three", &files);
        assert_eq!(classes(&root, name), ["one", "two"], "{config}");
    }
}

#[test]
fn commonjs_requires_ecmascript_modules() {
    let package = r#"{ "name": "esm", "type": "module", "exports": "./index.js" }"#;
    let index = format!(
        "import helper from './helper.cjs';\nexport default {};\nexport const extra = helper;",
        adding("esm")
    );
    let helper = "module.exports = require('./deep.mjs').deep;";
    let deep = format!("export const deep = {};", adding("deep"));
    let config =
        "const { extra } = require('esm');\nmodule.exports = { plugins: [require('esm'), extra] };";
    let root = project(
        "require-esm",
        "three",
        &[
            ("node_modules/esm/package.json", package),
            ("node_modules/esm/index.js", &index),
            ("node_modules/esm/helper.cjs", helper),
            ("node_modules/esm/deep.mjs", &deep),
            ("tailwind.config.js", config),
        ],
    );
    assert_eq!(classes(&root, "tailwind.config.js"), ["esm", "deep"]);
}

#[test]
fn cycles_between_module_formats_fail_without_harm() {
    // 途中の ESM を CommonJS から読む。QuickJS に任せると、中の状態が壊れる。
    let files = [
        (
            "tailwind.config.mjs",
            "import './a.cjs';\nexport default {};",
        ),
        ("a.cjs", "require('./b.mjs');"),
        (
            "b.mjs",
            "import './a.cjs';\nimport './tailwind.config.mjs';",
        ),
        (
            "late.mjs",
            "import { createRequire } from 'module';\nimport './c.mjs';\ncreateRequire(import.meta.url)('./back.cjs');",
        ),
        ("c.mjs", "import './late.mjs';"),
        ("back.cjs", "require('./c.mjs');"),
        ("app.css", "@import \"tailwindcss\";"),
    ];
    let root = project("cycles", "three", &files);
    assert!(failure(&root, "tailwind.config.mjs").contains("in a cycle"));
    fs::rename(root.join("late.mjs"), root.join("tailwind.config.late.mjs")).unwrap();
    write(&root.join("c.mjs"), "import './tailwind.config.late.mjs';");
    assert!(failure(&root, "tailwind.config.late.mjs").contains("in a cycle"));
    // ESM どうしと、CommonJS どうしの輪は、ふつうに動く。
    write(
        &root.join("x.mjs"),
        "import { y } from './y.mjs';\nexport const x = () => y;\nexport default { plugins: [], colors: { [x()]: 1 } };",
    );
    write(
        &root.join("y.mjs"),
        "import { x } from './x.mjs';\nexport const y = typeof x;",
    );
    fs::write(
        root.join("tailwind.config.mjs"),
        "export { default } from './x.mjs';",
    )
    .unwrap();
    // `x` は、まだ値がない。
    assert!(failure(&root, "tailwind.config.mjs").contains("ReferenceError"));
    write(
        &root.join("y.mjs"),
        "import { x } from './x.mjs';\nexport const y = 'y'; export { x };",
    );
    assert_eq!(classes(&root, "tailwind.config.mjs"), ["bg-y"]);
}

#[test]
fn packages_are_resolved_as_node_does() {
    let package = r##"{
        "name": "kit",
        "exports": {
            "./plugins/*": { "import": "./esm/*.mjs", "require": "./cjs/*.js" },
            "./plugins/special": ["./cjs/two.js"],
            "./hidden/*": null
        },
        "imports": { "#own": { "node": "./cjs/three.js" } }
    }"##;
    let css = "@import \"tailwindcss/theme\";\n@import \"kit-css\";\n@import \"local.css\";\n@plugin \"kit/plugins/one\";\n@plugin \"kit/plugins/special\";\n@plugin \"./cjs\";";
    let root = project(
        "resolution",
        "four",
        &[
            ("node_modules/kit/package.json", package),
            (
                "node_modules/kit/esm/one.mjs",
                &format!("export default {}", adding("one")),
            ),
            (
                "node_modules/kit/cjs/one.js",
                "throw new Error('the wrong condition')",
            ),
            (
                "node_modules/kit/cjs/two.js",
                "module.exports = require('#own')",
            ),
            (
                "node_modules/kit/cjs/three.js",
                &format!("module.exports = {}", adding("three")),
            ),
            (
                "node_modules/kit-css/package.json",
                r#"{ "exports": { ".": { "style": "./main.css", "default": "./no.js" } } }"#,
            ),
            ("node_modules/kit-css/main.css", "@class kit;"),
            ("packages/app/src/local.css", "@class local;"),
            (
                "packages/app/src/cjs/index.js",
                "module.exports = require('kit/plugins/one2')",
            ),
            (
                "node_modules/kit/cjs/one2.js",
                &format!("module.exports = {}", adding("four")),
            ),
            // 上の `node_modules` を使う。
            ("packages/app/src/app.css", css),
        ],
    );
    let found = classes(&root, "packages/app/src/app.css");
    assert_eq!(found, ["theme", "kit", "local", "one", "three", "four"]);
}

#[cfg(unix)]
#[test]
fn linked_packages_are_resolved_from_where_they_are() {
    use std::os::unix::fs::symlink;
    let config = "module.exports = { plugins: [require('ui'), require('preset')] }";
    let root = project(
        "links",
        "three",
        &[
            ("app/tailwind.config.js", config),
            ("ui/package.json", r#"{ "name": "ui", "main": "src" }"#),
            (
                "ui/src/index.ts",
                &format!("export default {}", adding("ui")),
            ),
            // pnpm の置き方。依存は、実際の場所の隣にある。
            (
                "node_modules/.pnpm/preset@1/node_modules/preset/index.js",
                "module.exports = require('inner')",
            ),
            (
                "node_modules/.pnpm/preset@1/node_modules/inner/index.js",
                &format!("module.exports = {}", adding("inner")),
            ),
        ],
    );
    fs::create_dir_all(root.join("app/node_modules")).unwrap();
    symlink(root.join("ui"), root.join("app/node_modules/ui")).unwrap();
    symlink(
        "../../node_modules/.pnpm/preset@1/node_modules/preset",
        root.join("app/node_modules/preset"),
    )
    .unwrap();
    let linked = root.with_file_name("links-linked");
    fs::remove_file(&linked).ok();
    symlink(&root, &linked).unwrap();

    let catalog = extract(&linked.join("app/tailwind.config.js")).unwrap();
    assert_eq!(names(&catalog), ["ui", "inner"]);
    // 入口と同じ書き方のパスで、`node_modules` の中のものは、Tailwind の版だけ。
    let expected = [
        "app/tailwind.config.js",
        "node_modules/tailwindcss/package.json",
        "package.json",
        "ui/package.json",
        "ui/src/index.ts",
    ];
    assert_eq!(catalog.files, expected.map(|path| linked.join(path)));
}

#[test]
fn every_file_read_by_the_configuration_is_reported() {
    let css = "@import \"tailwindcss\";\n@import \"./theme.css\";\n@plugin \"./plugin.mjs\";\n@config \"./old.config.ts\";";
    let plugin = "import { readFileSync } from 'node:fs';\nimport { dirname, join } from 'node:path';\nimport { fileURLToPath } from 'node:url';\nconst here = dirname(fileURLToPath(import.meta.url));\nconst names = JSON.parse(readFileSync(join(here, 'names.json'), 'utf8'));\nconst more = JSON.parse(readFileSync(new URL('./data/more names.json', import.meta.url)));\nexport default a => a.addUtilities(Object.fromEntries([...names, ...more].map(name => ['.' + name, {}])));";
    let root = project(
        "files",
        "four",
        &[
            ("src/app.css", css),
            ("src/theme.css", "@class themed;"),
            ("src/plugin.mjs", plugin),
            ("src/names.json", "[\"named\"]"),
            ("src/data/more names.json", "[\"あ\"]"),
            (
                "src/old.config.ts",
                "import { utilities } from './shared';\nexport default { utilities };",
            ),
            (
                "src/shared.ts",
                "export const utilities: object = { '.old': {} };",
            ),
        ],
    );
    let catalog = extract(&root.join("src/app.css")).unwrap();
    assert_eq!(names(&catalog), ["flex", "themed", "named", "あ", "old"]);
    let found: BTreeSet<_> = catalog.files.into_iter().collect();
    let expected = [
        "node_modules/tailwindcss/package.json",
        "package.json",
        "src/app.css",
        "src/data/more names.json",
        "src/names.json",
        "src/old.config.ts",
        "src/plugin.mjs",
        "src/shared.ts",
        "src/theme.css",
    ];
    assert_eq!(found, expected.iter().map(|path| root.join(path)).collect());
}

#[test]
fn failures_say_what_to_fix() {
    let root = project(
        "failures",
        "three",
        &[
            (
                "a/tailwind.config.js",
                "module.exports = {\n  plugins: [require('gone')],\n};",
            ),
            (
                "b/tailwind.config.js",
                "\n\nthrow new TypeError('no theme');",
            ),
            (
                "c/tailwind.config.ts",
                "export default {\n  a: 1,\n  b: ,\n};",
            ),
            (
                "d/tailwind.config.js",
                "module.exports = {\n  plugins: [,\n",
            ),
            (
                "e/tailwind.config.js",
                "require('child_process').execSync('ls');",
            ),
            (
                "f/tailwind.config.js",
                "require('fs').writeFileSync('x', 'y');",
            ),
            ("g/tailwind.config.js", "throw null;"),
            ("h/tailwind.config.js", "process.exit(3);"),
            ("i/tailwind.config.js", "require('./addon.node');"),
            ("i/addon.node", ""),
            ("j/tailwind.config.js", "require('./broken.json');"),
            ("j/broken.json", "{"),
        ],
    );
    for (directory, parts) in [
        (
            "a",
            &["cannot find 'gone' from ", "/a", "tailwind.config.js:2"][..],
        ),
        ("b", &["TypeError: no theme", "tailwind.config.js:3"]),
        ("c", &["tailwind.config.ts:3: "]),
        ("d", &["SyntaxError", "tailwind.config.js"]),
        ("e", &["child_process.execSync() is not available"]),
        ("f", &["fs.writeFileSync() is not available"]),
        ("g", &["threw null"]),
        ("h", &["process.exit(3) was called"]),
        ("i", &["addon.node: native add-ons cannot be loaded"]),
        ("j", &["broken.json: "]),
    ] {
        let entry = if directory == "c" {
            "tailwind.config.ts"
        } else {
            "tailwind.config.js"
        };
        let cause = failure(&root, &format!("{directory}/{entry}"));
        for part in parts {
            assert!(cause.contains(part), "{directory}: {cause}");
        }
    }
    assert!(!root.join("x").exists() && !root.join("f/x").exists());
    assert!(!failure(&root, "none/tailwind.config.js").is_empty());
}

#[test]
fn a_missing_installation_is_explained() {
    // 上のディレクトリの `node_modules` を見つけないように、リポジトリの外に置く。
    let root = std::env::temp_dir().join(format!("html-class-taso-lsp-{}", std::process::id()));
    write(&root.join("tailwind.config.js"), "module.exports = {}");
    let cause = failure(&root, "tailwind.config.js");
    assert!(cause.contains("Tailwind CSS is not installed"), "{cause}");
    write(&root.join(".pnp.cjs"), "");
    let cause = failure(&root, "tailwind.config.js");
    assert!(cause.contains("nodeLinker: node-modules"), "{cause}");
    let old = r#"{ "name": "tailwindcss", "version": "2.2.19" }"#;
    write(&root.join("node_modules/tailwindcss/package.json"), old);
    let cause = failure(&root, "tailwind.config.js");
    assert!(cause.contains("2.2.19 is not supported"), "{cause}");
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn what_cannot_be_loaded_is_left_out_of_a_stylesheet() {
    let css = "@import \"tailwindcss\";\n@import \"@/alias.css\";\n@plugin \"gone\";\n@plugin \"./bad.js\";\n@config \"./gone.js\";\n@class own;";
    let root = project(
        "left-out",
        "four",
        &[("app.css", css), ("bad.js", "throw new Error('bad')")],
    );
    assert_eq!(classes(&root, "app.css"), ["flex", "own"]);
}

#[test]
fn tailwind_is_found_through_its_build_tool() {
    let root = project(
        "tool",
        "four",
        &[
            ("app.css", "@import \"tailwindcss\";"),
            ("node_modules/@tailwindcss/vite/index.js", ""),
        ],
    );
    let inner = root.join("node_modules/@tailwindcss/vite/node_modules");
    fs::create_dir_all(&inner).unwrap();
    fs::rename(
        root.join("node_modules/tailwindcss"),
        inner.join("tailwindcss"),
    )
    .unwrap();
    assert_eq!(classes(&root, "app.css"), ["flex"]);
}

#[test]
fn the_environment_is_not_shown() {
    let config = "const names = [...Object.keys(process.env), typeof fetch, typeof WebSocket, typeof std];\nmodule.exports = { plugins: [a => names.forEach(name => a.addUtilities({ ['.' + name]: {} }))] };";
    let root = project("environment", "three", &[("tailwind.config.js", config)]);
    let found = classes(&root, "tailwind.config.js");
    assert_eq!(found, ["NODE_ENV", "undefined", "undefined", "undefined"]);
}

#[test]
fn entries_are_the_stylesheets_that_nothing_imports() {
    let found = |files: &[(&str, &str)]| {
        let read = |text| styles::read(text, Syntax::Css);
        let sheets: Vec<(&Path, Sheet)> = files
            .iter()
            .map(|(path, text)| (Path::new(path), read(text)))
            .collect();
        let found = entries(sheets.iter().map(|(path, sheet)| (*path, sheet)), |_, _| {
            None
        });
        found
            .iter()
            .map(|path| path.to_str().unwrap().replace('\\', "/"))
            .collect::<Vec<_>>()
    };
    let tailwind = "@import \"tailwindcss\" source(none) prefix(tw);";
    assert_eq!(
        found(&[("a/app.css", tailwind), ("a/plain.css", ".a {}")]),
        ["a/app.css"]
    );
    let parts =
        "@import \"tailwindcss/theme.css\" layer(theme);\n@import \"tailwindcss/utilities\";";
    assert_eq!(found(&[("a.css", parts)]), ["a.css"]);
    for text in [
        "@import \"tailwindcss/preflight.css\";",
        "@import \"tailwindcss-animate\";",
        "@reference \"tailwindcss\";",
    ] {
        assert_eq!(found(&[("a.css", text)]), [""; 0], "{text}");
    }
    // 読み込む側だけが入口になる。
    let layered = [
        (
            "s/main.css",
            "@import \"./base/index.css\";\n@import '../s/theme';",
        ),
        ("s/base/index.css", "@import \"../tw.css\";"),
        ("s/tw.css", tailwind),
        ("s/theme.css", "@theme {}"),
        ("s/other.css", "@import \"tw.css\";"),
        ("tailwind.config.ts", ""),
        ("s/x.scss", tailwind),
    ];
    assert_eq!(
        found(&layered),
        ["s/main.css", "s/other.css", "tailwind.config.ts"]
    );
    // 輪になっていても、どれかは入口になる。
    let cycle = [
        ("a.css", "@import \"./b.css\";"),
        ("b.css", "@import \"tailwindcss\";\n@import \"./c.css\";"),
        ("c.css", "@import \"./a.css\";\n@import \"./b.css\";"),
    ];
    assert_eq!(found(&cycle), ["b.css"]);
    assert_eq!(
        found(&[("a.css", "@import \"tailwindcss\";\n@import \"./a.css\";")]),
        ["a.css"]
    );
    // 深いつながりでも、2 乗の時間をかけない。
    let many: Vec<_> = (0..20_000)
        .map(|at| {
            (
                format!("{at}.css"),
                format!("@import \"tailwindcss\";\n@import \"./{}.css\";", at + 1),
            )
        })
        .collect();
    let many: Vec<_> = many.iter().map(|(path, text)| (&**path, &**text)).collect();
    assert_eq!(found(&many), ["0.css"]);
}
