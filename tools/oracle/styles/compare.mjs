// スタイルシートから読んだクラスと読み込むファイルを、PostCSS の構文木と、Sass・Less のコンパイルの結果と
// 比べる。
//
//   (cd tools/oracle/styles && npm ci --ignore-scripts)
//   cargo build --release --example sheets && node tools/oracle/styles/compare.mjs [<ファイルかディレクトリ>...]
//
// 何も指さなければ、package.json の公開されているソースと、tests/fixtures/styles/ を読む。
//
// - 書かれた名前と範囲、規則の範囲、読み込むファイル: PostCSS の構文木と比べる。
// - `&-b` の展開: 構文木から骨組みを作り、コンパイルした結果と、規則ごとに比べる。骨組みは、宣言を規則の番号に、
//   式を目印の名前に置き換え、mixin などの定義を目印の要素の中に置いたもの。目印を含む名前は、書かれた所だけでは
//   決まらないものなので、読まれないことを確かめる。
//
// PostCSS か Sass・Less の読めないファイルは比べず、その数を書き出す。
import { spawnSync } from 'node:child_process';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import less from 'less';
import postcss from 'postcss';
import postcssLess from 'postcss-less';
import postcssScss from 'postcss-scss';
import selectorParser from 'postcss-selector-parser';
import valueParser from 'postcss-value-parser';
import * as sass from 'sass';

const here = fileURLToPath(new URL('.', import.meta.url));
const root = join(here, '../../..');
const parsers = { css: postcss.parse, scss: postcssScss.parse, less: postcssLess.parse };
const MARK = 'UNKNOWNMARK';
/// 後ろに `-b` を続けても、クラスにならないもの。Less の `.a&` は、要素の名前なら `.a` とつながってしまう。
const unknownParent = (syntax) => (syntax === 'less' ? `[${MARK}]` : MARK);

const files = [];
const collect = (path, isGiven) => {
  if (statSync(path).isDirectory()) {
    for (const entry of readdirSync(path, { withFileTypes: true })) {
      if (!entry.isSymbolicLink()) collect(join(path, entry.name));
    }
  } else if (isGiven || parsers[extname(path).slice(1)]) {
    files.push(path);
  }
};
const given = process.argv.slice(2);
(given.length ? given : [join(here, 'node_modules'), join(root, 'tests/fixtures/styles')])
  .forEach((path) => collect(path, true));

/// `#{…}` と `@{…}` の範囲。文字列の中の括弧も数える。
function holes(text, syntax) {
  const found = [];
  const open = { scss: '#{', less: '@{' }[syntax];
  for (let at = open ? text.indexOf(open) : -1; at >= 0; at = text.indexOf(open, at)) {
    const start = at;
    for (let depth = 0; at < text.length; at += 1) {
      if (text[at] === '{') depth += 1;
      if (text[at] === '}' && (depth -= 1) === 0) break;
    }
    at += 1;
    found.push([start, at]);
  }
  return found;
}

/// 式を同じ長さの目印にして、コメントを空白にしたもの。
function masked(text, syntax) {
  let written = text;
  for (const [start, end] of holes(text, syntax)) {
    written = written.slice(0, start) + '\ue000'.repeat(end - start) + written.slice(end);
  }
  const comments = syntax === 'css' ? /\/\*[^]*?\*\//g : /\/\*[^]*?\*\/|\/\/[^\n]*/g;
  return written.replace(comments, (comment) => ' '.repeat(comment.length));
}

/// `offset` から始まる、`raw` の書かれたままのもの。postcss-scss と postcss-less は、`//` のコメントを
/// `/* … */` に直して返す。
function writtenAt(text, offset, raw) {
  let end = offset;
  for (let at = 0; at < raw.length;) {
    if (raw.startsWith('/*', at) && text.startsWith('//', end)) {
      at = raw.indexOf('*/', at) + 2;
      end = text.indexOf('\n', end);
    } else {
      at += 1;
      end += 1;
    }
  }
  return text.slice(offset, end);
}

/// セレクターの中の、クラスの名前と範囲。`:extend(…)` の中は、宣言でない。
function classesIn(selector) {
  const found = [];
  selectorParser((tree) => {
    tree.walkClasses((node) => {
      for (let above = node.parent; above; above = above.parent) {
        if (above.type === 'pseudo' && above.value === ':extend') return;
      }
      const start = node.sourceIndex + 1;
      const length = (node.raws?.value ?? node.value).length;
      found.push({ name: node.value, start, end: start + length });
    });
  }).processSync(selector, { lossless: true });
  return found;
}

