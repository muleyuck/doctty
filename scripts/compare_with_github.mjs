#!/usr/bin/env node
// Lists where doctty's page looks different from github.com's for the same Markdown.
//
//   node scripts/compare_with_github.mjs [markdown file] [github.com blob URL]
//
// Both pages are laid out by the same Chrome at the same width, so a difference
// comes from the HTML or the CSS. The file must have the text the URL shows.
// Needs Google Chrome (or CHROME=<path>), the network, and no npm package.
import { execFileSync, spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const file = process.argv[2] ?? 'examples/rich_markdown.md';
const url = process.argv[3] ?? `https://github.com/muleyuck/doctty/blob/main/${file}`;
const chrome = process.env.CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const work = mkdtempSync(join(tmpdir(), 'doctty-compare-'));

const browser = spawn(
  chrome,
  ['--headless=new', '--remote-debugging-pipe', '--no-first-run', `--user-data-dir=${join(work, 'profile')}`],
  { stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'] },
);
const stopped = new Promise((_, reject) => {
  browser.once('error', reject);
  browser.once('exit', () => reject(new Error(`${chrome} stopped`)));
});
stopped.catch(() => {});
// Ends the pending call, so that `finally` still removes the work directory.
for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => browser.kill());
browser.stdio[3].on('error', () => {});
const waiting = new Map();
let nextId = 0;
let received = '';
browser.stdio[4].setEncoding('utf8').on('data', (chunk) => {
  const messages = (received + chunk).split('\0');
  received = messages.pop();
  for (const message of messages.map((text) => JSON.parse(text))) {
    waiting.get(message.id)?.(message);
    waiting.delete(message.id);
  }
});

function send(method, params = {}, sessionId) {
  const id = ++nextId;
  const reply = new Promise((resolve, reject) => {
    waiting.set(id, ({ result, error }) =>
      error ? reject(new Error(`${method}: ${error.message}`)) : resolve(result),
    );
    browser.stdio[3].write(`${JSON.stringify({ id, method, params, sessionId })}\0`);
  });
  return Promise.race([reply, stopped]);
}

// Runs in the page. Skips what only github.com adds around the document.
async function measure(selectors, properties) {
  const deadline = Date.now() + 30000;
  let body;
  while (!(body = document.querySelector('.markdown-body')) || document.readyState !== 'complete') {
    if (Date.now() > deadline) throw new Error('the page has no .markdown-body');
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  await document.fonts.ready;
  const added = '.anchor, .zeroclipboard-container, .js-render-needs-enrichment, .doctty-mermaid';
  const elements = {};
  for (const [index, selector] of selectors.entries()) {
    const found = [...body.querySelectorAll(selector)].filter((element) => !element.closest(added));
    // `addFonts` finds the element by this mark.
    found[0]?.setAttribute(`data-compared-${index}`, '');
    elements[selector] = found.map((element) => {
      const style = getComputedStyle(element);
      const values = Object.fromEntries(properties.map((name) => [name, style.getPropertyValue(name)]));
      for (const side of ['top', 'right', 'bottom', 'left']) {
        if (values[`border-${side}-width`] === '0px') delete values[`border-${side}-color`];
      }
      values.height = `${Math.round(element.getBoundingClientRect().height * 10) / 10}px`;
      if (selector === '.octicon') values.path = element.querySelector('path')?.getAttribute('d');
      return values;
    });
  }
  return { width: body.clientWidth, elements };
}

const SELECTORS = [
  'h1', 'h2:not(.sr-only)', 'h3', 'h4', 'h5', 'h6', 'p', 'a:not(:has(img))', 'strong', 'em', 'del',
  ':not(pre) > code', 'kbd', 'sup', 'hr',
  'ul', 'ol', 'li', 'input', 'blockquote', '.markdown-alert', '.markdown-alert-title', '.octicon',
  'table', 'tr', 'th', 'td', 'pre', 'img', 'details', 'summary',
];
// Left out: colors inside code blocks, because the two highlighters split code differently.
const PROPERTIES = [
  'color', 'background-color', 'font-size', 'font-weight', 'font-style', 'line-height',
  'text-align', 'text-decoration-line', 'text-underline-offset', 'vertical-align', 'list-style-type',
  ...['top', 'right', 'bottom', 'left'].flatMap((side) => [
    `margin-${side}`, `padding-${side}`, `border-${side}-width`, `border-${side}-color`,
  ]),
];

async function open(address, theme, width) {
  const { targetId } = await send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
  await send('Emulation.setDeviceMetricsOverride', { width, height: 1000, deviceScaleFactor: 2, mobile: false }, sessionId);
  await send('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: theme }] }, sessionId);
  // `loadEventFired` is not awaited: `measure` waits inside the new document.
  const { errorText } = await send('Page.navigate', { url: address }, sessionId);
  if (errorText) throw new Error(`${address}: ${errorText}`);
  const { result, exceptionDetails } = await send('Runtime.evaluate', {
    expression: `(${measure})(${JSON.stringify(SELECTORS)}, ${JSON.stringify(PROPERTIES)})`,
    awaitPromise: true,
    returnByValue: true,
  }, sessionId);
  if (exceptionDetails) throw new Error(`${address}: ${exceptionDetails.exception?.description}`);
  await addFonts(result.value.elements, sessionId);
  return result.value;
}

// The fonts really drawn: github.com's `font-family` starts with one it does not load.
async function addFonts(elements, sessionId) {
  await send('DOM.enable', {}, sessionId);
  await send('CSS.enable', {}, sessionId);
  const { root } = await send('DOM.getDocument', {}, sessionId);
  for (const [index, selector] of SELECTORS.entries()) {
    const { nodeId } = await send('DOM.querySelector', { nodeId: root.nodeId, selector: `[data-compared-${index}]` }, sessionId);
    if (!nodeId) continue;
    const { fonts } = await send('CSS.getPlatformFontsForNode', { nodeId }, sessionId);
    elements[selector][0].font = fonts.map((font) => font.familyName).sort().join(', ');
  }
}

function differences(github, doctty) {
  const found = new Map();
  const add = (line) => found.set(line, (found.get(line) ?? 0) + 1);
  for (const selector of SELECTORS) {
    const [theirs, ours] = [github.elements[selector], doctty.elements[selector]];
    if (theirs.length !== ours.length) {
      add(`${selector}: github.com has ${theirs.length}, doctty has ${ours.length}; not compared`);
      continue;
    }
    theirs.forEach((values, index) => {
      for (const name of Object.keys({ ...values, ...ours[index] })) {
        const value = values[name];
        if (value !== ours[index][name]) add(`${selector} ${name}: ${value} -> ${ours[index][name]}`);
      }
    });
  }
  return [...found].map(([line, count]) => (count > 1 ? `${line} (${count} times)` : line));
}

try {
  for (const theme of ['light', 'dark']) {
    const html = execFileSync('cargo', ['run', '--quiet', '--example', 'github_html', '--', file, theme], { maxBuffer: 1 << 28 });
    const page = join(work, `${theme}.html`);
    writeFileSync(page, html);
    const github = await open(url, theme, 1280);
    // `.doctty-page` has 8px of padding on each side.
    const doctty = await open(pathToFileURL(page).href, theme, github.width + 16);
    if (github.width !== doctty.width) throw new Error(`widths differ: ${github.width}, ${doctty.width}`);
    const lines = differences(github, doctty);
    console.log(`\n${theme}: ${lines.length} differences (github.com -> doctty)`);
    for (const line of lines) console.log(`  ${line}`);
    const absent = SELECTORS.filter((name) => !github.elements[name].length && !doctty.elements[name].length);
    if (absent.length) console.log(`  not in the document, so not compared: ${absent.join(', ')}`);
  }
} finally {
  browser.kill();
  await stopped.catch(() => {});
  rmSync(work, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
