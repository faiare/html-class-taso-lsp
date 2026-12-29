//! 索引と補完を、サーバーを通さずに確かめるための道具。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use html_class_taso_lsp::completion::{Found, complete};
use html_class_taso_lsp::folders::Folders;
use html_class_taso_lsp::index::{Index, Summary};
use html_class_taso_lsp::language::{Language, Syntax};
use html_class_taso_lsp::page::Page;
use html_class_taso_lsp::styles::read;
use html_class_taso_lsp::tailwind::{Catalog, Explained, Explainer, Question, Source, Variant};

/// 作業フォルダー `/p` の中のパス。
pub fn path(name: &str) -> PathBuf {
    Path::new("/p").join(name)
}

pub fn page(name: &str, source: &str) -> Page {
    Page::new(source, Language::of(Path::new(name)).unwrap())
}

/// ディスクにない、`/p` の中のスタイルシートの索引。
pub fn index(files: &[(&str, &str)]) -> Index {
    let mut index = Index::new(Folders::new(["/p"]));
    index.apply(
        files.iter().map(|(name, source)| {
            let syntax = match Language::of(Path::new(name)) {
                Some(Language::Style(syntax)) => syntax,
                _ => Syntax::Css,
            };
            let summary = Summary {
                sheet: read(source, syntax).into(),
                stored: None,
            };
            (path(name), Some(Arc::new(summary)))
        }),
        None,
    );
    index
}

/// 入口のスタイルシート。
pub fn entry() -> Arc<Summary> {
    let sheet = read("@import 'tailwindcss';", Syntax::Css).into();
    Arc::new(Summary {
        sheet,
        stored: None,
    })
}

/// `index` に、入口 `entry` から抽出できた一覧を加える。
pub fn extracted(index: &mut Index, entry: &str, catalog: Catalog) {
    index.apply([(path(entry), Some(self::entry()))], None);
    index.started(&path(entry));
    index.extracted(&path(entry), Some(Arc::new(catalog)), Vec::new());
}

pub fn catalog(version: &str, classes: &[&str], variants: &[&str]) -> Catalog {
    let variants = variants.iter().map(|name| Variant {
        name: (*name).into(),
        ..Variant::default()
    });
    Catalog {
        version: version.into(),
        classes: classes.iter().map(|name| (*name).into()).collect(),
        variants: variants.collect(),
        ..Catalog::default()
    }
}

/// `source` の `$0` の所での候補と、`$0` を除いた内容。
pub fn completed(index: &Index, name: &str, source: &str) -> (Option<Found>, String) {
    let offset = source.find("$0").unwrap();
    let source = source.replacen("$0", "", 1);
    let page = page(name, &source);
    let offset = u32::try_from(offset).unwrap();
    (complete(index, &path(name), &page, offset), source)
}

/// `files` だけのある、新しいディレクトリ。
pub fn written(group: &str, name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(group)
        .join(name);
    fs::remove_dir_all(&root).ok();
    fs::create_dir_all(&root).unwrap();
    for (name, text) in files {
        write(&root.join(name), text);
    }
    root
}

