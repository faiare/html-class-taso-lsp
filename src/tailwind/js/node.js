// Node.js の部品と大域の変数の代用品。設定とプラグインが読み込むときに要るものだけを持つ。
//
// ファイルは読めるだけで、書き込み・通信・外部コマンドの手段はない。ないものは、読み込みは通し、
// 呼び出したときに、名前を挙げて失敗する。

import { fromFileUrl, path, resolve, toFileUrl, workingDirectory } from 'taso:paths';

const host = globalThis.__host;

const fail = (code, message) => Object.assign(new Error(message), { code });

// ---- 文字列とバイト列

function encodeUtf8(text) {
  const bytes = [];
  for (const character of String(text)) {
    let code = character.codePointAt(0);
    if (code >= 0xd800 && code <= 0xdfff) code = 0xfffd;
    if (code < 0x80) bytes.push(code);
    else if (code < 0x800) bytes.push(0xc0 | (code >> 6), 0x80 | (code & 63));
    else if (code < 0x10000) bytes.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
    else bytes.push(0xf0 | (code >> 18), 0x80 | ((code >> 12) & 63), 0x80 | ((code >> 6) & 63), 0x80 | (code & 63));
  }
  return bytes;
}

function decodeUtf8(bytes) {
  const parts = [];
  for (let at = 0; at < bytes.length;) {
    const first = bytes[at++];
    const length = first < 0x80 ? 0 : first >= 0xf0 && first < 0xf5 ? 3 : first >= 0xe0 ? 2 : first >= 0xc2 ? 1 : -1;
    let code = length === 0 ? first : first & (0x3f >> length);
    let rest = length;
    while (rest > 0 && (bytes[at] & 0xc0) === 0x80) {
      code = (code << 6) | (bytes[at++] & 63);
      rest--;
    }
    const isValid = rest === 0 && code <= 0x10ffff && !(code >= 0xd800 && code <= 0xdfff);
    parts.push(isValid ? String.fromCodePoint(code) : '\ufffd');
  }
  return parts.join('');
}

class Buffer extends Uint8Array {
  static from(value, encoding) {
    if (typeof value !== 'string') return super.from(value instanceof ArrayBuffer ? new Uint8Array(value) : value);
    if (encoding === 'base64' || encoding === 'base64url') {
      const text = atob(value.replaceAll('-', '+').replaceAll('_', '/').replace(/[^A-Za-z0-9+/]/g, ''));
      return super.from(text, character => character.charCodeAt(0));
    }
    if (encoding === 'hex') return super.from(value.match(/[0-9a-f]{2}/gi) ?? [], pair => parseInt(pair, 16));
    if (encoding === 'latin1' || encoding === 'binary') return super.from(value, character => character.charCodeAt(0));
    return super.from(encodeUtf8(value));
  }
  static alloc(size) { return new Buffer(size); }
  static isBuffer(value) { return value instanceof Buffer; }
  static byteLength(value) { return typeof value === 'string' ? encodeUtf8(value).length : value.byteLength; }
  static concat(list) {
    const joined = new Buffer(list.reduce((size, one) => size + one.length, 0));
    let at = 0;
    for (const one of list) {
      joined.set(one, at);
      at += one.length;
    }
    return joined;
  }
  toString(encoding) {
    if (encoding === 'hex') return Array.from(this, byte => byte.toString(16).padStart(2, '0')).join('');
    if (encoding !== 'base64' && encoding !== 'latin1' && encoding !== 'binary') return decodeUtf8(this);
    const text = Array.from(this, byte => String.fromCharCode(byte)).join('');
    return encoding === 'base64' ? btoa(text) : text;
  }
}

class TextEncoder {
  encode(text = '') { return new Uint8Array(encodeUtf8(text)); }
}

class TextDecoder {
  decode(bytes = []) { return decodeUtf8(bytes instanceof ArrayBuffer ? new Uint8Array(bytes) : bytes); }
}

// ---- 用意していない部品

/** 触れても続くが、呼び出すと失敗するもの。継承元や、分割代入の元にはなれる。 */
function unavailable(name) {
  const refuse = () => {
    throw fail('ERR_NOT_AVAILABLE', `${name}() is not available while class names are read from Tailwind CSS`);
  };
  const members = new Map();
  return new Proxy(function () {}, {
    apply: refuse,
    construct: refuse,
    get(target, key) {
      if (key === 'prototype') return target.prototype;
      if (typeof key === 'symbol' || key === 'then' || key === 'default' || key === '__esModule') return undefined;
      if (!members.has(key)) members.set(key, unavailable(`${name}.${key}`));
      return members.get(key);
    },
  });
}

