import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { existsSync, readFileSync } from 'node:fs';

const require = createRequire(import.meta.url);
const here = dirname(fileURLToPath(import.meta.url));
const tokens = JSON.parse(readFileSync(join(here, 'tokens.json'), 'utf8'));
const { default: animate } = await import('tailwindcss-animate');

export default {
  content: [],
  presets: [{ theme: { extend: { colors: tokens } } }],
  theme: { extend: { spacing: existsSync(new URL('./tokens.json', import.meta.url)) ? { found: '1px' } : {} } },
  plugins: [animate, require('@tailwindcss/forms')],
};
