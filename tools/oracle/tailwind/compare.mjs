// 本物の Tailwind から、Node.js で取り出した一覧とクラスの CSS を、このサーバーのものと比べる。
//
// 使い方: node tools/oracle/tailwind/compare.mjs [ディレクトリ]...
// サーバーと同じように、子プロセスの中で抽出する。
// 先に、各ディレクトリで `npm ci --ignore-scripts --legacy-peer-deps` を、直下で
// `cargo build --release --bins --examples` を済ませておく。

import { execFile } from 'node:child_process';
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const here = dirname(fileURLToPath(import.meta.url));
const release = resolve(here, '../../../target/release');
const extract = join(release, 'examples/extract');
const server = `--server=${join(release, 'html-class-taso-lsp')}`;
const run = promisify(execFile);
const options = { maxBuffer: 1 << 28 };

function* entriesBelow(directory) {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    if (['node_modules', 'shared'].includes(entry.name)) continue;
    const path = join(directory, entry.name);
    if (entry.isDirectory()) yield* entriesBelow(path);
    else if (/^tailwind\.config\.|\.css$/.test(entry.name)) yield path;
  }
}

/** 初めの食い違いの場所と、両方の値。 */
function difference(one, other, path = '') {
  if (one === other) return undefined;
  const isDeep = value => value !== null && typeof value === 'object';
  if (!isDeep(one) || !isDeep(other)) return `${path}: ${JSON.stringify(one)} / ${JSON.stringify(other)}`;
  for (const key of new Set([...Object.keys(one), ...Object.keys(other)])) {
    const found = difference(one[key], other[key], `${path}.${key}`);
    if (found) return found;
  }
  return undefined;
}

/** CSS を比べるクラス。一覧から間を空けて選んだものと、バリアントを付けたものと、一覧にないもの。 */
function namesFrom({ classes, variants, prefix }) {
  const isWritable = name => name && !/[\s]/.test(name);
  const some = classes.filter((name, at) => at % 7 === 0 && isWritable(name));
  const simple = classes.find(name => /(?:^|-)underline$/.test(name)) ?? some[0];
  const varied = variants.flatMap(({ name, values, hasDash }) => [
    `${name}:${simple}`,
    ...values.slice(0, 3).map(value => `${name}${hasDash ? '-' : ''}${value}:${simple}`),
  ]);
  // v3 の仕上げで変わるもの。一覧から選んだものに入らないことがある。
  const finished = classes.filter(name => /^(?:x-)?(?:shadow|ring|blur|backdrop-blur|rotate|snap-x|divide-x|tabular-nums|space-x|touch-pan-x|border-spacing|card|btn)(?:-(?:2|45|lg|sm))?$/.test(name));
  const others = [...finished, 'w-[theme(spacing.4)]', 'bg-[color:theme(colors.red.500)]', 'w-[theme(none.such)]', 'p-[3px]', '-mt-4', '!p-4', 'p-4!', 'bg-red-500/50', 'md:hover:p-4', '[color:red]', 'none-such', 'a"b\\c', '😀'];
  const names = [...some, ...varied.filter(isWritable), ...others];
  // 同じものを 2 度尋ねても、同じ答えになる。
  return [...names, ...names.slice(0, 50)].map(name => (prefix ? `${prefix}:${name}` : name));
}

/** サーバーは、長いものをここで切る。 */
const MAX_CSS = 10_000;

/** ビルドは、字下げと、終わりの `;` を付け直す。 */
const plain = css => css?.replace(/\s+/g, ' ').replace(/ ?([{};]) ?/g, '$1').replaceAll(';}', '}').trim() ?? null;

/** 同じ CSS か。 */
function isSame(ours, theirs) {
  const [one, other] = [plain(ours), plain(theirs)];
  // 切ったものは、残った所だけを比べる。切った所の書き方は揃わないので、終わりの方は見ない。
  return ours?.length === MAX_CSS ? other?.startsWith(one.slice(0, -5)) : one === other;
}

async function checkStyles(entry, names) {
  const directory = mkdtempSync(join(tmpdir(), 'taso-oracle-'));
  try {
    const list = join(directory, 'names.txt');
    writeFileSync(list, names.join('\n'));
    const [found, reference] = await Promise.all([
      run(extract, [`--css=${list}`, server, entry], options),
      run(process.execPath, [join(here, 'reference.cjs'), entry, list], options),
    ]);
    const [ours, theirs] = [JSON.parse(found.stdout), JSON.parse(reference.stdout)];
    const at = names.findIndex((_, at) => !theirs[at]?.skipped && !isSame(ours[at], theirs[at]));
    if (at >= 0) {
      const [one, other] = [plain(theirs[at]) ?? 'null', plain(ours[at]) ?? 'null'];
      const start = [...one].findIndex((character, at) => character !== other[at]);
      const shown = css => JSON.stringify(css.slice(Math.max(0, start - 40), start + 200));
      return `CSS of ${names[at]}: ${shown(one)} / ${shown(other)}`;
    }
    compared += ours.filter((css, at) => css && !theirs[at].skipped).length;
    return ours.length === names.length ? undefined : 'a different number of answers';
  } finally {
    rmSync(directory, { recursive: true });
  }
}

/** 食い違いか失敗の説明。一致すれば `undefined`。 */
async function check(entry) {
  // v4 の `@config` で読む設定は、それだけでは入口にならない。
  const isUnused = basename(entry).startsWith('tailwind.config.') && /^(?:4\.|plugins-4)/.test(relative(here, entry));
  try {
    const [found, reference] = await Promise.all([
      run(extract, ['--json', server, entry], options),
      isUnused ? undefined : run(process.execPath, [join(here, 'reference.cjs'), entry], options),
    ]);
    if (isUnused) return 'extracted from a configuration that is not an entry';
    if (found.stderr.includes('skipped')) return found.stderr.trim();
    const listed = JSON.parse(found.stdout);
    return difference(JSON.parse(reference.stdout), listed) ?? (await checkStyles(entry, namesFrom(listed)));
  } catch (error) {
    const isExpected = isUnused && String(error.stderr).includes('not used by the installed Tailwind CSS');
    return isExpected ? undefined : error.stderr || error.message;
  }
}

const given = process.argv.slice(2).map(path => resolve(path));
const entries = (given.length ? given : [here]).flatMap(directory => [...entriesBelow(directory)]);
const problems = new Map();
let compared = 0;
const waiting = [...entries];
await Promise.all(Array.from({ length: 4 }, async () => {
  while (waiting.length > 0) {
    const entry = waiting.shift();
    problems.set(entry, await check(entry));
  }
}));
for (const entry of entries) {
  const [name, problem] = [relative(here, entry), problems.get(entry)];
  console.log(problem ? `NG ${name}\n   ${problem}` : `ok ${name}`);
}
const failures = entries.filter(entry => problems.get(entry)).length;
console.log(`${entries.length} entries, ${compared} classes with CSS, ${failures} differences`);
process.exitCode = failures || entries.length === 0 ? 1 : 0;
