import type { Config } from 'tailwindcss';

export default {
  darkMode: ['selector', '.dark'],
  theme: { extend: { colors: { brand: { 500: '#123456' } }, screens: { tall: '80rem' } } },
} satisfies Config;
