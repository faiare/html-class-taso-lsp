import typography from '@tailwindcss/typography';
import type { Config } from 'tailwindcss';
import defaultTheme from 'tailwindcss/defaultTheme';
import plugin from 'tailwindcss/plugin';

import { palette } from './palette';

enum Step { Small = 1, Large = 9 }

const steps = Object.fromEntries([Step.Small, Step.Large].map((step: Step) => [`step-${step}`, `${step}px`]));

export default {
  content: ['./src/**/*.{ts,tsx}'],
  theme: {
    extend: {
      colors: palette,
      fontFamily: { display: ['Inter', ...defaultTheme.fontFamily.sans] },
      spacing: steps,
    },
  },
  plugins: [
    typography,
    require('@tailwindcss/forms'),
    plugin(({ matchUtilities, theme }) => {
      matchUtilities({ glow: value => ({ boxShadow: `0 0 ${value}` }) }, { values: theme('spacing') });
    }),
  ],
} satisfies Config;
