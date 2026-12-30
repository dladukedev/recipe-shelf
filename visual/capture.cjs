const assert = require('node:assert/strict');
const {spawn} = require('node:child_process');
const {once} = require('node:events');
const {mkdir, mkdtemp, rm} = require('node:fs/promises');
const {tmpdir} = require('node:os');
const {join, resolve} = require('node:path');
const {createInterface} = require('node:readline');
const {test} = require('node:test');
const {setTimeout: delay} = require('node:timers/promises');
const {parseArgs} = require('node:util');
const {randomUUID} = require('node:crypto');
const {pathToFileURL} = require('node:url');
const {app, states} = require('./states.cjs');
const {compare, writeGallery} = require('./report.cjs');
const {setup} = require('./fixtures.cjs');

const root = resolve(__dirname, '..');
const artifactRoot = join(root, 'target', 'visual');
const runId = () => new Date().toISOString().replaceAll(':', '-') + '-' + randomUUID().slice(0, 8);
const viewports = {desktop: {width: 1440, height: 1000}, phone: {width: 390, height: 844}};
const themes = ['light', 'dark'];
const interruption = new AbortController();

function options(argv) {
  const {values, positionals} = parseArgs({
    args: argv, allowPositionals: true,
    options: {
      state: {type: 'string'}, viewport: {type: 'string'}, theme: {type: 'string'},
      out: {type: 'string'}, from: {type: 'string'}, against: {type: 'string'},
      'against-state': {type: 'string'}, open: {type: 'boolean'},
    },
  });
  const [mode = 'capture'] = positionals;
  assert(positionals.length <= 1 && ['check', 'capture', 'preview', 'list', 'compare'].includes(mode),
    'Usage: cargo visual [capture|check|preview|list|compare] [--state NAME] [--viewport desktop|phone|all] [--theme light|dark|all]');
  assert(!values.viewport || values.viewport === 'all' || Object.hasOwn(viewports, values.viewport),
    `Unknown viewport: ${values.viewport}`);
  assert(!values.theme || values.theme === 'all' || themes.includes(values.theme), `Unknown theme: ${values.theme}`);
  if (mode === 'compare') {
    assert(values.against, 'Use --against PATH to choose the other screenshot run or capture root.');
    assert(!values['against-state'] || values.state, 'Use --state with --against-state.');
    return {
      mode, from: values.from || artifactRoot, against: values.against,
      output: values.out ? resolve(values.out) : join(artifactRoot, 'comparisons', runId()),
      state: values.state, againstState: values['against-state'],
      viewport: values.viewport === 'all' ? undefined : values.viewport,
      theme: values.theme === 'all' ? undefined : values.theme, open: values.open,
    };
  }
  assert(!values.from && !values.against && !values['against-state'] && !values.open,
    '--from, --against, --against-state, and --open are available with compare.');
  const cases = values.state ? [values.state] : Object.keys(states);
  assert(cases.every(state => Object.hasOwn(states, state)), `Unknown state: ${values.state}`);
  const size = values.viewport || (mode === 'capture' ? 'all' : 'desktop');
  const scheme = values.theme || (mode === 'capture' ? 'all' : 'light');
  const sizes = size === 'all' ? Object.keys(viewports) : [size];
  const schemes = scheme === 'all' ? themes : [scheme];
  if (mode === 'preview') {
    assert(cases.length === 1 && sizes.length === 1 && schemes.length === 1,
      'Choose one state, viewport, and theme to preview. Use cargo visual list to see available states.');
  }
  return {mode, cases, sizes, schemes, output: values.out ? resolve(values.out) : join(artifactRoot, runId())};
}

async function build() {
  const child = spawn('cargo', ['build', '--locked', '--target-dir', join(root, 'target'), ...(app.build ?? [])], {
    cwd: root,
    stdio: 'inherit',
    signal: interruption.signal,
  });
  const [code] = await once(child, 'exit');
  assert.equal(code, 0, `Building ${app.title} failed`);
}

function start(data, state) {
  const child = spawn(join(root, 'target/debug', app.binary), app.args?.(data, state) ?? [], {
    cwd: root,
    env: {...process.env, ...app.env(data)},
    stdio: ['ignore', 'ignore', 'pipe'],
  });
  const address = new Promise((resolve, reject) => {
    let diagnostics = '';
    const timeout = setTimeout(() => reject(Error(`${app.title} did not start\n${diagnostics}`)), 10000);
    const lines = createInterface({input: child.stderr});
    child.once('error', reject);
    child.once('exit', code => reject(Error(`${app.title} exited (${code})\n${diagnostics}`)));
    child.once('close', () => clearTimeout(timeout));
    lines.on('line', line => {
      diagnostics = (diagnostics + line + '\n').slice(-10000);
      const match = line.match(/listening on (?:http:\/\/)?(127\.0\.0\.1:\d+)/);
      if (match) {
        clearTimeout(timeout);
        resolve('http://' + match[1]);
      }
    });
  });
  return {child, address};
}

async function stop(child) {
  if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
  const exited = once(child, 'exit');
  const timer = setTimeout(() => child.kill('SIGKILL'), 2000);
  try {
    child.kill();
    await exited;
  } finally {
    clearTimeout(timer);
  }
}

