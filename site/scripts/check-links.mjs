// Fails the build on a broken internal link or a missing image: every href, src and srcset in
// dist/**/*.html that points inside the site must name a file the build produced. External links
// are not fetched (the deploy must not depend on other sites being up).
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const site = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const dist = path.join(site, 'dist');
const base = (process.env.SITE_BASE || '/4d-plugin-4D-for-ADO').replace(/\/$/, '');

function walk(dir) {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(dir, e.name);
    return e.isDirectory() ? walk(p) : [p];
  });
}

// Exact-case existence: macOS (and the macOS runner) ignore case, GitHub Pages does not.
function existsExact(p) {
  const rel = path.relative(dist, p);
  if (rel.startsWith('..')) return fs.existsSync(p);
  let dir = dist;
  for (const part of rel.split(path.sep)) {
    if (!part) continue;
    if (!fs.existsSync(dir) || !fs.readdirSync(dir).includes(part)) return false;
    dir = path.join(dir, part);
  }
  return true;
}

function target(fromFile, ref) {
  let u = ref.split('#')[0].split('?')[0];
  if (!u) return null;
  if (/^([a-z][a-z0-9+.-]*:|\/\/)/i.test(u)) return null; // external, mailto:, data:
  try { u = decodeURI(u); } catch { /* keep as is */ }
  let p;
  if (u.startsWith('/')) {
    if (!u.startsWith(`${base}/`) && u !== base) return { missing: true, why: `outside the base path ${base}` };
    p = path.join(dist, u.slice(base.length));
  } else {
    p = path.resolve(path.dirname(fromFile), u);
  }
  if (existsExact(p) && fs.statSync(p).isDirectory()) p = path.join(p, 'index.html');
  return existsExact(p) ? null : { missing: true, why: path.relative(dist, p) };
}

const html = walk(dist).filter((f) => f.endsWith('.html'));
const problems = [];
const attr = /\s(?:href|src)=["']([^"']+)["']|\ssrcset=["']([^"']+)["']/g;
for (const file of html) {
  const text = fs.readFileSync(file, 'utf8');
  for (const m of text.matchAll(attr)) {
    const refs = m[1] ? [m[1]] : m[2].split(',').map((s) => s.trim().split(/\s+/)[0]);
    for (const ref of refs) {
      const r = target(file, ref.replace(/&amp;/g, '&'));
      if (r) problems.push(`${path.relative(dist, file)}: ${ref} (${r.why})`);
    }
  }
}
const unique = [...new Set(problems)];
if (unique.length) {
  console.error(`check-links: ${unique.length} broken internal link(s) or missing file(s):`);
  for (const p of unique) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`check-links: ${html.length} pages, no broken internal links or missing images`);
