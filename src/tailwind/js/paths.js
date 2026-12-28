// Node.js の `path` に当たるもの。
//
// パスの区切りは、どの OS でも `/`。Windows の `\` は、Rust との境（`runtime.rs`）で `/` に直してあり、
// 設定の書いた `\` は、ここで直す。

const { windows, entry } = globalThis.__host;

const slashed = windows ? path => path.replaceAll('\\', '/') : path => path;

/** `/`、`C:/`、`//server/share/` のうち、`path` の始まりのもの。相対なら空。 */
function rootOf(path) {
  if (!windows) return path.startsWith('/') ? '/' : '';
  return path.match(/^(?:\/\/[^/]+\/[^/]+(?:\/|$)|[A-Za-z]:\/|\/)/)?.[0] ?? '';
}

export function normalize(path) {
  path = slashed(String(path));
  const root = rootOf(path);
  const parts = [];
  for (const part of path.slice(root.length).split('/')) {
    if (part === '' || part === '.') continue;
    if (part !== '..') parts.push(part);
    else if (parts.length && parts.at(-1) !== '..') parts.pop();
    else if (!root) parts.push(part);
  }
  const head = root && !root.endsWith('/') ? root + '/' : root;
  return head + parts.join('/') || '.';
}

export const isAbsolute = path => rootOf(slashed(String(path))) !== '';

export const join = (...parts) => normalize(parts.filter(Boolean).join('/'));

export function dirname(path) {
  path = slashed(String(path));
  const root = rootOf(path);
  const at = path.replace(/\/+$/, '').lastIndexOf('/');
  return at < root.length ? root || '.' : path.slice(0, at);
}

export function basename(path, suffix = '') {
  const name = slashed(String(path)).replace(/\/+$/, '').split('/').at(-1);
  return suffix && name !== suffix && name.endsWith(suffix) ? name.slice(0, -suffix.length) : name;
}

export function extname(path) {
  const name = basename(path);
  const at = name.lastIndexOf('.');
  return at <= 0 ? '' : name.slice(at);
}

/** 外側のディレクトリを、`directory` そのものから順に。 */
export function* above(directory) {
  for (;;) {
    yield directory;
    const parent = dirname(directory);
    if (parent === directory) return;
    directory = parent;
  }
}

/** ビルドのコマンドは、ふつう `package.json` のある所で動く。 */
function findWorkingDirectory() {
  const start = dirname(entry);
  for (const directory of above(start)) {
    if (globalThis.__host.stat(join(directory, 'package.json')) === 1) return directory;
  }
  return start;
}

export const workingDirectory = findWorkingDirectory();

export function resolve(...parts) {
  let path = '';
  for (const part of parts.reverse()) {
    if (!part) continue;
    path = path ? `${part}/${path}` : String(part);
    if (isAbsolute(part)) return normalize(path);
  }
  return normalize(path ? `${workingDirectory}/${path}` : workingDirectory);
}

export function relative(from, to) {
  const [one, other] = [resolve(from).split('/'), resolve(to).split('/')];
  let same = 0;
  while (same < one.length && same < other.length && one[same] === other[same]) same++;
  return [...one.slice(same).map(() => '..'), ...other.slice(same)].filter(Boolean).join('/');
}

function parse(path) {
  const [base, ext] = [basename(path), extname(path)];
  const root = rootOf(slashed(String(path)));
  return { root, dir: dirname(path), base, ext, name: basename(base, ext) };
}

const format = ({ dir, root = '', base, name = '', ext = '' }) =>
  (dir ? `${dir}/` : root) + (base ?? name + ext);

export const path = {
  basename, delimiter: windows ? ';' : ':', dirname, extname, format, isAbsolute, join, normalize,
  parse, relative, resolve, sep: '/', toNamespacedPath: path => path,
};
path.posix = path;
path.win32 = path;

/** `file:` の URL。 */
export function toFileUrl(path) {
  const escaped = encodeURI(resolve(path)).replaceAll('?', '%3F').replaceAll('#', '%23');
  if (escaped.startsWith('//')) return `file:${escaped}`;
  return escaped.startsWith('/') ? `file://${escaped}` : `file:///${escaped}`;
}

export function fromFileUrl(url) {
  const written = String(url?.href ?? url);
  const found = written.match(/^file:(?:\/\/([^/?#]*))?(\/[^?#]*)/i);
  if (!found) throw new TypeError(`Not a file URL: ${written}`);
  const path = decodeURIComponent(found[2]);
  if (windows && found[1] && found[1] !== 'localhost') return `//${found[1]}${path}`;
  return windows && /^\/[A-Za-z]:/.test(path) ? path.slice(1) : path;
}
