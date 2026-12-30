const assert = require('node:assert/strict');
const {readFile, readdir, writeFile, mkdir} = require('node:fs/promises');
const {basename, join, relative, resolve, sep} = require('node:path');

const capturePattern = /^[a-z0-9-]+\/[a-z0-9-]+\.png$/;
const escape = value => String(value).replace(/[&<>"']/g, char => ({
  '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
})[char]);
const link = (from, to) => relative(from, to).split(sep).map(encodeURIComponent).join('/');

function document(title, content) {
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${escape(title)}</title>
<style>
:root { color-scheme: light dark; font: 15px/1.5 system-ui, sans-serif }
body { max-width: 112rem; margin: 2rem auto; padding: 0 1rem }
h1, h2 { line-height: 1.2 }
nav { display: flex; flex-wrap: wrap; gap: .5rem 1rem; margin-bottom: 2rem }
section { border-top: 1px solid GrayText; padding-block: 1rem }
.pair { display: grid; grid-template-columns: repeat(2, minmax(0,1fr)); gap: 1rem; align-items: start }
.gallery { display: grid; grid-template-columns: repeat(auto-fit,minmax(min(100%,20rem),1fr)); gap: 1rem }
figure { margin: 0; min-width: 0 }
figcaption { font-weight: 600; margin-block: .5rem }
img { max-width: 100%; height: auto; display: block }
figure img { border: 1px solid GrayText; box-sizing: border-box }
details { margin-top: 1rem }
details summary { cursor: pointer }
.diff { position: relative; isolation: isolate; width: fit-content; max-width: 100%; background: #000 }
.diff img { width: 100% }
.diff img + img { position: absolute; top: 0; left: 0; mix-blend-mode: difference }
@media (max-width: 600px) { .pair { grid-template-columns: 1fr } }
</style></head><body>
<h1>${escape(title)}</h1>
${content}
</body></html>\n`;
}

function thumbnail(output, run, capture) {
  if (!capture) return '<p>No matching capture</p>';
  const src = link(output, join(run.directory, capture.file));
  const description = `${run.title} · ${capture.state} · ${capture.viewport} · ${capture.theme}`;
  return `<a href="${escape(src)}"><img src="${escape(src)}" loading="lazy" alt="${escape(description)}"></a>`;
}

async function writeGallery(output, run) {
  await writeFile(join(output, 'manifest.json'), JSON.stringify(run, null, 2) + '\n');
  const cards = run.captures.map(capture =>
    `<figure><figcaption>${escape(capture.state)} · ${escape(capture.viewport)} · ${escape(capture.theme)}</figcaption>
${thumbnail(output, {...run, directory: output}, capture)}</figure>`).join('\n');
  await writeFile(join(output, 'index.html'), document(`${run.title} screenshots`,
    `<p>${escape(run.createdAt)} · ${run.captures.length} captured</p><div class="gallery">${cards}</div>`));
}

async function readRun(path) {
  const absolute = resolve(path);
  const directory = basename(absolute) === 'manifest.json' ? resolve(absolute, '..') : absolute;
  const manifest = await readFile(join(directory, 'manifest.json'), 'utf8').catch(error => {
    if (error.code !== 'ENOENT') throw error;
    return undefined;
  });
  if (!manifest) {
    // A capture root is also accepted. Choose its newest run with a manifest.
    const runs = (await readdir(directory, {withFileTypes: true}))
      .filter(entry => entry.isDirectory() && /^\d{4}-\d\d-\d\dT/.test(entry.name))
      .map(entry => entry.name).sort().reverse();
    for (const child of runs) {
      const run = await readRun(join(directory, child)).catch(error => {
        if (error.code !== 'ENOENT') throw error;
        return undefined;
      });
      if (run) return run;
    }
    throw Object.assign(Error(`No screenshot runs found in ${directory}`), {code: 'ENOENT'});
  }
  const run = JSON.parse(manifest);
  assert.equal(run.version, 1, `Unknown screenshot manifest version in ${directory}`);
  assert(Array.isArray(run.captures) && run.captures.length > 0, `No screenshots recorded in ${directory}`);
  for (const capture of run.captures) {
    assert(capturePattern.test(capture.file), `Invalid screenshot path in ${directory}`);
  }
  return {...run, directory};
}

async function compare({from, against, output, state, againstState, viewport, theme}) {
  const [left, right] = await Promise.all([readRun(from), readRun(against)]);
  const matches = capture => (!viewport || capture.viewport === viewport) && (!theme || capture.theme === theme);
  const key = (capture, name = capture.state) => [name, capture.viewport, capture.theme].join(' · ');
  const before = new Map(left.captures.filter(a => matches(a) && (!state || a.state === state))
    .map(a => [key(a), a]));
  const after = new Map(right.captures.filter(a => matches(a) && (!(againstState || state) || a.state === (againstState || state)))
    .map(a => [key(a, againstState ? state : a.state), a]));
  const keys = [...new Set([...before.keys(), ...after.keys()])].sort();
  assert(keys.length > 0, 'The selected runs contain no captures for these filters.');
  const rows = keys.map((name, index) => {
    const a = before.get(name);
    const b = after.get(name);
    // Screen-sized captures share the same width. Unchanged overlapping pixels
    // are black in CSS difference blending, while unequal page heights remain visible.
    const diff = a && b ? `<details><summary>Pixel difference</summary><div class="diff">
<img src="${escape(link(output, join(left.directory, a.file)))}" loading="lazy" alt="First capture">
<img src="${escape(link(output, join(right.directory, b.file)))}" loading="lazy" alt="Second capture">
</div></details>` : '';
    return `<section id="capture-${index}"><h2>${escape(name)}</h2><div class="pair">
<figure><figcaption>${escape(left.title)} · ${escape(left.createdAt)}${a ? ' · ' + escape(a.state) : ''}</figcaption>${thumbnail(output, left, a)}</figure>
<figure><figcaption>${escape(right.title)} · ${escape(right.createdAt)}${b ? ' · ' + escape(b.state) : ''}</figcaption>${thumbnail(output, right, b)}</figure>
</div>${diff}</section>`;
  });
  const nav = keys.map((key, i) => `<a href="#capture-${i}">${escape(key)}</a>`).join('\n');
  await mkdir(output, {recursive: true});
  const path = join(output, 'index.html');
  await writeFile(path, document(`${left.title} vs ${right.title}`, `<nav aria-label="Screenshots">${nav}</nav>\n${rows.join('\n')}`));
  return path;
}

module.exports = {compare, writeGallery};
