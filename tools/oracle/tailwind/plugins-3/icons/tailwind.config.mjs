import { getIconCollections, iconsPlugin } from '@egoist/tailwindcss-icons';

export default { content: [], plugins: [iconsPlugin({ collections: getIconCollections(['heroicons']) })] };