function expect(locator) {
  async function match(read, verify, wanted) {
    let actual;
    for (let attempt = 0; attempt < 50; attempt++) {
      actual = await read();
      if (verify(actual)) return;
      await delay(100);
    }
    assert.fail(`${locator} expected ${wanted}, got ${JSON.stringify(actual)}`);
  }
  return {
    toBeVisible: () => locator.waitFor({state: 'visible', timeout: 5000}),
    toBeFocused: () => match(
      () => locator.evaluate(el => el === document.activeElement), value => value, 'focus'),
    toHaveCount: count => match(() => locator.count(), value => value === count, `count ${count}`),
    toHaveAttribute: (name, expected) => match(
      () => locator.getAttribute(name), value => value === expected, `${name}=${expected}`),
    toHaveValue: expected => match(
      () => locator.inputValue(), value => value === expected, `value ${expected}`),
    toContainText: expected => match(
      () => locator.textContent(), value => value.includes(expected), `text ${expected}`),
  };
}

async function runState(browser, config, state, size, theme, captures) {
  interruption.signal.throwIfAborted();
  const scenario = states[state];
  const data = await mkdtemp(join(tmpdir(), `${app.id}-visual-`));
  const {child, address} = start(data, state);
  let context;
  try {
    const baseURL = await address;
    context = await browser.newContext({
      baseURL, viewport: viewports[size], colorScheme: theme, reducedMotion: 'reduce',
      timezoneId: 'UTC', locale: 'en-US',
    });
    const page = await context.newPage();
    page.setDefaultTimeout(10000);
    async function go(path) {
      const response = await page.goto(path);
      assert.equal(response.status(), 200, `${app.id} ${path}`);
      assert.equal(new URL(page.url()).pathname, new URL(path, baseURL).pathname,
        `${app.id} redirected from ${path} to ${page.url()}`);
      await page.locator('#main').waitFor();
    }
    const fixture = {page, go, data, expect};
    if (!scenario.fresh) await setup(fixture);
    await scenario.show(fixture);
    if (config.mode === 'capture') {
      const folder = `${size}-${theme}`;
      await mkdir(join(config.output, folder), {recursive: true});
      const file = `${folder}/${state}.png`;
      await page.evaluate(async () => { await document.fonts.ready; });
      await page.screenshot({path: join(config.output, file), fullPage: true, animations: 'disabled'});
      captures.push({state, viewport: size, theme, file});
    }
    if (config.mode === 'preview') {
      console.log(`Previewing ${app.id}/${state} at ${page.url()}. Close the browser or press Ctrl+C to stop.`);
      await keepOpen(browser, page);
      return;
    }
    await expect(page.locator('h1')).toHaveCount(1);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth),
      `${app.id}/${state} overflows at ${viewports[size].width}px`);
    const accent = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--accent').trim());
    assert.equal(accent, app.accent[Number(theme === 'dark')], 'App accent');
  } finally {
    try {
      await context?.close();
    } finally {
      await stop(child);
      await rm(data, {recursive: true, force: true});
    }
  }
}

async function launch(headless) {
  const {chromium} = require('playwright-core');
  return chromium.launch({executablePath: process.env.CHROMIUM_PATH || undefined, headless});
}

async function keepOpen(browser, page) {
  await Promise.race([
    once(page, 'close'),
    once(browser, 'disconnected'),
    once(interruption.signal, 'abort'),
  ]);
}

async function run(config) {
  if (config.mode === 'list') {
    for (const state of config.cases) console.log(state);
    return;
  }
  if (config.mode === 'compare') {
    const report = await compare(config);
    console.log(report);
    if (config.open) {
      const browser = await launch(false);
      try {
        const page = await browser.newPage();
        await page.goto(pathToFileURL(report).href);
        await keepOpen(browser, page);
      } finally {
        await browser.close();
      }
    }
    return;
  }
  await build();
  const browser = await launch(config.mode !== 'preview');
  const captures = [];
  try {
    if (config.mode === 'preview') {
      await runState(browser, config, config.cases[0], config.sizes[0], config.schemes[0], captures);
      return;
    }
    if (config.mode === 'capture') {
      await mkdir(resolve(config.output, '..'), {recursive: true});
      await mkdir(config.output);
    }
    await test(`${app.title} visual states`, async suite => {
      for (const state of config.cases) {
        for (const size of config.sizes) {
          for (const theme of config.schemes) {
            await suite.test(`${state} ${size} ${theme}`, () =>
              runState(browser, config, state, size, theme, captures));
          }
        }
      }
    });
    if (captures.length) {
      await writeGallery(config.output, {
        version: 1, id: app.id, title: app.title, createdAt: new Date().toISOString(), captures,
      });
      console.log(`Gallery: ${join(config.output, 'index.html')}`);
    }
  } finally {
    await browser.close();
  }
}

for (const signal of ['SIGINT', 'SIGTERM']) {
  process.once(signal, () => interruption.abort(Error(`Interrupted by ${signal}`)));
}
try {
  run(options(process.argv.slice(2))).catch(error => {
    console.error(error.message);
    process.exitCode = 1;
  });
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
