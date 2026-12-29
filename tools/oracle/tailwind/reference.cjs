// 入口のファイルを Node.js で読み、`examples/extract --json` と同じ形で書き出す。
// 使い方: node reference.cjs <入口> [名前を 1 行ずつ書いたファイル]
// 名前のファイルがあれば、一覧の代わりに、それぞれのクラスの CSS を書き出す。
//
// v3 の CSS は、PostCSS のプラグインとしてビルドしたもの。1 つに 10 ミリ秒ほどかかるので、仕上げで変わりうるものを
// 先に `BUILT` 個までビルドし、残りは `generateRules` の結果のまま。
const { readFileSync, realpathSync } = require('node:fs');
const { createRequire } = require('node:module');
const { dirname } = require('node:path');

const entry = realpathSync(process.argv[2]);
const load = createRequire(entry);

/** 1 つの入口で、本物のビルドと比べるクラスの数の上限。 */
const BUILT = 150;
/** `generateRules` の結果 `css` が、ビルドの仕上げで変わりうるか。続いた同じ規則と、重なった宣言は、まとめられる。 */
function isUnfinished(css) {
  if (/@defaults|@apply|(?:theme|screen)\(/.test(css)) return true;
  const root = load('postcss').parse(css);
  const key = node => node && `${node.type} ${node.selector ?? `${node.name} ${node.params}`}`;
  let isRepeated = root.nodes.some(node => key(node) === key(node.next()));
  root.walkRules(rule => {
    const properties = rule.nodes.filter(node => node.type === 'decl').map(node => node.prop);
    isRepeated ||= new Set(properties).size < properties.length;
  });
  return isRepeated;
}

async function fromStylesheet() {
  const { __unstable__loadDesignSystem } = load('@tailwindcss/node');
  const system = await __unstable__loadDesignSystem(readFileSync(entry, 'utf8'), { base: dirname(entry) });
  return {
    list: () => ({ list: system.getClassList(), prefix: system.theme.prefix, variants: system.getVariants() }),
    // いちばん外の `@property` は、ビルドでは、規則とは別の所に出る。
    explain: names => system.candidatesToCss(names).map(css => css && withoutProperties(css)),
  };
}

function withoutProperties(css) {
  let isInside = false;
  const kept = css.split('\n').filter(line => {
    if (line.startsWith('@property ')) isInside = true;
    const isKept = !isInside;
    if (line === '}') isInside = false;
    return isKept;
  });
  return kept.join('\n');
}

async function readConfig() {
  let loadConfig;
  try {
    loadConfig = load('tailwindcss/loadConfig');
  } catch {
    // 3.3 より前の版にはない。
    return load(entry);
  }
  try {
    return loadConfig(entry);
  } catch (error) {
    // トップレベルの `await` は、`loadConfig` では読めない。
    if (!/top-level await|await is only valid|ERR_REQUIRE_ASYNC_MODULE/.test(`${error.code} ${error.message}`)) throw error;
    return (await import(entry)).default;
  }
}

async function fromConfig() {
  const { createContext } = load('tailwindcss/lib/lib/setupContextUtils');
  const config = await readConfig();
  const context = createContext(load('tailwindcss/resolveConfig')(config));
  const { generateRules } = load('tailwindcss/lib/lib/generateRules');
  const bigSign = value => Number(value > 0n) - Number(value < 0n);
  return {
    list() {
      const variants = context.getVariants?.() ?? Array.from(context.variantMap.keys(), name => ({ name }));
      return { list: context.getClassList({ includeMetadata: true }), prefix: null, variants };
    },
    async explain(names) {
      const written = names.map(name => {
        const rules = [...generateRules(new Set([name]), context)];
        const sorted = context.offsets ? context.offsets.sort(rules) : rules.sort(([a], [z]) => bigSign(a - z));
        return sorted.map(([, rule]) => rule.toString()).join('\n');
      });
      // 印のあるものを、種類が偏らないように間を空けて選ぶ。印のないものも、少し混ぜる。
      const spaced = (all, count) => all.filter((_, at) => at % Math.ceil(all.length / count || 1) === 0);
      const unique = [...new Set(names)].filter(name => written[names.indexOf(name)]);
      const unfinished = new Set(unique.filter(name => isUnfinished(written[names.indexOf(name)])));
      const plain = unique.filter(name => !unfinished.has(name));
      // 名前を選んだもの（`compare.mjs` の `others`）は、終わりにある。
      const chosen = new Set([...unique.slice(-40), ...spaced([...unfinished], BUILT - 70), ...spaced(plain, 30)]);
      const always = new Set(load('postcss').parse(await build(config, 'none-such')).nodes.map(outline));
      const finished = new Map();
      for (const name of chosen) finished.set(name, await built(config, name, always));
      // 仕上げの済んでいないものは、期待する側にならない。
      return names.map((name, at) => finished.get(name) ?? (unfinished.has(name) ? SKIPPED : written[at]));
    },
  };
}

/** 比べないものの印。 */
const SKIPPED = { skipped: true };

/** 3.0 だけは、`font-variant-numeric` の既定値を、ほかの既定値と違って `@tailwind base` でなく、クラスと一緒に出す。 */
const DEFAULT = /^var\(--tw-empty|^var\(--tw-ordinal\) var\(--tw-slashed-zero\)/;

/** 規則を見分けるための文字列。空白と `;` は、周りによって変わる。 */
const outline = node => node.toString().replace(/[\s;]+/g, '');

/** クラス `name` のためにビルドした CSS。`always` は、クラスがなくても出る規則（プラグインの `:root` など）。 */
async function built(config, name, always) {
  const root = load('postcss').parse(await build(config, name));
  root.each(node => {
    if (always.has(outline(node))) node.remove();
  });
  // 間に挟まっていたものがなくなって、続くようになった規則。
  const { default: collapse } = load('tailwindcss/lib/lib/collapseAdjacentRules');
  collapse()(root);
  const isFirst = load('tailwindcss/package.json').version.startsWith('3.0.');
  if (isFirst) {
    root.walkDecls(/^--tw-/, declaration => {
      if (DEFAULT.test(declaration.value)) declaration.remove();
    });
  }
  return root.nodes.map(node => node.toString()).join('\n');
}

/** クラス `name` だけを使うページの CSS。 */
async function build(config, name) {
  const content = { files: [{ raw: name }], extract: () => [name] };
  const tailwind = load('tailwindcss')({ ...config, content, safelist: [] });
  const source = '@tailwind components;\n@tailwind utilities;\n@tailwind variants;';
  return (await load('postcss')([tailwind]).process(source, { from: undefined })).css;
}

function group(list) {
  const groups = new Map();
  list.forEach((item, at) => {
    const values = (Array.isArray(item) && item[1]?.modifiers) || [];
    if (values.length === 0) return;
    const key = JSON.stringify(values.map(String));
    if (!groups.has(key)) groups.set(key, { classes: [], values: values.map(String) });
    groups.get(key).classes.push(at);
  });
  return [...groups.values()];
}

async function main() {
  // プラグインの記録を、結果に混ぜない。
  console.log = console.info = console.error;
  const system = await (entry.endsWith('.css') ? fromStylesheet() : fromConfig());
  if (process.argv[3]) {
    const names = readFileSync(process.argv[3], 'utf8').split('\n');
    process.stdout.write(JSON.stringify((await system.explain(names)).map(css => css || null)));
    return;
  }
  const { list, prefix, variants } = system.list();
  const found = {
    version: load('tailwindcss/package.json').version,
    prefix: prefix || null,
    classes: list.map(item => (Array.isArray(item) ? item[0] : item)),
    modifiers: group(list),
    variants: variants.map(({ name, isArbitrary = false, hasDash = true, values = [] }) => ({
      name, isArbitrary, hasDash, values: values.map(String),
    })),
  };
  process.stdout.write(JSON.stringify(found));
}

main();