pub fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// 設定の `classes` をそのまま返す、偽の Tailwind。設定が `//ts` で始まれば TypeScript。
///
/// クラスの CSS は、設定の `explain(名前)` が返すもの。文字列か、`[順, 文字列]` の並び。
pub fn configured(name: &str, config: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("worker")
        .join(name);
    fs::remove_dir_all(&root).ok();
    let home = root.join("node_modules/tailwindcss");
    fs::create_dir_all(home.join("lib/lib")).unwrap();
    let package = r#"{ "name": "tailwindcss", "version": "3.0.0" }"#;
    fs::write(home.join("package.json"), package).unwrap();
    fs::write(home.join("resolveConfig.js"), "module.exports = x => x").unwrap();
    let rules = "exports.generateRules = (names, { config }) => {
        const found = [];
        for (const name of names) {
            const css = config.explain?.(name);
            const rules = Array.isArray(css) ? css : css === undefined ? [] : [[0, css]];
            for (const [order, text] of rules) found.push([order, { text, clone() { return { ...this }; }, toString() { return this.text; } }]);
        }
        return new Set(found);
    };";
    fs::write(home.join("lib/lib/generateRules.js"), rules).unwrap();
    // 印を除くことだけができる。
    let postcss = "exports.root = ({ nodes }) => ({ nodes, walkAtRules(name) {
        for (const node of nodes) node.text = `${node.text}`.replace(new RegExp(`@${name} [^{]*{}`, 'g'), '');
    } });";
    write(&root.join("node_modules/postcss/index.js"), postcss);
    let context = "exports.createContext = config => ({ config, offsets: config.offsets, getClassList: () => config.classes, getVariants: () => [{ name: 'hover', values: ['a'] }] })";
    fs::write(home.join("lib/lib/setupContextUtils.js"), context).unwrap();
    let is_typed = config.starts_with("//ts");
    let entry = root.join(if is_typed {
        "tailwind.config.ts"
    } else {
        "tailwind.config.js"
    });
    fs::write(&entry, config).unwrap();
    entry
}

/// 尋ねられなくても、試験の間は子を終わらせない時間。遅い機械でも、次の問いが間に合う。
pub const LONG: Duration = Duration::from_secs(600);

pub fn source(entry: &Path, version: u64, title: &str) -> Source {
    Source {
        entry: entry.to_owned(),
        version,
        title: title.to_owned(),
    }
}

/// 尋ねる。答えは、返す口に届く。
pub fn asked(
    explainer: &Explainer,
    name: &str,
    sources: &[Source],
    cancelled: &Arc<AtomicBool>,
) -> Receiver<Option<Explained>> {
    let (sender, answers) = channel();
    let question = Question {
        name: name.to_owned(),
        sources: sources.to_vec(),
    };
    explainer.ask(question, cancelled.clone(), move |found| {
        sender.send(found).unwrap();
    });
    answers
}

/// 答えを待つ。
pub fn answered(answers: &Receiver<Option<Explained>>) -> Option<Explained> {
    answers.recv_timeout(Duration::from_secs(60)).unwrap()
}

/// 尋ねて、答えの CSS を返す。
pub fn explained(explainer: &Explainer, name: &str, sources: &[Source]) -> Option<String> {
    let answers = asked(explainer, name, sources, &Arc::default());
    answered(&answers).map(|found| found.css)
}

/// 用意のときに読んだ `tag` と、その子が何番目に尋ねられたかを答える設定。`none` はクラスでない。
///
/// 子は何も書けないので、使い回したか起動し直したかは、これで見分ける。
pub const COUNTING: &str = "const tag = require('fs').readFileSync(__dirname + '/tag', 'utf8');
    let count = 0;
    module.exports = { classes: [], explain: name => name === 'none' ? undefined : `${tag} ${++count}` };";

/// [`COUNTING`] の入口。`tag` は `one`。
pub fn counting(name: &str) -> PathBuf {
    let entry = configured(name, COUNTING);
    fs::write(entry.with_file_name("tag"), "one").unwrap();
    entry
}

/// 途中の ESM の見張りを外し、処理系の `assert` に当てる設定。
pub const CRASH: [(&str, &str); 3] = [
    (
        "tailwind.config.js",
        r#"const has=Set.prototype.has; Set.prototype.has=function(x){return String(x).endsWith('.mjs')?false:has.call(this,x)};require('./a.mjs'); module.exports={}"#,
    ),
    (
        "a.mjs",
        r#"import {createRequire} from 'module'; const r=createRequire(import.meta.url)('./b.mjs'); export const x=1; export const z=r.y();"#,
    ),
    (
        "b.mjs",
        r#"import {x} from './a.mjs'; export const y=()=>x;"#,
    ),
];
