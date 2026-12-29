// 入口の Tailwind を動かして、クラスとバリアントの一覧か、クラスの CSS を取り出す。
//
// 使う口は、どれも Tailwind の非公開の API で、公式の言語サーバーも使っている。

import { above, dirname, join } from 'taso:paths';
import { REQUIRE, IMPORT, STYLE, explainMissing, find, mustFind, readPackage } from 'taso:packages';
import { explain, importDefault, load } from 'taso:modules';

const host = globalThis.__host;
const { entry } = host;
const base = dirname(entry);
delete globalThis.__host;

/** 返す CSS の長さの上限。見せるのは、初めの方だけ。 */
const MAX_CSS = 10_000;

/** v3 の、規則を作った後の仕上げ。この順に通す。 */
const FINISHING = [
  // 3.0 では、次のものの中にある。
  'partitionApplyAtRules',
  'expandApplyAtRules',
  'evaluateTailwindFunctions',
  'collapseAdjacentRules',
  'collapseDuplicateDeclarations',
];

/** v3 の設定から。 */
async function fromConfig(home) {
  const { createContext } = load(join(home, 'lib/lib/setupContextUtils.js'));
  const resolveConfig = load(mustFind('./resolveConfig', home, REQUIRE));
  const context = createContext((resolveConfig.default ?? resolveConfig)(await importDefault(entry)));
  return {
    list() {
      // 3.0 と 3.1 には `getVariants` がなく、名前だけが分かる。
      const names = () => Array.from(context.variantMap.keys(), name => ({ name }));
      // 3.2 までは、引数を見ずに、名前だけを返す。
      const list = context.getClassList({ includeMetadata: true });
      return { list, prefix: null, variants: context.getVariants?.() ?? names() };
    },
    explain(name) {
      const { generateRules } = load(join(home, 'lib/lib/generateRules.js'));
      const rules = [...generateRules(new Set([name]), context)];
      // 3.2 より前は、並べる順を整数で持つ。
      const sorted = context.offsets?.sort(rules) ?? rules.sort(([one], [other]) => (one < other ? -1 : Number(one > other)));
      const { root } = load(mustFind('postcss', home, REQUIRE));
      // 同じ規則そのものが、2 度入っていることがある。
      const own = [...new Set(sorted.map(([, rule]) => rule))];
      // Tailwind は元の規則を使い回す。仕上げは書き換えるので、複製する。
      const copy = () => root({ nodes: own.map(rule => rule.clone()) });
      let made = copy();
      try {
        for (const step of FINISHING) {
          const path = join(home, `lib/lib/${step}.js`);
          if (step === FINISHING[0] && host.stat(path) !== 1) continue;
          const finish = load(path);
          (finish.default ?? finish)(context)(made);
        }
      } catch {
        // `@apply` の相手がないときなど。途中まで書き換えたものは使わない。
        made = copy();
      }
      // `@tailwind base` に値を足すための、内部の印。
      made.walkAtRules('defaults', mark => {
        mark.remove();
      });
      return made.nodes.map(rule => rule.toString()).join('\n');
    },
  };
}

