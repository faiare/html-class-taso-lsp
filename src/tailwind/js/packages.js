// 部品の名前から、ファイルを探す。
//
// Node.js の決まりに従い、Node.js なら失敗するものも、分かる所までは探す（`exports` にない所の直接の
// 指定、`.ts` の拡張子の省略など）。Vite の alias と tsconfig の `paths` は扱わない。

import { above, dirname, fromFileUrl, isAbsolute, join, normalize } from 'taso:paths';

const host = globalThis.__host;

export const REQUIRE = { conditions: ['node', 'require', 'default'], instead: ['node', 'import', 'default'] };
export const IMPORT = { conditions: ['node', 'import', 'default'], instead: REQUIRE.conditions };
export const STYLE = { conditions: ['style', 'default'], instead: [], isStyle: true };

const isFile = path => host.stat(path) === 1;
const isDirectory = path => host.stat(path) === 2;

const packages = new Map();

/** `directory` の `package.json` の中身。なければ `undefined`。 */
export function readPackage(directory) {
  if (!packages.has(directory)) {
    const path = join(directory, 'package.json');
    const text = isFile(path) ? host.read(path) : undefined;
    let written;
    try {
      written = text && JSON.parse(text.replace(/^\ufeff/, ''));
    } catch (error) {
      throw new Error(`${path}: ${error.message}`);
    }
    packages.set(directory, written && typeof written === 'object' ? written : undefined);
  }
  return packages.get(directory);
}

/** `file` の属するパッケージの、ディレクトリと `package.json`。 */
export function packageOf(file) {
  for (const directory of above(dirname(file))) {
    const written = readPackage(directory);
    if (written) return { directory, written };
  }
  return undefined;
}

const SCRIPTS = ['.js', '.cjs', '.mjs', '.ts', '.cts', '.mts', '.jsx', '.tsx', '.json'];

/** 拡張子とディレクトリの省略を補ったファイル。 */
function complete(path, isStyle) {
  if (isFile(path)) return path;
  const extensions = isStyle ? ['.css'] : SCRIPTS;
  for (const extension of extensions) if (isFile(path + extension)) return path + extension;
  // TypeScript では、変換した後の名前（`./theme.js`）で書く。
  const script = isStyle ? null : path.match(/^(.*)\.([cm]?)js$/);
  if (script) {
    for (const extension of [`.${script[2]}ts`, '.tsx']) {
      if (isFile(script[1] + extension)) return script[1] + extension;
    }
  }
  if (!isDirectory(path)) return undefined;
  const written = readPackage(path);
  const main = isStyle ? written?.style : written?.main;
  const found = typeof main === 'string' && normalize(join(path, main)) !== path && complete(join(path, main), isStyle);
  if (found) return found;
  return extensions.map(extension => join(path, `index${extension}`)).find(isFile);
}

/** `exports`・`imports` の値の、条件に合うもの。 */
function choose(value, conditions) {
  if (typeof value === 'string') return value;
  if (Array.isArray(value)) {
    for (const inner of value) {
      const found = choose(inner, conditions);
      if (found) return found;
    }
  } else if (value) {
    for (const [condition, inner] of Object.entries(value)) {
      const found = conditions.includes(condition) && choose(inner, conditions);
      if (found) return found;
    }
  }
  return undefined;
}

/** `exports`・`imports` の、`key` に当たるもの。`*` は、いちばん長く合うものを使う。 */
function match(table, key, conditions) {
  if (Object.hasOwn(table, key) && !key.includes('*')) return choose(table[key], conditions);
  let best;
  for (const pattern of Object.keys(table)) {
    const at = pattern.indexOf('*');
    if (at < 0) continue;
    const [before, after] = [pattern.slice(0, at), pattern.slice(at + 1)];
    const fits = key.length >= pattern.length && key.startsWith(before) && key.endsWith(after);
    if (fits && !(best?.before.length >= before.length)) best = { after, before, pattern };
  }
  if (!best) return undefined;
  const matched = key.slice(best.before.length, key.length - best.after.length);
  return choose(table[best.pattern], conditions)?.replaceAll('*', matched);
}

function exported(directory, subpath, { conditions, instead }) {
  const table = readPackage(directory)?.exports;
  if (!table) return undefined;
  const isTable = typeof table === 'object' && Object.keys(table)[0]?.startsWith('.');
  const paths = isTable ? table : { '.': table };
  return match(paths, `.${subpath}`, conditions) ?? match(paths, `.${subpath}`, instead);
}

function inPackage(directory, subpath, mode) {
  const target = exported(directory, subpath, mode);
  const found = target && complete(join(directory, target), mode.isStyle);
  return found || complete(join(directory, subpath), mode.isStyle);
}

/** ディレクトリ `from` から見た、`id` のファイルの実際の場所。なければ `undefined`。 */
export function find(id, from, mode) {
  const real = path => path && normalize(host.real(path));
  if (/^file:/i.test(id)) id = fromFileUrl(id);
  if (isAbsolute(id)) return real(complete(normalize(id), mode.isStyle));
  if (/^\.\.?([\\/]|$)/.test(id)) return real(complete(join(from, id), mode.isStyle));
  const near = packageOf(join(from, 'package.json'));
  if (id.startsWith('#')) {
    const table = near?.written.imports ?? {};
    const target = match(table, id, mode.conditions) ?? match(table, id, mode.instead);
    if (!target) return undefined;
    return target.startsWith('.') ? real(complete(join(near.directory, target))) : find(target, from, mode);
  }
  const [, name, subpath = ''] = id.match(/^(@[^/]+\/[^/]+|[^/]+)(\/.*)?$/) ?? [];
  if (!name) return undefined;
  if (near?.written.name === name && near.written.exports) {
    const found = inPackage(near.directory, subpath, mode);
    if (found) return real(found);
  }
  for (const directory of above(from)) {
    const place = join(directory, 'node_modules', name);
    const found = isDirectory(place) && inPackage(place, subpath, mode);
    if (found) return real(found);
  }
  return undefined;
}

/** 見つからないときの、直し方の分かる文。 */
export function explainMissing(id, from) {
  const hasPnp = [...above(from)].some(directory => isFile(join(directory, '.pnp.cjs')));
  const hint = hasPnp ? ' (Yarn Plug\'n\'Play is not supported: set "nodeLinker: node-modules" in .yarnrc.yml)' : '';
  return `cannot find '${id}' from ${from}${hint}`;
}

export function mustFind(id, from, mode) {
  const found = find(id, from, mode);
  if (found) return found;
  throw Object.assign(new Error(explainMissing(id, from)), { code: 'MODULE_NOT_FOUND' });
}
