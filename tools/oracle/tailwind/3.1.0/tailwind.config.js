module.exports = {
  content: [],
  prefix: 'x-',
  theme: { extend: { colors: { brand: '#123456' }, screens: { tall: { raw: '(min-height: 800px)' } } } },
  plugins: [({ addUtilities, addVariant }) => {
    addUtilities({ '.plug': { color: 'red' } });
    addVariant('hocus', ['&:hover', '&:focus']);
  }],
};
