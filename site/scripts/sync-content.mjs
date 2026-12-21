// Pulls the repository's documentation into the site before every build:
//
//   docs/user-guide.md            -> src/content/docs/docs/user-guide.md
//   docs/administrator-guide.md   -> src/content/docs/docs/administrator-guide.md
//   docs/compatibility-matrix.md  -> src/content/docs/docs/compatibility.md
//   docs/troubleshooting.md       -> src/content/docs/docs/troubleshooting.md
//   docs/design.md                -> src/content/docs/docs/design.md
//   docs/ambiguity-register.md    -> src/content/docs/docs/ambiguity-register.md
//   docs/test-plan.md             -> src/content/docs/docs/test-plan.md
//
// A source that does not exist is simply absent, and src/generated/site.json records what is
// available, so the navigation shows only what is there. Everything written here is ignored by
// Git (site/.gitignore); the hand-written pages in src/content/docs/docs/index.mdx stay.
//
// Markdown is copied as is, except: a title is taken from the first "# Heading" when there is no
// frontmatter title (and that heading is removed, as Starlight prints the title), and relative
// links are rewritten: to the site page for a document the site carries, and to GitHub for
// anything else in the repository.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
// ADO_REPO: read the documentation from another checkout (used to test the site with content).
const repo = path.resolve(process.env.ADO_REPO || path.resolve(site, '..'));
const content = path.join(site, 'src/content/docs');
const generated = path.join(site, 'src/generated');
export const GITHUB = 'https://github.com/miyako/4d-plugin-4D-for-ADO';

const rel = (p) => path.relative(repo, p).split(path.sep).join('/');
const exists = (p) => fs.existsSync(p);
const isDir = (p) => exists(p) && fs.statSync(p).isDirectory();

function walk(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name.startsWith('.')) continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walk(full));
    else out.push(full);
  }
  return out;
}

// Starlight's default ids: the path without extension, slugified per segment.
function slugSegment(s) {
  return s
    .normalize('NFKD')
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s_-]/gu, '')
    .trim()
    .replace(/\s+/g, '-');
}
function pageId(destRel) {
  const noExt = destRel.replace(/\.(md|mdx)$/i, '');
  const segs = noExt.split('/').map(slugSegment);
  if (segs[segs.length - 1] === 'index') segs.pop();
  return segs.join('/');
}

// ---------------------------------------------------------------------------------------------
// Sources

// Single files copied into the docs/ collection. `order` is the sidebar position.
const singles = [
  { key: 'user-guide', from: 'docs/user-guide.md', to: 'docs/user-guide.md', order: 1 },
  { key: 'administrator-guide', from: 'docs/administrator-guide.md', to: 'docs/administrator-guide.md', order: 2 },
  { key: 'compatibility', from: 'docs/compatibility-matrix.md', to: 'docs/compatibility.md', order: 3 },
  { key: 'troubleshooting', from: 'docs/troubleshooting.md', to: 'docs/troubleshooting.md', order: 4 },
  { key: 'design', from: 'docs/design.md', to: 'docs/design.md', order: 5 },
  { key: 'ambiguity-register', from: 'docs/ambiguity-register.md', to: 'docs/ambiguity-register.md', order: 6 },
  { key: 'test-plan', from: 'docs/test-plan.md', to: 'docs/test-plan.md', order: 7 },
];
const testProjectDir = 'plugin/DBGateway-test';

// Output files owned by this script (removed on every run; the hand-written docs/index.mdx
// in the same folder is not touched).
for (const s of singles) fs.rmSync(path.join(content, s.to), { force: true });
fs.mkdirSync(generated, { recursive: true });

// Every file to copy: [absolute source, destination relative to src/content/docs, extra frontmatter]
const files = [];
const available = {};

for (const s of singles) {
  const src = path.join(repo, s.from);
  available[s.key] = exists(src);
  if (available[s.key]) files.push([src, s.to, { sidebar: { order: s.order } }]);
}
available.testProject = isDir(path.join(repo, testProjectDir));
available.brochure = false;

// Map of repository path -> site page id, for link rewriting.
const pageOf = new Map();
for (const [src, dest] of files) if (/\.md$/i.test(src)) pageOf.set(rel(src), pageId(dest));

// ---------------------------------------------------------------------------------------------
// Markdown transform

function splitFrontmatter(text) {
  const m = /^---\r?\n([\s\S]*?)\r?\n---\r?\n?/.exec(text);
  return m ? { fm: m[1], body: text.slice(m[0].length) } : { fm: null, body: text };
}

const yamlString = (s) => JSON.stringify(s);

