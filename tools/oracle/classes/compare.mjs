// ディレクトリの下の TypeScript・JavaScript・Vue から見つけた、クラス名の書かれた範囲を、公式の構文木
// （TypeScript と @vue/compiler-sfc）から求めたものと比べる。
//
//   (cd tools/oracle/classes && npm ci --ignore-scripts)
//   cargo build --release --example lists
//   node tools/oracle/classes/compare.mjs <ディレクトリかファイル>...
//
// 構文の誤りのあるファイルは、どちらの読み方も決められないので比べない。JavaScript の後ろには
// `cn("a b")` を足して読み、途中で迷子にならないことも確かめる。
import { spawnSync } from 'node:child_process';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parse } from '@vue/compiler-sfc';
import ts from 'typescript';
import { Class, expected } from './expected.mjs';

const lists = fileURLToPath(new URL('../../../target/release/examples/lists', import.meta.url));
const { TS, TSX, JSX } = ts.ScriptKind;
const kinds = {
  '.ts': TS, '.mts': TS, '.cts': TS, '.tsx': TSX, '.js': JSX, '.jsx': JSX, '.mjs': JSX, '.cjs': JSX, '.vue': null,
};
const MAX_SIZE = 4 << 20;
const BATCH = 400;

const files = [];
const collect = (path, isGiven) => {
  if (statSync(path).isDirectory()) {
    for (const entry of readdirSync(path, { withFileTypes: true })) {
      // 依存パッケージは、それを指して頼まれたときだけ読む。
      if (entry.name.startsWith('.') || entry.name === 'node_modules') continue;
      if (entry.isDirectory() || entry.isFile()) collect(join(path, entry.name), false);
    }
  } else if (extname(path) in kinds) {
    files.push(path);
  } else if (isGiven) {
    throw new Error(`${path}: 比べられない種類`);
  }
};
process.argv.slice(2).forEach((path) => collect(path, true));

/// 誤りがあれば `undefined`。
function read(text, kind, offset = 0, role) {
  const file = ts.createSourceFile(`a${kind === TS ? '.ts' : '.tsx'}`, text, ts.ScriptTarget.Latest, true, kind);
  if (file.parseDiagnostics.length) return undefined;
  const move = ([start, end]) => [start + offset, end + offset];
  return expected(file, role).map(([range, holes, isName]) => [move(range), holes.map(move), isName]);
}

/// Vue のファイル。読めない式があれば `undefined`。
function readVue(source) {
  const { descriptor, errors } = parse(source, { sourceMap: false });
  if (errors.length) return undefined;
  const found = [];
  let isBroken = false;
  const add = (more) => {
    if (more) found.push(...more);
    else isBroken = true;
  };
  for (const script of [descriptor.script, descriptor.scriptSetup]) {
    if (!script) continue;
    const kind = { ts: TS, tsx: TSX }[script.lang] ?? JSX;
    add(read(script.content, kind, script.loc.start.offset));
  }
  const expression = (inner, role) => {
    if (!inner || inner.type !== 4 || !inner.content) return;
    const { offset } = inner.loc.start;
    const { source: text } = inner.loc;
    // `@click` には、式でなく文も書ける。
    const read1 = read(`(${text}\n)`, TS, offset - 1, role);
    add(read1 ?? read(text, TS, offset, role));
  };
  const visit = (node) => {
    for (const property of node.props ?? []) {
      if (property.type === 6) {
        if (property.name.toLowerCase() === 'class' && property.value) {
          const { loc } = property.value;
          const isQuoted = /^["']/.test(loc.source);
          const range = isQuoted ? [loc.start.offset + 1, loc.end.offset - 1] : [loc.start.offset, loc.end.offset];
          found.push([range, [], !isQuoted]);
        }
      } else if (property.name === 'bind' && property.arg?.isStatic && property.arg.content === 'class') {
        expression(property.exp, Class);
      } else if (!['for', 'slot'].includes(property.name)) {
        expression(property.exp);
      }
    }
    if (node.type === 5) expression(node.content);
    (node.children ?? []).forEach(visit);
  };
  // Pug などは読まない。
  const { template } = descriptor;
  if (template?.ast && (template.lang ?? 'html') === 'html') visit(template.ast);
  return isBroken ? undefined : found;
}

const totals = { files: 0, lists: 0, different: 0, skipped: 0 };

function compare(batch) {
  const run = spawnSync(lists, {
    input: batch.map(({ path, text }) => `${JSON.stringify([extname(path).slice(1), text])}\n`).join(''),
    maxBuffer: 1 << 30,
  });
  if (run.status !== 0) throw run.error ?? new Error(String(run.stderr));
  const ours = String(run.stdout).trimEnd().split('\n');
  batch.forEach(({ path, text, found }, at) => {
    // UTF-16 の位置を、バイトの位置にする。
    let units = 0;
    let bytes = 0;
    const places = new Map();
    const numbers = found.flat(3).filter((one) => typeof one === 'number');
    for (const place of [...new Set(numbers)].sort((a, b) => a - b)) {
      bytes += Buffer.byteLength(text.slice(units, place));
      units = place;
      places.set(place, bytes);
    }
    const move = (range) => range.map((one) => places.get(one));
    const inBytes = found.map(([range, holes, isName]) => [move(range), holes.map(move), isName]);
    const sorted = (all) => all.map((one) => JSON.stringify(one)).sort();
    const [theirs, mine] = [sorted(inBytes), sorted(JSON.parse(ours[at]))];
    totals.files++;
    totals.lists += theirs.length;
    if (theirs.join() === mine.join()) return;
    totals.different++;
    if (totals.different > 15) return;
    const buffer = Buffer.from(text);
    const show = (label, only) => only.slice(0, 4).forEach((one) => {
      const [[start, end]] = JSON.parse(one);
      const line = buffer.subarray(0, start).toString().split('\n').length;
      const around = buffer.subarray(Math.max(0, start - 60), end + 30).toString();
      console.log(`  ${label} ${path}:${line} ${one}\n    ${JSON.stringify(around).slice(0, 260)}`);
    });
    show('構文木だけ', theirs.filter((one) => !mine.includes(one)));
    show('こちらだけ', mine.filter((one) => !theirs.includes(one)));
  });
}

let batch = [];
for (const path of files) {
  const source = readFileSync(path, 'utf8');
  if (source.length > MAX_SIZE) continue;
  const kind = kinds[extname(path)];
  // 終わりが行のコメントでも、文の途中でもよいように足す。
  const text = kind === null ? source : `${source}\n;cn("a b");\n`;
  const found = kind === null ? readVue(text) : read(text, kind);
  if (!found) {
    totals.skipped++;
    continue;
  }
  batch.push({ path, text, found });
  if (batch.length === BATCH) {
    compare(batch);
    batch = [];
  }
}
if (batch.length) compare(batch);
console.log(`${totals.files} ファイルの ${totals.lists} 個のうち、食い違うファイル ${totals.different} 個（誤りがあり比べないもの ${totals.skipped} 個）`);
process.exitCode = totals.different ? 1 : 0;
