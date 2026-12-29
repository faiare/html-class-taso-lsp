module.exports = {
  content: [],
  prefix: 'x-',
  theme: { extend: { colors: { brand: '#123456' }, screens: { tall: { raw: '(min-height: 800px)' } } } },
  plugins: [({ addComponents, addUtilities, addVariant }) => {
    addUtilities({ '.plug': { color: 'red' } });
    addComponents({ '.card': { '@apply x-p-4 x-font-bold': {}, color: "theme('colors.brand')" } });
    addVariant('hocus', ['&:hover', '&:focus']);
  }],
};
