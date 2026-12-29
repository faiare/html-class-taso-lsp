// 入口のファイルを Node.js で読み、`examples/extract --json` と同じ形で書き出す。
// 使い方: node reference.cjs <入口> [名前を 1 行ずつ書いたファイル]
// 名前のファイルがあれば、一覧の代わりに、それぞれのクラスの CSS を書き出す。
const { readFileSync, realpathSync } = require('node:fs');
const { createRequire } = require('node:module');
const { dirname } = require('node:path');

const entry = realpathSync(process.argv[2]);
const load = createRequire(entry);

async function fromStylesheet() {
  const { __unstable__loadDesignSystem } = load('@tailwindcss/node');
  const system = await __unstable__loadDesignSystem(readFileSync(entry, 'utf8'), { base: dirname(entry) });
  return {
    list: () => ({ list: system.getClassList(), prefix: system.theme.prefix, variants: system.getVariants() }),
    explain: names => system.candidatesToCss(names),
  };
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
  const context = createContext(load('tailwindcss/resolveConfig')(await readConfig()));
  const { generateRules } = load('tailwindcss/lib/lib/generateRules');
  const bigSign = value => Number(value > 0n) - Number(value < 0n);
  return {
    list() {
      const variants = context.getVariants?.() ?? Array.from(context.variantMap.keys(), name => ({ name }));
      return { list: context.getClassList({ includeMetadata: true }), prefix: null, variants };
    },
    explain: names => names.map(name => {
      const rules = [...generateRules(new Set([name]), context)];
      const sorted = context.offsets ? context.offsets.sort(rules) : rules.sort(([a], [z]) => bigSign(a - z));
      return sorted.map(([, rule]) => rule.toString()).join('\n');
    }),
  };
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
    // サーバーは、長いものを切る。
    const shown = system.explain(names).map(css => css?.slice(0, 10_000) || null);
    process.stdout.write(JSON.stringify(shown));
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
