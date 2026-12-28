// 設定とプラグインの読み込み。
//
// CommonJS は、ここで動かす。ESM は QuickJS に読み込ませ、`__taso` を通して、部品の場所と中身を渡す。
//
// QuickJS は、ESM のつながりを調べている間に、ほかの ESM を読み込めるようにできていない。そこで、
// ESM を読み込む前に、そこからたどれる CommonJS を、すべて動かしておく（`prepare`）。

import { dirname, toFileUrl } from 'taso:paths';
import { builtin, builtinName, provide, tick } from 'taso:node';
import { IMPORT, REQUIRE, find, mustFind, packageOf } from 'taso:packages';

const host = globalThis.__host;

const isInstalled = file => file.includes('/node_modules/');
const isTypeScript = file => /\.(?:[cm]?ts|tsx|jsx)$/.test(file);

// ---- ファイルの中身と種類

const sources = new Map();

/** 型を除いた中身。 */
function source(file) {
  if (!sources.has(file)) {
    if (file.endsWith('.node')) throw new Error(`${file}: native add-ons cannot be loaded`);
    let text = host.read(file);
    if (text === undefined) throw new Error(`${file}: cannot be read, or is larger than 16 MB`);
    text = text.replace(/^\ufeff/, '').replace(/^#!/, '//');
    sources.set(file, isTypeScript(file) ? host.strip(file, text) : text);
  }
  return sources.get(file);
}

/** CommonJS として読めたものの、関数。 */
const functions = new Map();
const kinds = new Map();

/** 書かれている構文で見分ける。`package.json` の `type` と食い違う設定も、ビルドでは動くことが多い。 */
function isModule(file) {
  if (!kinds.has(file)) kinds.set(file, detect(file));
  return kinds.get(file);
}

function detect(file) {
  if (file.endsWith('.json')) return false;
  if (/\.m[jt]s$/.test(file)) return true;
  if (isInstalled(file) && file.endsWith('.js') && packageOf(file)?.written.type === 'module') return true;
  const text = source(file);
  try {
    const wrapped = `(function (exports, require, module, __filename, __dirname) {${text}\n})`;
    functions.set(file, host.evaluate(file, wrapped));
    return false;
  } catch (error) {
    if (!(error instanceof SyntaxError)) throw error;
    // `import` も `export` もなく、トップレベルの `await` だけを使うものもある。
    if (host.imports(file, text) || /\bawait\b/.test(text)) return true;
    throw error;
  }
}

// ---- 呼び出した側から見た形

/** `import x from` と `require` の、どちらの決まりで書いた設定でも動く形。TypeScript の設定に要る。 */
function interop(exports) {
  const isObject = value => value !== null && (typeof value === 'object' || typeof value === 'function');
  if (!isObject(exports) || !('default' in exports) || !isObject(exports.default)) return exports;
  const inner = exports.default;
  if (!Object.isExtensible(inner)) return exports;
  for (const key of Object.keys(exports)) {
    if (key in inner) continue;
    Object.defineProperty(inner, key, { configurable: true, enumerable: false, get: () => exports[key] });
  }
  return inner;
}

/** Node.js の `require` が、ESM に対して返すもの。 */
function toCommonJs(namespace) {
  if ('module.exports' in namespace) return namespace['module.exports'];
  if (!('default' in namespace) || '__esModule' in namespace) return namespace;
  const exports = Object.create(null, { __esModule: { value: true } });
  for (const key of Object.keys(namespace)) {
    Object.defineProperty(exports, key, { enumerable: true, get: () => namespace[key] });
  }
  return exports;
}

// ---- CommonJS

const loaded = new Map();

function load(file) {
  const known = loaded.get(file);
  if (known) return known.exports;
  if (isModule(file)) return requireModule(file);
  const module = { children: [], exports: {}, filename: file, id: file, loaded: false, paths: [] };
  loaded.set(file, module);
  try {
    if (file.endsWith('.json')) {
      try {
        module.exports = JSON.parse(source(file));
      } catch (error) {
        throw new SyntaxError(`${file}: ${error.message}`);
      }
    } else {
      functions.get(file).call(module.exports, module.exports, requireFrom(file), module, file, dirname(file));
    }
    module.loaded = true;
    return module.exports;
  } catch (error) {
    loaded.delete(file);
    throw error;
  }
}

function requireFrom(file) {
  const resolve = id => (builtinName(id) ? id : mustFind(id, dirname(file), REQUIRE));
  const require = id => {
    const name = builtinName(id);
    if (name) return builtin(name);
    const found = resolve(id);
    const exports = load(found);
    return isModule(found) && !isInstalled(file) ? interop(exports) : exports;
  };
  return Object.assign(require, { cache: Object.create(null), extensions: Object.create(null), resolve });
}

// ---- ESM

/** ESM のファイルごとの、直に読み込むファイル。 */
const links = new Map();
const preparing = new Set();
/** 本文の途中のもの。 */
const running = new Set();

/** `import` と `module.exports =` を混ぜた設定の、`module`。jiti では動くので、書かれていることがある。 */
const mixed = new Map();

function moduleOf(file) {
  if (!mixed.has(file)) mixed.set(file, { exports: {}, filename: file, id: file });
  return mixed.get(file);
}

/** ESM の `file` の結果。`module.exports` に書かれていれば、それを使う。 */
function resultOf(file, namespace) {
  const exports = mixed.get(file)?.exports;
  const isWritten = exports !== undefined && (typeof exports !== 'object' || Object.keys(exports ?? {}).length > 0);
  return isWritten ? exports : namespace;
}

/** ESM の `file` からたどれる CommonJS を、すべて動かしておく。 */
function prepare(file) {
  if (links.has(file) || preparing.has(file)) return;
  preparing.add(file);
  try {
    const targets = [];
    for (const id of host.imports(file, source(file)) ?? []) {
      if (builtinName(id)) continue;
      const target = mustFind(id, dirname(file), IMPORT);
      targets.push(target);
      if (isModule(target)) prepare(target);
      else load(target);
    }
    links.set(file, targets);
  } finally {
    preparing.delete(file);
  }
}

/** `file` から、まだ途中の ESM にたどれるか。 */
function isBusy(file) {
  const seen = new Set([file]);
  for (const one of seen) {
    if (preparing.has(one) || running.has(one)) return true;
    links.get(one)?.forEach(target => seen.add(target));
  }
  return false;
}

/** CommonJS から ESM を読み込む。 */
function requireModule(file) {
  prepare(file);
  // 途中のものを QuickJS に渡すと、処理系の中の状態が壊れる。Node.js も失敗する。
  if (isBusy(file)) {
    throw Object.assign(new Error(`cannot require() ${file} in a cycle`), { code: 'ERR_REQUIRE_CYCLE_MODULE' });
  }
  const namespace = host.importNow(file);
  const exports = resultOf(file, namespace);
  return exports === namespace ? toCommonJs(namespace) : exports;
}

/** 設定かプラグインの、`default`。 */
export async function importDefault(file) {
  let exports;
  if (isModule(file)) {
    prepare(file);
    exports = resultOf(file, await import(file));
  } else {
    exports = load(file);
  }
  const inner = exports?.default ?? exports;
  return inner?.__esModule && inner.default ? inner.default : inner;
}

export { load };

// ---- QuickJS からの問い合わせ

/** 設定の側の ESM が CommonJS を読み込むときの、`interop` を通した名前の印。 */
const INTEROP = '?interop';

function resolveImport(base, id) {
  const name = builtinName(id);
  if (name) return `node:${name}`;
  base = base.replace(INTEROP, '');
  const file = mustFind(id, dirname(base), IMPORT);
  if (!isModule(file)) {
    load(file);
    return isInstalled(base) || base.startsWith('taso:') ? file : file + INTEROP;
  }
  prepare(file);
  return file;
}

const IDENTIFIER = /^[\p{ID_Start}$_][\p{ID_Continue}$]*$/u;

/** CommonJS の結果を、ESM の形で見せるもの。 */
function wrapper(name) {
  const exports = exportsOf(name);
  const isObject = exports !== null && ['function', 'object'].includes(typeof exports);
  const keys = isObject ? Object.keys(exports).filter(key => key !== 'default' && IDENTIFIER.test(key)) : [];
  const lines = keys.map((key, at) => `const _${at} = m[${JSON.stringify(key)}]; export { _${at} as ${key} };`);
  return `const m = __taso.exportsOf(${JSON.stringify(name)}); export default m;${lines.join('')}`;
}

function exportsOf(name) {
  if (name.startsWith('node:')) return builtin(name.slice('node:'.length));
  return name.endsWith(INTEROP) ? interop(load(name.slice(0, -INTEROP.length))) : load(name);
}

/** 設定の書き手が、ESM でも使える（jiti が用意する）名前。 */
function scope(file, text) {
  if (isInstalled(file)) return '';
  const values = {
    __dirname: JSON.stringify(dirname(file)),
    __filename: JSON.stringify(file),
    module: `__taso.moduleOf(${JSON.stringify(file)})`,
    exports: `__taso.moduleOf(${JSON.stringify(file)}).exports`,
    require: `__taso.requireFrom(${JSON.stringify(file)})`,
  };
  const isMissing = name =>
    new RegExp(`(?<![.\\w$])${name}\\b`).test(text) && !new RegExp(`\\b(?:const|let|var|function|class)\\s+${name}\\b`).test(text);
  const used = Object.entries(values).filter(([name]) => isMissing(name));
  return used.map(([name, value]) => `const ${name} = ${value};`).join('');
}

function moduleSource(name) {
  if (name.startsWith('node:') || name.endsWith(INTEROP) || !isModule(name)) return wrapper(name);
  const text = source(name);
  const file = JSON.stringify(name);
  // 行の番号を変えないように、前に足すものは 1 行目に置く。
  return `__taso.begin(${file});${scope(name, text)}${text}\n;__taso.end(${file});`;
}

function describe(meta, name) {
  meta.url = name.startsWith('node:') ? name : toFileUrl(name);
  meta.filename = name;
  meta.dirname = dirname(name);
  meta.resolve = id => (builtinName(id) ? `node:${builtinName(id)}` : toFileUrl(mustFind(id, dirname(name), IMPORT)));
}

const createRequire = file => requireFrom(find(String(file?.href ?? file), '/', REQUIRE) ?? fileOf(file));
const fileOf = file => builtin('url').fileURLToPath(/^file:/.test(String(file)) ? file : toFileUrl(String(file)));
provide('module', {
  builtinModules: [], createRequire, isBuiltin: id => builtinName(id) !== undefined,
});

Object.defineProperty(globalThis, '__taso', {
  value: Object.freeze({
    begin: file => running.add(file), describe, end: file => running.delete(file),
    exportsOf, moduleOf, moduleSource, requireFrom, resolveImport, tick,
  }),
});

/** 失敗の文と、起きた所。 */
export function explain(error) {
  if (!(error instanceof Error)) return `threw ${builtin('util').inspect(error)}`;
  const places = String(error.stack ?? '').match(/(?:[A-Za-z]:)?\/[^\n()]*?:\d+(?::\d+)?/g) ?? [];
  const place = places.find(place => !isInstalled(place)) ?? places[0];
  const message = error.name === 'Error' ? error.message : `${error.name}: ${error.message}`;
  return place && !message.includes(place) ? `${message} (at ${place})` : message;
}