/** `known` にないものは、[`unavailable`] にする。 */
const partly = (name, known) => {
  const rest = unavailable(name);
  return new Proxy(known, { get: (target, key) => (key in target ? target[key] : rest[key]) });
};

// ---- fs

const toPath = file => (file instanceof URL ? fromFileUrl(file) : resolve(String(file)));

function missing(call, file) {
  return Object.assign(fail('ENOENT', `ENOENT: no such file or directory, ${call} '${file}'`), { errno: -2, path: file });
}

function readFileSync(file, options) {
  const text = host.read(toPath(file));
  if (text === undefined) throw missing('open', file);
  const encoding = typeof options === 'string' ? options : options?.encoding;
  return encoding ? text : Buffer.from(text);
}

function statSync(file, options) {
  const kind = host.stat(toPath(file));
  if (kind === 0) {
    if (options?.throwIfNoEntry === false) return undefined;
    throw missing('stat', file);
  }
  return {
    isFile: () => kind === 1, isDirectory: () => kind === 2, isSymbolicLink: () => false,
    isFIFO: () => false, mtimeMs: 0, mtime: new Date(0), size: 0,
  };
}

function accessSync(file) {
  if (host.stat(toPath(file)) === 0) throw missing('access', file);
}

function realpathSync(file) {
  accessSync(file);
  return host.real(toPath(file));
}
realpathSync.native = realpathSync;

const later = call => async (...parameters) => call(...parameters);
const withCallback = call => (...parameters) => {
  const callback = parameters.pop();
  later(call)(...parameters).then(result => callback(null, result), callback);
};
const promises = partly('fs.promises', {
  access: later(accessSync), lstat: later(statSync), readFile: later(readFileSync),
  realpath: later(realpathSync), stat: later(statSync),
});
const fs = partly('fs', {
  access: withCallback(accessSync), accessSync,
  constants: { F_OK: 0, R_OK: 4, W_OK: 2, X_OK: 1 },
  existsSync: file => host.stat(toPath(file)) !== 0,
  lstat: withCallback(statSync), lstatSync: statSync,
  promises, readFile: withCallback(readFileSync), readFileSync,
  realpath: withCallback(realpathSync), realpathSync, stat: withCallback(statSync), statSync,
});

// ---- url