// embed: an image shown in the page (![]() or <img>), which Astro processes from the copied
// file; any other link to a non-Markdown file is served from public/ at the same path.
function rewriteTarget(target, srcFile, fromId, embed = false) {
  if (/^([a-z][a-z0-9+.-]*:|#|\/\/)/i.test(target)) return target; // absolute URL, anchor
  const [pathPart, hash = ''] = target.split('#');
  const clean = decodeURI(pathPart.split('?')[0]);
  if (!clean) return target;
  const resolved = clean.startsWith('/')
    ? path.join(repo, clean)
    : path.resolve(path.dirname(srcFile), clean);
  const r = rel(resolved);
  if (r.startsWith('..')) return target;
  const anchor = hash ? `#${hash}` : '';
  if (pageOf.has(r)) {
    // A relative URL between pages: works under any base path.
    const fromDir = `/${fromId}/`.replace(/\/+$/, '/');
    const toDir = `/${pageOf.get(r)}/`.replace(/\/+/g, '/');
    let u = path.posix.relative(fromDir, toDir);
    u = u ? `${u}/` : './';
    return u + anchor;
  }
  const kind = isDir(resolved) ? 'tree' : 'blob';
  return `${GITHUB}/${kind}/main/${r}${anchor}`;
}

function rewriteLinks(body, srcFile, fromId) {
  let inFence = false;
  return body
    .split('\n')
    .map((line) => {
      if (/^\s*(```|~~~)/.test(line)) inFence = !inFence;
      if (inFence) return line;
      return line
        .replace(/(!?\[[^\]]*\]\()(<[^>]+>|[^)\s]+)((?:\s+"[^"]*")?\))/g, (m, a, t, b) => {
          const bare = t.startsWith('<') ? t.slice(1, -1) : t;
          return a + rewriteTarget(bare, srcFile, fromId, a.startsWith('!')) + b;
        })
        .replace(/^(\s*\[[^\]]+\]:\s*)(\S+)/, (m, a, t) => a + rewriteTarget(t, srcFile, fromId))
        .replace(/(<(img|a)\b[^>]*?\s(?:src|href)=")([^"]+)(")/g, (m, a, tag, t, b) => a + rewriteTarget(t, srcFile, fromId, tag === 'img') + b);
    })
    .join('\n');
}

function transform(srcFile, dest, extra) {
  const text = fs.readFileSync(srcFile, 'utf8');
  let { fm, body } = splitFrontmatter(text);
  const lines = fm ? fm.split('\n') : [];
  if (!lines.some((l) => /^title\s*:/.test(l))) {
    const h1 = /^#[ \t]+(.+?)[ \t]*#*[ \t]*$/m.exec(body);
    let title = h1 ? h1[1] : path.basename(srcFile, '.md').replace(/^\d+[-_ ]*/, '').replace(/[-_]/g, ' ');
    if (h1) body = body.slice(0, h1.index) + body.slice(h1.index + h1[0].length).replace(/^\s*\n/, '');
    lines.unshift(`title: ${yamlString(title.replace(/`/g, ''))}`);
  }
  if (extra.sidebar && !lines.some((l) => /^sidebar\s*:/.test(l))) {
    lines.push(`sidebar:\n  order: ${extra.sidebar.order}`);
  }
  lines.push(`editUrl: ${yamlString(`${GITHUB}/edit/main/${rel(srcFile)}`)}`);
  body = rewriteLinks(body, srcFile, pageId(dest));
  return `---\n${lines.join('\n')}\n---\n\n${body}`;
}

// ---------------------------------------------------------------------------------------------
// Write

let count = 0;
for (const [src, dest, extra] of files) {
  const out = path.join(content, dest);
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.writeFileSync(out, transform(src, dest, extra));
  count++;
}

const version = fs.readFileSync(path.join(repo, 'VERSION'), 'utf8').trim();

// The download buttons link to the latest *published* release, which can be behind VERSION
// (bumped before the release is built). Without network access they fall back to
// releases/latest, which GitHub redirects to that same release.
async function latestRelease() {
  try {
    const headers = { Accept: 'application/vnd.github+json', 'User-Agent': '4d-ado-site-build' };
    if (process.env.GITHUB_TOKEN) headers.Authorization = `Bearer ${process.env.GITHUB_TOKEN}`;
    const api = GITHUB.replace('https://github.com/', 'https://api.github.com/repos/');
    const r = await fetch(`${api}/releases/latest`, { headers, signal: AbortSignal.timeout(10000) });
    if (!r.ok) return null;
    const j = await r.json();
    return { tag: j.tag_name, version: String(j.tag_name).replace(/^v/, ''), url: j.html_url };
  } catch {
    return null;
  }
}
const published = await latestRelease();
const data = {
  version,
  github: GITHUB,
  // version: the repository's VERSION; releaseVersion: the latest published release (null when
  // unknown); release: where the download buttons go.
  releaseVersion: published?.version ?? null,
  release: published?.url ?? `${GITHUB}/releases/latest`,
  available,
  brochureSize: 0,
};
fs.writeFileSync(path.join(generated, 'site.json'), JSON.stringify(data, null, 2) + '\n');

const flags = Object.entries(available)
  .map(([k, v]) => `${k} ${v ? 'yes' : 'no'}`)
  .join(', ');
console.log(`sync-content: ${count} files; ${flags}; VERSION ${version}, latest release ${published?.tag ?? 'unknown'}`);
