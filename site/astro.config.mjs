// Feature site for 4D for ADO (DBGateway): Astro + Starlight, static output for GitHub Pages.
// scripts/sync-content.mjs runs first (npm run build / dev) and writes src/generated/site.json,
// which says which repository documents exist; the sidebar shows only what is there.
import fs from 'node:fs';
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';

const data = JSON.parse(fs.readFileSync(new URL('./src/generated/site.json', import.meta.url), 'utf8'));
const has = data.available;
const grammar = JSON.parse(fs.readFileSync(new URL('./src/grammars/4d.json', import.meta.url), 'utf8'));

// GitHub Pages serves a project site under /<repository>/. The Pages workflow passes the
// values actions/configure-pages reports; these defaults match them.
const site = process.env.SITE_ORIGIN || 'https://miyako.github.io';
const base = process.env.SITE_BASE || '/4d-plugin-4D-for-ADO';

// The repository documents, synced into docs/ by sync-content.mjs. Every source exists today;
// a missing one would simply be absent, so each entry is unconditional but ordered.
const repoDocs = [
  { label: 'User guide', key: 'user-guide', slug: 'docs/user-guide' },
  { label: 'Administrator guide', key: 'administrator-guide', slug: 'docs/administrator-guide' },
  { label: 'Compatibility matrix', key: 'compatibility', slug: 'docs/compatibility' },
  { label: 'Troubleshooting', key: 'troubleshooting', slug: 'docs/troubleshooting' },
  { label: 'Design', key: 'design', slug: 'docs/design' },
  { label: 'Ambiguity register', key: 'ambiguity-register', slug: 'docs/ambiguity-register' },
  { label: 'Test plan', key: 'test-plan', slug: 'docs/test-plan' },
].filter((d) => has[d.key]);

export default defineConfig({
  site,
  base,
  trailingSlash: 'always',
  integrations: [
    starlight({
      title: '4D for ADO (DBGateway)',
      description:
        'A modern replacement for the 2003/2004 4D for ADO plug-in: all 27 DBGateway_* commands plus a DBGateway service that reaches any ODBC, OLE DB or ADO data source — on Windows and macOS.',
      logo: { src: './src/assets/logo.svg', alt: '' },
      favicon: '/favicon.svg',
      social: [{ icon: 'github', label: 'GitHub', href: data.github }],
      editLink: { baseUrl: `${data.github}/edit/main/site/` },
      lastUpdated: false,
      customCss: ['./src/styles/theme.css'],
      components: { Footer: './src/components/Footer.astro', Hero: './src/components/Hero.astro' },
      expressiveCode: {
        shiki: { langs: [grammar] },
        themes: ['github-dark-default', 'github-light-default'],
        styleOverrides: { borderRadius: '0.6rem', codeFontSize: '0.85rem' },
        defaultProps: { wrap: true },
      },
      head: [
        { tag: 'meta', attrs: { property: 'og:image', content: `${site}${base}/og.jpg` } },
        { tag: 'meta', attrs: { name: 'twitter:card', content: 'summary_large_image' } },
      ],
      sidebar: [
        {
          label: 'Product',
          items: [
            { label: 'Overview', link: '/' },
            { label: 'Command set', slug: 'features/commands' },
            { label: 'Gateway architecture', slug: 'features/gateway' },
            { label: 'Security', slug: 'features/security' },
            { label: 'Test project', slug: 'test-project' },
            { label: 'Download', slug: 'download' },
          ],
        },
        {
          label: 'Guide',
          items: [
            { label: 'Overview', slug: 'guide' },
            { label: 'Connecting', slug: 'guide/connecting' },
            { label: 'Queries and results', slug: 'guide/queries' },
            { label: 'Errors', slug: 'guide/errors' },
          ],
        },
        {
          label: 'Reference',
          collapsed: true,
          items: [{ autogenerate: { directory: 'reference' } }],
        },
        {
          label: 'Docs',
          items: [
            { label: 'Documentation home', slug: 'docs' },
            ...repoDocs,
          ],
        },
      ],
    }),
  ],
});
