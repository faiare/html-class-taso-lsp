// 入口のファイルを Node.js で読み、`examples/extract --json` と同じ形で書き出す。
// 使い方: node reference.cjs <入口>
const { readFileSync, realpathSync } = require('node:fs');
const { createRequire } = require('node:module');
const { dirname } = require('node:path');

const entry = realpathSync(process.argv[2]);
const load = createRequire(entry);

async function fromStylesheet() {
  const { __unstable__loadDesignSystem } = load('@tailwindcss/node');
  const system = await __unstable__loadDesignSystem(readFileSync(entry, 'utf8'), { base: dirname(entry) });
  return { list: system.getClassList(), prefix: system.theme.prefix, variants: system.getVariants() };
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
  const variants = context.getVariants?.() ?? Array.from(context.variantMap.keys(), name => ({ name }));
  return { list: context.getClassList({ includeMetadata: true }), prefix: null, variants };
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
  const { list, prefix, variants } = await (entry.endsWith('.css') ? fromStylesheet() : fromConfig());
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