/// 1 つのファイルの、規則・読み込むファイル・骨組み。
function expected(text, syntax) {
  const rules = [];
  const imports = [];
  const compiled = [];
  const isLess = syntax === 'less';
  const add = (node, offset, selector, above, wrap) => {
    const clean = masked(selector, syntax);
    const guard = isLess ? clean.search(/\swhen[\s(]/) : -1;
    const read = guard >= 0 ? clean.slice(0, guard) : clean;
    const id = rules.length;
    const start = node.source.start.offset;
    const classes = classesIn(read)
      .filter(({ name }) => !name.includes('\ue000'))
      .map(({ name, start: from, end }) => ({ name, start: offset + from, end: offset + end }));
    rules.push({ start, end: node.source.end.offset, classes, above, text: selector });
    // Sass は、`)` に続く名前・`:nth-child(…)` の中の目印・宣言のある `a > { … }` をコンパイルできない。
    const plain = read.replace(/\)\ue000+/g, `)[${MARK}]`).replace(/\ue000+/g, MARK)
      .replace(/:nth-[\w-]+\([^()]*\)/g, ':hover').replace(/[>+~]\s*$/, '');
    compiled.push(`${wrap}${plain} { id: ${id};`);
    children(node, id);
    compiled.push('}');
  };
  const unknown = (node, above) => {
    compiled.push(`${unknownParent(syntax)} {`);
    children(node, above);
    compiled.push('}');
  };
  const children = (node, above) => (node.nodes ?? []).forEach((child) => visit(child, above));
  const visit = (node, above) => {
    if (node.type === 'rule') {
      const selector = writtenAt(text, node.source.start.offset, node.raws.selector?.raw ?? node.selector);
      // `@include` した mixin の中の `50% { … }`。
      if (/^\s*[\d.]+%/.test(selector)) return;
      // 値のない `font: { … }`。
      if (/^[\w\-\ue000]+:$/.test(masked(selector, syntax).trim())) return;
      if (isLess && /^[.#](?:[\w-]|\\.)+\s*\(/.test(selector)) unknown(node, above);
      else add(node, node.source.start.offset, selector, above, '');
    } else if (node.mixin) {
      argumentsOf(node, above);
    } else if (node.type === 'atrule') {
      const from = node.source.start.offset + 1 + node.name.length + (node.raws.afterName ?? '').length;
      const params = writtenAt(text, from, node.raws.params?.raw ?? node.params ?? '');
      const name = node.name.toLowerCase();
      if (name === 'import' || syntax === 'scss' && ['use', 'forward'].includes(name)) {
        targets(name, params, from);
      }
      if (!node.nodes || name.endsWith('keyframes')) return;
      if (syntax === 'scss' && name === 'at-root' && params && !params.startsWith('(')) {
        add(node, from, params, above, '@at-root ');
      } else if (name === 'scope') {
        const list = masked(params, syntax)
          .replace(/\)\s*to\s*\(/, (to) => `,${' '.repeat(to.length - 1)}`)
          .replace(/^\(|\)\s*$/g, ' ');
        const classes = classesIn(list)
          .map((found) => ({ name: found.name, start: from + found.start, end: from + found.end }));
        rules.push({ start: node.source.start.offset, end: node.source.end.offset, classes, above, text: params });
        children(node, rules.length - 1);
      } else if (['mixin', 'function', 'utility'].includes(name) || isLess && (node.variable || name.endsWith(':'))) {
        unknown(node, above);
      } else {
        children(node, above);
      }
    } else if (node.nodes && !(node.type === 'decl' && node.prop.startsWith('--'))) {
      children(node, above);
    }
  };
  /// Less の `.m({ … }, { … });` の中。postcss-less は読まないので、ほかを空白にして読み直す。
  const argumentsOf = (node, above) => {
    let depth = 0;
    const { start, end } = node.source;
    // `@{…}` は、引数のブロックではない。
    if (!/[(,;:]\s*\{/.test(text.slice(start.offset, end.offset))) return;
    const inner = text.slice(start.offset, end.offset).split('').map((letter) => {
      if (letter === '}') depth -= 1;
      const isInside = depth > 0;
      if (letter === '{') depth += 1;
      return isInside ? letter : ' ';
    });
    if (inner.some((letter) => letter.trim())) {
      children(parsers.less(' '.repeat(start.offset) + inner.join('')), above);
    }
  };
  const targets = (name, params, from) => {
    let expects = true;
    const push = (start, value) => {
      if (value && !holes(value, syntax).length) imports.push({ target: value, start: from + start });
    };
    for (const node of valueParser(params).nodes) {
      if (node.type === 'space' || node.type === 'comment') continue;
      if (node.type === 'div' && node.value === ',') {
        expects = syntax === 'scss' && name === 'import';
        continue;
      }
      if (node.type === 'function' && node.value === '' && isLess && expects) continue;
      if (expects && node.type === 'string') {
        push(node.sourceIndex + 1, node.value);
      } else if (expects && node.type === 'function' && node.value.toLowerCase() === 'url' && node.nodes.length) {
        const [inner] = node.nodes;
        push(inner.sourceIndex + (inner.type === 'string' ? 1 : 0), inner.value);
      }
      expects = false;
    }
  };
  children(parsers[syntax](text), null);
  return { rules, imports, skeleton: `${unknownParent(syntax)} {\n${compiled.join('\n')}\n}\n` };
}

/// 骨組みをコンパイルした結果の、規則の番号ごとのクラス。
async function compile(skeleton, syntax) {
  const css = syntax === 'scss'
    ? sass.compileString(skeleton, { logger: sass.Logger.silent }).css
    : (await less.render(skeleton)).css;
  const found = new Map();
  postcss.parse(css).walkDecls('id', (node) => {
    const names = found.get(Number(node.value)) ?? new Set();
    classesIn(node.parent.selector).forEach(({ name }) => names.add(name));
    found.set(Number(node.value), names);
  });
  return found;
}

function readAll(sources) {
  const executable = join(root, 'target/release/examples/sheets');
  const input = JSON.stringify(sources);
  const run = spawnSync(executable, ['--json'], { input, encoding: 'utf8', maxBuffer: 1 << 30 });
  if (run.status !== 0) throw new Error(`sheets: ${run.stderr || run.error}`);
  return JSON.parse(run.stdout);
}

/// UTF-16 での位置ごとの、バイトでの位置。
function byteOffsets(text) {
  if (/^[\0-\x7f]*$/.test(text)) return (at) => at;
  const offsets = new Uint32Array(text.length + 1);
  for (let at = 0; at < text.length; at += 1) {
    const code = text.charCodeAt(at);
    // 代理対は、2 つで 4 バイト。
    const length = code < 0x80 ? 1 : code < 0x800 || code >= 0xd800 && code < 0xe000 ? 2 : 3;
    offsets[at + 1] = offsets[at] + length;
  }
  return (at) => offsets[at];
}

const counts = { files: 0, classes: 0, expanded: 0, imports: 0, unparsed: 0, uncompiled: 0, differences: 0 };
const report = (path, message) => {
  counts.differences += 1;
  if (counts.differences <= 40) console.log(`${path.replace(`${here}node_modules/`, '')}: ${message}`);
};

async function compare(path, text, syntax, sheet) {
  let wanted;
  try {
    wanted = expected(text, syntax);
  } catch (error) {
    // PostCSS と postcss-selector-parser の誤りだけを、読めないものとする。
    if (error.name !== 'CssSyntaxError' && !/^(Expected|Unexpected)/.test(error.message)) throw error;
    counts.unparsed += 1;
    if (process.env.VERBOSE) console.log(`unparsed ${path}: ${error.message.split('\n')[0]}`);
    return;
  }
  counts.files += 1;
  const bytes = byteOffsets(text);
  const key = (name, start, end, from, to) => `${name} ${start}-${end} in ${from}-${to}`;
  const source = Buffer.from(text);
  const isWritten = ([, [start]]) => source[start - 1] === 0x2e;
  const written = new Set(sheet.classes.filter(isWritten).map(([name, range, rule]) => key(name, ...range, ...rule)));
  const known = new Set();
  for (const { classes, start, end } of wanted.rules) {
    for (const found of classes) {
      known.add(key(found.name, bytes(found.start), bytes(found.end), bytes(start), bytes(end)));
    }
  }
  counts.classes += known.size;
  for (const one of known) if (!written.has(one)) report(path, `missing ${one}`);
  for (const one of written) if (!known.has(one)) report(path, `unexpected ${one}`);

  const imports = wanted.imports.map(({ target, start }) => `${target} ${bytes(start)}`);
  const found = sheet.imports.map(([target, [start]]) => `${target} ${start}`);
  counts.imports += imports.length;
  if (imports.join('\n') !== found.join('\n')) report(path, `imports ${found} instead of ${imports}`);

  if (syntax === 'css') return;
  let compiled;
  try {
    compiled = await compile(wanted.skeleton, syntax);
  } catch (error) {
    counts.uncompiled += 1;
    if (process.env.VERBOSE) console.log(`uncompiled ${path}: ${error.message.split('\n').slice(0, 4).join(' | ')}`);
    return;
  }
  const byRule = new Map();
  for (const one of sheet.classes) {
    const names = byRule.get(one[2][0]) ?? [];
    names.push(one);
    byRule.set(one[2][0], names);
  }
  const classesOf = (rule) => byRule.get(bytes(rule.start)) ?? [];
  wanted.rules.forEach((rule, id) => {
    const names = compiled.get(id);
    if (!names) return;
    const mine = classesOf(rule);
    for (const one of mine) {
      if (!isWritten(one)) counts.expanded += 1;
      if (!names.has(one[0])) report(path, `${rule.text}: .${one[0]} is not in the compiled ${[...names]}`);
    }
    const all = new Set(mine.map(([name]) => name));
    for (let above = rule.above; above !== null; above = wanted.rules[above].above) {
      classesOf(wanted.rules[above]).forEach(([name]) => all.add(name));
    }
    for (const name of names) {
      if (!name.includes(MARK) && !all.has(name)) report(path, `${rule.text}: .${name} is not read`);
    }
  });
}

for (let at = 0; at < files.length; at += 200) {
  const batch = files.slice(at, at + 200).map((path) => {
    const text = readFileSync(path, 'utf8').replace(/^\ufeff/, '');
    return { path, text, syntax: extname(path).slice(1) };
  });
  const sheets = readAll(batch.map(({ text, syntax }) => [syntax, text]));
  for (const [index, { path, text, syntax }] of batch.entries()) {
    await compare(path, text, syntax, sheets[index]);
  }
}
console.log(JSON.stringify(counts));
process.exitCode = counts.differences ? 1 : 0;