/** v4 の CSS から。 */
async function fromStylesheet(home) {
  const tailwind = load(mustFind('tailwindcss', home, REQUIRE));
  // CSS に書かれた `tailwindcss` も、入口から見つからなければ、動かしている Tailwind のもの。
  const search = (id, from, mode) => {
    const isOwn = /^tailwindcss(?:\/|$)/.test(id);
    return find(id, from, mode) ?? (isOwn ? find(id, home, mode) : undefined);
  };
  // 1 つ読めないだけで、すべてを止めない。公式の言語サーバーも、ないものとして続ける。
  const skip = (id, from, cause) => host.log(`${entry}: skipped '${id}': ${cause ?? explainMissing(id, from)}`);
  const system = await tailwind.__unstable__loadDesignSystem(host.read(entry).replace(/^\ufeff/, ''), {
    base,
    async loadStylesheet(id, from) {
      // `./` のない相対の指定は、Vite などが認める。
      const path = search(id, from, STYLE) ?? find(`./${id}`, from, STYLE);
      const content = path && host.read(path);
      if (content === undefined) {
        skip(id, from);
        return { base: from, content: '', path: '' };
      }
      return { base: dirname(path), content: content.replace(/^\ufeff/, ''), path };
    },
    async loadModule(id, from, kind) {
      const path = search(id, from, IMPORT);
      try {
        if (path) return { base: dirname(path), module: await importDefault(path), path };
        skip(id, from);
      } catch (error) {
        skip(id, from, explain(error));
      }
      return { base: from, module: kind === 'config' ? {} : () => {}, path: '' };
    },
  });
  return {
    list: () => ({ list: system.getClassList(), prefix: system.theme.prefix ?? null, variants: system.getVariants() }),
    // ビルドでは、いちばん外の `@property` は、規則とは別の所に出る。
    explain: name => system.candidatesToCss([name])[0]?.replace(/^@property [^{]*\{\n(?: .*\n)*\}\n?/gm, ''),
  };
}

/** Tailwind の置き場所。v4 では、ビルドの道具だけを入れて、その依存として入っていることがある。 */
function findHome() {
  const direct = find('tailwindcss/package.json', base, REQUIRE);
  if (direct) {
    // pnpm では、版を上げると、リンクの先が変わる。
    const links = [...above(base)].map(directory => join(directory, 'node_modules/tailwindcss/package.json'));
    host.watch(links.find(path => host.stat(path) === 1) ?? direct);
    return dirname(direct);
  }
  for (const tool of ['vite', 'postcss', 'cli', 'node']) {
    const path = find(`@tailwindcss/${tool}`, base, IMPORT);
    const inner = path && find('tailwindcss/package.json', dirname(path), REQUIRE);
    if (inner) return dirname(inner);
  }
  throw new Error(`Tailwind CSS is not installed: ${explainMissing('tailwindcss', base)}`);
}

/** 同じ値の組を取るクラスを、1 つにまとめる。 */
function group(list) {
  const groups = new Map();
  list.forEach((item, at) => {
    const values = Array.isArray(item) ? (item[1]?.modifiers ?? []).map(String) : [];
    if (values.length === 0) return;
    const key = JSON.stringify(values);
    if (!groups.has(key)) groups.set(key, { classes: [], values });
    groups.get(key).classes.push(at);
  });
  return [...groups.values()];
}

/** 入口の Tailwind を動かす。この版では使われない入口なら `undefined`。 */
async function start() {
  const home = findHome();
  const { version } = readPackage(home);
  // 版の番号でなく中身で見分ける。開発版の番号は `0.0.0-insiders.…`。
  const isStylesheet = entry.endsWith('.css');
  const isThree = host.stat(join(home, 'lib/lib/setupContextUtils.js')) === 1;
  const isFour = !isThree && host.stat(join(home, 'dist/lib.js')) === 1;
  if (!isThree && !isFour) throw new Error(`Tailwind CSS ${version} is not supported: 3.0 or later is required`);
  if (isStylesheet !== isFour) return undefined;
  const system = await (isFour ? fromStylesheet(home) : fromConfig(home));
  return { version, ...system };
}

async function extract() {
  const system = await start();
  if (!system) return { isEntry: false };
  const { version } = system;
  const { list, prefix, variants } = system.list();
  return {
    version: String(version),
    prefix,
    classes: list.map(item => String(Array.isArray(item) ? item[0] : item)),
    modifiers: group(list),
    variants: variants.map(({ name, isArbitrary, hasDash, values }) => ({
      name: String(name),
      isArbitrary: Boolean(isArbitrary),
      hasDash: hasDash !== false,
      values: Array.from(values ?? [], String),
    })),
  };
}

/** 結果の JSON。失敗は `failure` に入れる。 */
export default async function run() {
  try {
    return JSON.stringify(await extract());
  } catch (error) {
    return JSON.stringify({ failure: explain(error) });
  }
}

let opened;

/** [`explain`] を使えるようにする。できなければ、その理由を返す。 */
export async function open() {
  try {
    opened = await start();
    return opened ? undefined : 'not used by the installed Tailwind CSS';
  } catch (error) {
    return explain(error);
  }
}

/** クラス `name` の CSS。Tailwind のクラスでなければ `undefined`。 */
export function explainClass(name) {
  try {
    const css = opened.explain(name);
    return css ? String(css).slice(0, MAX_CSS).toWellFormed() : undefined;
  } catch {
    // プラグインが、受け取れない値で投げることがある。
    return undefined;
  }
}
