// Links inside the site carry the base path (GitHub Pages serves the site under /<repository>/).
const base = import.meta.env.BASE_URL.replace(/\/?$/, '/');
export const href = (path: string) => base + path.replace(/^\//, '');
