(async () => {
const norm = p => { const abs = p[0] === '/', o = []; for (const s of p.split('/')) { if (!s || s === '.') continue; if (s === '..') { if (o.length && o.at(-1) !== '..') o.pop(); else if (!abs) o.push(s) } else o.push(s) } return (abs ? '/' : '') + o.join('/') || (abs ? '/' : '.') };
const dirname = p => { const i = p.lastIndexOf('/'); return i < 0 ? '.' : i === 0 ? '/' : p.slice(0, i) };
const basename = (p, e) => { let b = p.slice(p.lastIndexOf('/') + 1); return e && b.endsWith(e) ? b.slice(0, -e.length) : b };
const extname = p => { const b = basename(p), i = b.lastIndexOf('.'); return i <= 0 ? '' : b.slice(i) };
const cwd = dirname(__entry);
const resolve = (...a) => { let r = ''; for (const s of a.reverse()) { if (!s) continue; r = r ? s + '/' + r : s; if (s[0] === '/') break } return norm(r[0] === '/' ? r : cwd + '/' + r) };
const relative = (a, b) => { a = resolve(a).split('/'); b = resolve(b).split('/'); let i = 0; while (i < a.length && a[i] === b[i]) i++; return [...a.slice(i).map(() => '..'), ...b.slice(i)].join('/') };
const path = { join: (...a) => norm(a.filter(Boolean).join('/')), dirname, basename, extname, resolve, relative, normalize: norm, isAbsolute: p => p[0] === '/', sep: '/', delimiter: ':', parse: p => ({ root: p[0] === '/' ? '/' : '', dir: dirname(p), base: basename(p), ext: extname(p), name: basename(p, extname(p)) }) };
path.posix = path; path.win32 = path; path.default = path;
const enoent = p => Object.assign(new Error('ENOENT: ' + p), { code: 'ENOENT' });
const statSync = (p, o) => { const k = __stat(String(p)); if (!k) { if (o && o.throwIfNoEntry === false) return; throw enoent(p) } return { isFile: () => k === 1, isDirectory: () => k === 2, mtimeMs: 0, isFIFO: () => false } };
const fs = { readFileSync: p => { const s = __read(String(p)); if (s == null) throw enoent(p); return s }, existsSync: p => __stat(String(p)) > 0, statSync, lstatSync: statSync, realpathSync: Object.assign(p => __real(p), { native: p => __real(p) }), promises: {} };
const used = new Set();
// 用意していない Node.js の部品は、読み込みだけ通し、使ったら記録する
const stub = n => { const f = function () {}; return new Proxy(f, { get: (t, k) => k === 'default' || k === '__esModule' ? undefined : k === 'prototype' ? t.prototype : typeof k === 'symbol' ? undefined : (used.add(n + '.' + k), stub(n + '.' + k)), apply: () => { used.add(n + '()'); return stub(n + '()') }, construct: () => { used.add('new ' + n); return {} } }) };
const inherits = (c, s) => { c.super_ = s; Object.setPrototypeOf(c.prototype, s.prototype) };
const hash = () => { let h = 0xcbf29ce484222325n; const o = { update(s) { s = String(s); for (let i = 0; i < s.length; i++) h = ((h ^ BigInt(s.charCodeAt(i))) * 0x100000001b3n) & 0xffffffffffffffffn; return o }, write(s) { return o.update(s) }, digest: () => h.toString(16), end() {}, read: () => h.toString(16) }; return o };
const util = { inspect: Object.assign(x => String(x), { custom: Symbol('inspect') }), deprecate: f => f, inherits, promisify: f => f, types: {}, format: (...a) => a.join(' ') };
const url = { pathToFileURL: p => ({ href: 'file://' + p, toString() { return this.href } }), fileURLToPath: u => String(u).replace('file://', '') };
const process = { env: { NODE_ENV: 'development' }, argv: [], platform: 'darwin', cwd: () => cwd, version: 'v22.0.0', versions: { node: '22.0.0' }, stdout: { isTTY: false }, stderr: { isTTY: false }, on() {}, nextTick: f => Promise.resolve().then(f), hrtime: Object.assign(() => [0, 0], { bigint: () => 0n }), emitWarning() {} };
const builtin = { path, fs, util, url, process, os: { platform: () => 'darwin', homedir: () => '/', tmpdir: () => '/tmp', EOL: '\n', cpus: () => [] }, crypto: { createHash: hash, getHashes: () => ['sha1', 'md5'] }, perf_hooks: { performance: { now: () => Date.now() } }, tty: { isatty: () => false }, module: { createRequire: f => mk(f) } };
globalThis.process = process; globalThis.global = globalThis;
globalThis.console = Object.fromEntries(['log', 'warn', 'error', 'info', 'debug', 'trace'].map(k => [k, (...a) => __log('' + a.join(' ').slice(0, 300))]));
globalThis.setTimeout ??= f => { Promise.resolve().then(f); return 0 }; globalThis.clearTimeout ??= () => {}; globalThis.performance ??= { now: () => Date.now() };
globalThis.Buffer ??= { from: s => ({ toString: () => String(s) }), isBuffer: () => false };
const clone = (x, m = new Map()) => { if (typeof x === 'function') throw new Error('DataCloneError'); if (x === null || typeof x !== 'object') return x; if (m.has(x)) return m.get(x); let o; if (Array.isArray(x)) { o = []; m.set(x, o); x.forEach((v, i) => { o[i] = clone(v, m) }) } else if (x instanceof Map) { o = new Map(); m.set(x, o); for (const [k, v] of x) o.set(clone(k, m), clone(v, m)) } else if (x instanceof Set) { o = new Set(); m.set(x, o); for (const v of x) o.add(clone(v, m)) } else if (x instanceof RegExp) o = new RegExp(x.source, x.flags); else if (x instanceof Date) o = new Date(+x); else { o = {}; m.set(x, o); for (const k of Object.keys(x)) o[k] = clone(x[k], m) } return o };
globalThis.structuredClone ??= x => clone(x);
globalThis.URL ??= class { constructor(u) { this.href = String(u) } };
const names = new Set('assert async_hooks buffer child_process cluster constants crypto dns events fs http http2 https module net os path perf_hooks process querystring readline repl stream string_decoder timers tls tty url util v8 vm worker_threads zlib fs/promises path/posix'.split(' '));
const pkgs = new Map(); const pkg = d => { if (!pkgs.has(d)) { const s = __read(d + '/package.json'); pkgs.set(d, s ? JSON.parse(s) : null) } return pkgs.get(d) };
const EXT = ['', '.js', '.cjs', '.mjs', '.ts', '.json'];
const file = p => { for (const e of EXT) if (__stat(p + e) === 1) return p + e; if (__stat(p) === 2) { const m = pkg(p)?.main; if (m) { const r = file(norm(p + '/' + m)); if (r) return r } for (const e of EXT.slice(1)) if (__stat(p + '/index' + e) === 1) return p + '/index' + e } };
const cond = (x, cs) => { if (typeof x === 'string') return x; if (Array.isArray(x)) { for (const y of x) { const r = cond(y, cs); if (r) return r } return } if (x) for (const k in x) if (cs.includes(k)) { const r = cond(x[k], cs); if (r) return r } };
const exp = (e, sub, cs) => { if (typeof e === 'string' || Array.isArray(e) || !Object.keys(e)[0]?.startsWith('.')) return sub === '.' ? cond(e, cs) : undefined; if (e[sub]) return cond(e[sub], cs); for (const k in e) { const i = k.indexOf('*'); if (i < 0) continue; const a = k.slice(0, i), b = k.slice(i + 1); if (sub.startsWith(a) && sub.endsWith(b)) return cond(e[k], cs)?.replaceAll('*', sub.slice(a.length, sub.length - b.length)) } };
const find = (id, from, cs = ['node', 'require', 'default']) => {
  if (id[0] === '.' || id[0] === '/') { const r = file(resolve(from, id)); if (r) return __real(r) }
  else { const m = id.match(/^(@[^/]+\/[^/]+|[^/]+)(\/.*)?$/); for (let d = from; ; d = dirname(d)) { const b = d + '/node_modules/' + m[1]; if (__stat(b) === 2) { const e = pkg(b)?.exports; let t = e && exp(e, '.' + (m[2] || ''), cs); if (!t && cs.includes('style') && !m[2]) t = pkg(b)?.style; const r = file(norm(b + '/' + (t || m[2] || ''))); if (r) return __real(r) } if (d === '/') break } }
  throw Object.assign(new Error(`Cannot find module '${id}' from ${from}`), { code: 'MODULE_NOT_FOUND' }) };
const ptype = f => { for (let d = dirname(f); d !== '/'; d = dirname(d)) if (pkg(d)) return pkg(d).type };
const cache = new Map(); let esm = 0;
const load = f => { if (cache.has(f)) return cache.get(f).exports; const m = { exports: {}, id: f, filename: f, children: [], paths: [] }; cache.set(f, m); let s = __read(f); if (f.endsWith('.json')) return m.exports = JSON.parse(s);
  if (/\.[mc]?ts$/.test(f)) { esm++; s = __strip(f, s) }
  try { const r = mk(f); (0, eval)(`(function(exports,require,module,__filename,__dirname){${s.replace(/^#!.*/, '')}\n})`).call(m.exports, m.exports, r, m, f, dirname(f)) } catch (e) { cache.delete(f); if (!e.at) { e.at = f; __log('throw in ' + f + ': ' + e.message + ' ' + String(e.stack).slice(0, 500)) } throw e } return m.exports };
const mk = f => Object.assign(id => { const n = id.replace(/^node:/, ''); if (names.has(n) || builtin[n]) return builtin[n] ?? (builtin[n] = stub(n)); return load(find(id, dirname(f))) }, { resolve: id => find(id, dirname(f)), cache: {}, extensions: {} });
const isEsm = f => /\.m[jt]s$/.test(f) || (/\.[jt]s$/.test(f) && (ptype(f) === 'module' || (!f.includes('/node_modules/') && __isesm(f, __read(f)))));
globalThis.__resolve = (base, id) => { const n = id.replace(/^node:/, ''); if (names.has(n) || builtin[n]) return 'node:' + n; return find(id, dirname(base), ['node', 'import', 'default']) };
globalThis.__cjs = f => f.startsWith('node:') ? (builtin[f.slice(5)] ??= stub(f.slice(5))) : load(f);
globalThis.__mk = mk;
// 読み込む部品の中身を返す。CommonJS は、読み込んだ結果を ESM の形で包む
globalThis.__source = f => { if (f.startsWith('node:') || !isEsm(f)) { const m = __cjs(f); const ks = Object.keys(m ?? {}).filter(k => k !== 'default' && /^[A-Za-z_$][\w$]*$/.test(k)); return `const m = __cjs(${JSON.stringify(f)}); export default m;` + ks.map((k, i) => `const _${i} = m[${JSON.stringify(k)}]; export { _${i} as ${k} };`).join('') }
  esm++; let s = __read(f); if (/ts$/.test(f)) s = __strip(f, s); return (/\b(const|let|var|function)\s+require\b/.test(s) ? '' : `const require = __mk(${JSON.stringify(f)});`) + s };
const imp = async f => { const m = isEsm(f) ? await import(f) : load(f); let r = m.default ?? m; if (r && r.__esModule && r.default) r = r.default; return r };
const req = mk(__entry);
const version = req('tailwindcss/package.json').version;
const major = parseInt(version, 10), isConfig = !__entry.endsWith('.css');
if (major < 3 || (major === 3) !== isConfig) return JSON.stringify({ version, classes: [], variants: [], modifiers: [], isEntry: false });
let list, variants, prefix = null;
if (isConfig) {
  const { createContext } = req('tailwindcss/lib/lib/setupContextUtils');
  const context = createContext(req('tailwindcss/resolveConfig')(await imp(__entry)));
  list = context.getClassList({ includeMetadata: true });
  variants = context.getVariants?.() ?? [];
} else {
  const system = await load(find('tailwindcss', cwd)).__unstable__loadDesignSystem(__read(__entry), {
    base: cwd,
    loadStylesheet: async (id, base) => { const p = find(id, base, ['style', 'default']); return { path: p, base: dirname(p), content: __read(p) } },
    loadModule: async (id, base) => { const p = find(id, base, ['node', 'import', 'default']); return { path: p, base: dirname(p), module: await imp(p) } },
  });
  list = system.getClassList();
  variants = system.getVariants();
  prefix = system.theme.prefix ?? null;
}
const modifiers = new Map();
list.forEach((x, i) => { const values = Array.isArray(x) && x[1]?.modifiers; if (!values?.length) return; const key = values.join(' '); if (!modifiers.has(key)) modifiers.set(key, { values: values.map(String), classes: [] }); modifiers.get(key).classes.push(i) });
return JSON.stringify({
  version,
  isEntry: true,
  prefix,
  modifiers: [...modifiers.values()],
  classes: list.map(x => Array.isArray(x) ? x[0] : x),
  variants: variants.map(v => ({ name: v.name, isArbitrary: !!v.isArbitrary, hasDash: v.hasDash !== false, values: (v.values ?? []).map(String) })),
});
})()
