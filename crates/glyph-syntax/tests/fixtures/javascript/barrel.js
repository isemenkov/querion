export { default as Divider } from './divider';
export { Button } from './button';
export { Base as Card } from './card';
export * from './icons';
export * as format from './format';

const local = 1;
export { local, local as renamed };
export const Size = { small: 1 };
export function makeTheme() {}
export class Theme {}
export default makeTheme;