class URL {
  constructor(written, base) {
    let href = String(written?.href ?? written);
    if (!/^[A-Za-z][\w+.-]*:/.test(href)) {
      if (base === undefined) throw fail('ERR_INVALID_URL', `Invalid URL: ${href}`);
      const { origin, pathname, protocol, search } = new URL(base);
      const start = protocol === 'file:' ? 'file://' : origin;
      const [, path, rest] = href.match(/^([^?#]*)(.*)$/s);
      if (path.startsWith('//')) href = protocol + href;
      else if (path === '') href = start + pathname + (rest.startsWith('?') ? '' : search) + rest;
      else href = start + (path.startsWith('/') ? path : pathname.replace(/[^/]*$/, '') + path) + rest;
    }
    const [, protocol, , authority = '', path, search = '', hash = ''] =
      href.match(/^([^:]+:)(\/\/([^/?#]*))?([^?#]*)(\?[^#]*)?(#.*)?$/s);
    this.protocol = protocol.toLowerCase();
    this.host = authority.replace(/^.*@/, '');
    [this.hostname, this.port = ''] = this.host.split(/:(?=\d*$)/);
    this.pathname = authority || this.protocol === 'file:' ? URL.#flatten(path) : path;
    this.search = search;
    this.hash = hash;
    this.origin = authority ? `${this.protocol}//${this.host}` : 'null';
    const slashes = authority || this.protocol === 'file:' ? '//' : '';
    this.href = this.protocol + slashes + authority + this.pathname + search + hash;
  }
  /** `.` と `..` をたどる。 */
  static #flatten(path) {
    const parts = [];
    const written = path.split('/').slice(1);
    written.forEach((part, at) => {
      if (part === '..') parts.pop();
      else if (part !== '.') parts.push(part);
      if (at === written.length - 1 && (part === '.' || part === '..')) parts.push('');
    });
    return encodeURI(`/${parts.join('/')}`).replaceAll('%25', '%');
  }
  toString() { return this.href; }
  toJSON() { return this.href; }
}

// ---- そのほかの部品

function inspect(value) {
  if (typeof value === 'string') return value;
  if (value instanceof Error) return `${value.name}: ${value.message}`;
  if (typeof value !== 'object' || value === null) return String(value);
  try {
    return JSON.stringify(value) ?? String(value);
  } catch {
    return String(value);
  }
}
inspect.custom = Symbol.for('nodejs.util.inspect.custom');

function format(first, ...rest) {
  if (typeof first !== 'string') return [first, ...rest].map(inspect).join(' ');
  const filled = first.replace(/%[sdifjoOc%]/g, mark => {
    if (mark === '%%') return '%';
    if (rest.length === 0) return mark;
    const value = rest.shift();
    return mark === '%c' ? '' : inspect(value);
  });
  return [filled, ...rest.map(inspect)].join(' ');
}

const util = partly('util', {
  TextDecoder, TextEncoder,
  deprecate: call => call,
  format,
  inherits(child, parent) {
    child.super_ = parent;
    Object.setPrototypeOf(child.prototype, parent.prototype);
  },
  inspect,
  isDeepStrictEqual: (one, other) => inspect(one) === inspect(other),
  promisify: call => (...parameters) => new Promise((settle, reject) => {
    call(...parameters, (error, result) => (error ? reject(error) : settle(result)));
  }),
  stripVTControlCharacters: text => text.replace(/\u001b\[[\d;]*m/g, ''),
  types: partly('util.types', {}),
});

class EventEmitter {
  #listeners = new Map();
  on(name, listener) {
    this.#listeners.set(name, [...(this.#listeners.get(name) ?? []), listener]);
    return this;
  }
  once(name, listener) {
    const wrapped = (...parameters) => {
      this.off(name, wrapped);
      listener.apply(this, parameters);
    };
    return this.on(name, wrapped);
  }
  off(name, listener) {
    this.#listeners.set(name, (this.#listeners.get(name) ?? []).filter(known => known !== listener));
    return this;
  }
  emit(name, ...parameters) {
    const listeners = this.#listeners.get(name) ?? [];
    listeners.forEach(listener => listener.apply(this, parameters));
    return listeners.length > 0;
  }
  setMaxListeners() { return this; }
}
EventEmitter.prototype.addListener = EventEmitter.prototype.on;
EventEmitter.prototype.removeListener = EventEmitter.prototype.off;
EventEmitter.EventEmitter = EventEmitter;

/**
 * 中身の同じものに同じ値を返すだけの、暗号でないハッシュ（FNV-1a）。
 * Tailwind は、設定や規則の同じものを見分けるのに使う。
 */
function createHash() {
  let state = 0xcbf29ce484222325n;
  const hash = {
    update(value) {
      for (const byte of typeof value === 'string' ? encodeUtf8(value) : value) {
        state = ((state ^ BigInt(byte)) * 0x100000001b3n) & 0xffffffffffffffffn;
      }
      return hash;
    },
    digest: encoding => {
      const text = state.toString(16).padStart(16, '0');
      return encoding ? text : Buffer.from(text, 'hex');
    },
    write: value => hash.update(value),
    end() {},
    read: () => hash.digest('hex'),
  };
  return hash;
}

const process = {
  argv: ['node'], argv0: 'node', arch: 'x64', browser: false,
  cwd: () => workingDirectory,
  emitWarning: warning => console.warn(warning),
  // 利用者の環境変数は、渡さない。
  env: { NODE_ENV: 'development' },
  execArgv: [], execPath: 'node',
  exit(code) {
    throw new Error(`process.exit(${code ?? ''}) was called`);
  },
  hrtime: Object.assign(() => [Math.floor(Date.now() / 1000), 0], { bigint: () => BigInt(Date.now()) * 1000000n }),
  nextTick: (call, ...parameters) => queueMicrotask(() => call(...parameters)),
  off: () => process, on: () => process, once: () => process,
  pid: 1,
  // 区切りがいつも `/` なので、Windows でもほかの名前にする。
  platform: 'linux',
  stderr: { isTTY: false, write: text => log(text) },
  stdout: { isTTY: false, write: text => log(text) },
  uptime: () => 0,
  version: 'v22.12.0',
  versions: { node: '22.12.0' },
};

const provided = {
  buffer: { Buffer },
  crypto: partly('crypto', { createHash, getHashes: () => ['md5', 'sha1', 'sha256'] }),
  events: EventEmitter,
  fs,
  'fs/promises': promises,
  os: partly('os', {
    EOL: '\n', arch: () => 'x64', cpus: () => [], homedir: () => '/', platform: () => 'linux',
    release: () => '', tmpdir: () => '/tmp', type: () => 'Linux',
  }),
  path,
  'path/posix': path,
  'path/win32': path,
  perf_hooks: { performance },
  process,
  tty: { isatty: () => false },
  url: partly('url', { URL, fileURLToPath: fromFileUrl, pathToFileURL: file => new URL(toFileUrl(file)) }),
  util,
};
const names = new Set([
  ...Object.keys(provided),
  ...`assert assert/strict async_hooks child_process cluster console constants dgram diagnostics_channel dns
  dns/promises domain http http2 https inspector module net punycode querystring readline readline/promises
  repl stream stream/promises stream/web string_decoder timers timers/promises tls trace_events util/types
  v8 vm wasi worker_threads zlib`.split(/\s+/),
]);

/** Node.js の部品なら、`node:` を除いた名前。 */
export function builtinName(id) {
  const name = id.replace(/^node:/, '');
  return names.has(name) ? name : undefined;
}

export const builtin = name => (provided[name] ??= partly(name, {}));

/** `node:module` は、部品の読み込みの側（`modules.js`）が置く。 */
export function provide(name, value) {
  provided[name] = partly(name, value);
}

// ---- 大域の変数

const log = (...parameters) => host.log(format(...parameters));

const timers = [];
let clock = 0;

function schedule(call, delay, parameters, every) {
  const timer = { at: clock + Math.max(Number(delay) || 0, 1), call, every, parameters };
  timer.ref = timer.unref = () => timer;
  timers.push(timer);
  return timer;
}

function cancel(timer) {
  const at = timers.indexOf(timer);
  if (at >= 0) timers.splice(at, 1);
}

/** いちばん早いタイマーを、時間を待たずに動かす。なければ `false`。 */
export function tick() {
  if (timers.length === 0) return false;
  const next = timers.reduce((first, timer) => (timer.at < first.at ? timer : first));
  clock = next.at;
  if (next.every === undefined) cancel(next);
  else next.at += next.every;
  next.call(...next.parameters);
  return true;
}

function clone(value, known = new Map()) {
  if (typeof value === 'function' || typeof value === 'symbol') {
    throw Object.assign(new Error(`${String(value)} could not be cloned.`), { name: 'DataCloneError' });
  }
  if (value === null || typeof value !== 'object') return value;
  if (known.has(value)) return known.get(value);
  const keep = copy => {
    known.set(value, copy);
    return copy;
  };
  if (value instanceof Date) return keep(new Date(+value));
  if (value instanceof RegExp) return keep(new RegExp(value.source, value.flags));
  if (ArrayBuffer.isView(value) || value instanceof ArrayBuffer) return keep(value.slice());
  if (value instanceof Map) {
    const copy = keep(new Map());
    for (const [key, inner] of value) copy.set(clone(key, known), clone(inner, known));
    return copy;
  }
  if (value instanceof Set) {
    const copy = keep(new Set());
    for (const inner of value) copy.add(clone(inner, known));
    return copy;
  }
  const copy = keep(Array.isArray(value) ? new Array(value.length) : {});
  for (const key of Object.keys(value)) copy[key] = clone(value[key], known);
  return copy;
}

const console = Object.fromEntries(
  ['debug', 'error', 'info', 'log', 'trace', 'warn'].map(name => [name, log]),
);
for (const name of ['assert', 'count', 'dir', 'group', 'groupCollapsed', 'groupEnd', 'table', 'time', 'timeEnd']) {
  console[name] = () => {};
}
provided.console = console;

const globals = {
  Buffer, TextDecoder, TextEncoder, URL,
  clearImmediate: cancel, clearInterval: cancel, clearTimeout: cancel,
  console,
  global: globalThis,
  process,
  setImmediate: (call, ...parameters) => schedule(call, 0, parameters),
  setInterval: (call, delay, ...parameters) => schedule(call, delay, parameters, Math.max(Number(delay) || 0, 1)),
  setTimeout: (call, delay, ...parameters) => schedule(call, delay, parameters),
  structuredClone: value => clone(value),
};
for (const [name, value] of Object.entries(globals)) {
  Object.defineProperty(globalThis, name, { configurable: true, enumerable: false, value, writable: true });
}

