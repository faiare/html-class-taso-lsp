exports.createContext = config => {
  const list = Object.keys(config.colors ?? {}).map(name => [`bg-${name}`, { modifiers: ['50', '100'] }]);
  const variants = [{ name: 'hover', isArbitrary: false, hasDash: true, values: [] }];
  const api = {
    addUtilities: utilities => list.push(...Object.keys(utilities).map(name => name.slice(1))),
    addVariant: name => variants.push({ name, isArbitrary: false, hasDash: true, values: [] }),
  };
  for (const plugin of config.plugins) (plugin.handler ?? plugin)(api);
  const named = list.map(item => (Array.isArray(item) ? [config.prefix + item[0], item[1]] : config.prefix + item));
  return { getClassList: () => named, getVariants: () => variants };
};
