// 本物の Tailwind から、Node.js で取り出した一覧と、このサーバーの抽出した一覧を比べる。
//
// 使い方: node tools/oracle/tailwind/compare.mjs [ディレクトリ]...
// サーバーと同じように、子プロセスの中で抽出する。
// 先に、各ディレクトリで `npm ci --ignore-scripts --legacy-peer-deps` を、直下で
// `cargo build --release --bins --examples` を済ませておく。

import { execFile } from 'node:child_process';
import { readdirSync } from 'node:fs';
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
    return difference(JSON.parse(reference.stdout), JSON.parse(found.stdout));
  } catch (error) {
    const isExpected = isUnused && String(error.stderr).includes('not used by the installed Tailwind CSS');
    return isExpected ? undefined : error.stderr || error.message;
  }
}

const given = process.argv.slice(2).map(path => resolve(path));
const entries = (given.length ? given : [here]).flatMap(directory => [...entriesBelow(directory)]);
const problems = new Map();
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
console.log(`${entries.length} entries, ${failures} differences`);
process.exitCode = failures || entries.length === 0 ? 1 : 0;
