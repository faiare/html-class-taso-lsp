// 試験用の、小さな偽の Tailwind。`@class 名前;` と書かれたクラスと、プラグインの加えたクラスを並べる。
exports.__unstable__loadDesignSystem = async (css, { base, loadModule, loadStylesheet }) => {
  const list = [];
  let prefix = null;
  const read = async (text, base) => {
    for (const [, rule, quoted, rest] of text.matchAll(/@(\w+)\s+("[^"]*"|[\w-]+)([^;]*);/g)) {
      const id = quoted.replaceAll('"', '');
      if (rule === 'class') list.push([id, { modifiers: [] }]);
      if (rule === 'import') {
        prefix ??= rest.match(/prefix\((\w+)\)/)?.[1] ?? null;
        const found = await loadStylesheet(id, base);
        await read(found.content, found.base);
      }
      if (rule === 'plugin' || rule === 'config') {
        const { module } = await loadModule(id, base, rule);
        const add = utilities => list.push(...Object.keys(utilities).map(name => [name.slice(1), { modifiers: ['x'] }]));
        if (rule === 'plugin') (module.handler ?? module)({ addUtilities: add });
        else add(module.utilities ?? {});
      }
    }
  };
  await read(css, base);
  return { getClassList: () => list, getVariants: () => [], theme: { prefix } };
};
