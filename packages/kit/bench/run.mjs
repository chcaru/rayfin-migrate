// Spike harness: bundles the bench pages, serves them with a controllable CSP header, drives headless
// Edge over the DevTools protocol (no Playwright/Puppeteer), runs the Node headless timings, and
// writes bench/.out/results-<tasks>.json (results-all.json with no task names).
//
//   node bench/run.mjs [fidelity] [csp] [speed] [node] [gallery] [seen] [--runs N]
//
// FIDELITY_PROFILE=defaults|capabilities-off|faithful limits the fidelity page to one profile (all
// three when unset). FIDELITY_COMPOSITE=0 turns off the 1px-container workaround for dimensions
// the direct view leaves unset (see docs/spikes/csp-safe-visual.md).
//
// `gallery` renders every construct of the kit's chart grammar and components (bench/gallery-cases.tsx)
// under the strict policy, writes a full-page screenshot to bench/.out/gallery.png, and exits with
// status 1 if any chart failed, warned unexpectedly, drew an item the probe reports hidden (read with
// `snapshot({ seen: true })`), or the page logged a violation or error.
//
// `seen` renders planted cases of items a viewer cannot see (bench/pages/seen.tsx: transparent, covered by
// the app's own elements) and of items that are seen (under a floating kit zone, a clear overlay), and
// exits with status 1 if the probe's `hidden` says otherwise for any item.
//
// With no task names, all six run. Edge is started with a throwaway profile under bench/.out and
// both are removed on exit.

import { Buffer } from 'node:buffer';
import { spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';

const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, '.out');
const www = join(out, 'www');
const EDGE = process.env.EDGE_PATH ?? 'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe';
const CSP = "script-src 'self'";

const args = process.argv.slice(2);
const runsIdx = args.indexOf('--runs');
const RUNS = runsIdx >= 0 ? Number(args[runsIdx + 1]) : 10;
const tasks = args.filter((a, i) => !a.startsWith('--') && args[i - 1] !== '--runs');
const want = (t) => tasks.length === 0 || tasks.includes(t);
const log = (...m) => console.error('[bench]', ...m);

mkdirSync(www, { recursive: true });

// ---- bundle ----------------------------------------------------------------------------------
const pages = ['fidelity', 'csp', 'speed-wrapper', 'speed-direct', 'gallery', 'seen'];
const pageSource = (p) => (existsSync(join(here, 'pages', `${p}.tsx`)) ? join(here, 'pages', `${p}.tsx`) : join(here, 'pages', `${p}.ts`));
await build({
  entryPoints: Object.fromEntries(pages.map((p) => [p, pageSource(p)])),
  outdir: www,
  bundle: true,
  format: 'esm',
  platform: 'browser',
  target: 'es2022',
  minify: true,
  jsx: 'automatic',
  define: { 'process.env.NODE_ENV': '"production"' },
  logLevel: 'warning',
});
const bundleBytes = Object.fromEntries(pages.map((p) => [p, statSync(join(www, `${p}.js`)).size]));
log('bundled', bundleBytes);

// ---- server ----------------------------------------------------------------------------------
const server = createServer((req, res) => {
  const url = new URL(req.url ?? '/', 'http://localhost');
  res.setHeader('cache-control', 'no-store');
  if (url.pathname.startsWith('/p/')) {
    const page = url.pathname.slice(3);
    if (url.searchParams.get('csp') !== '0') res.setHeader('content-security-policy', CSP);
    res.setHeader('content-type', 'text/html; charset=utf-8');
    res.end(`<!doctype html><html><head><meta charset="utf-8"><title>${page}</title></head><body style="margin:0;font-family:sans-serif"><script type="module" src="/${page}.js"></script></body></html>`);
    return;
  }
  if (url.pathname === '/favicon.ico') {
    res.statusCode = 204;
    res.end();
    return;
  }
  const file = join(www, url.pathname.replace(/^\/+/, ''));
  if (url.pathname.endsWith('.js') && existsSync(file)) {
    res.setHeader('content-type', 'text/javascript');
    res.end(readFileSync(file));
    return;
  }
  res.statusCode = 404;
  res.end();
});
await new Promise((r) => server.listen(0, '127.0.0.1', r));
const origin = `http://127.0.0.1:${server.address().port}`;

// ---- browser ---------------------------------------------------------------------------------
let edge = null;
let profile = null;

async function startEdge() {
  profile = mkdtempSync(join(out, 'edge-profile-'));
  edge = spawn(
    EDGE,
    ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check', '--window-size=1700,1200', 'about:blank'],
    { stdio: ['ignore', 'ignore', 'pipe'] },
  );
  return new Promise((resolve, reject) => {
    let buf = '';
    edge.stderr.on('data', (d) => {
      buf += d;
      const m = buf.match(/DevTools listening on (ws:\/\/\S+)/);
      if (m) resolve(m[1]);
    });
    setTimeout(() => reject(new Error(`edge did not start: ${buf.slice(0, 400)}`)), 20000);
  });
}

function stopEdge() {
  if (edge && edge.exitCode === null) {
    edge.kill();
    // Edge on Windows leaves helper processes; kill the tree by the PID we spawned.
    if (process.platform === 'win32') spawnSync('taskkill', ['/PID', String(edge.pid), '/T', '/F'], { stdio: 'ignore' });
  }
  edge = null;
  if (profile) {
    for (let i = 0; i < 20; i++) {
      try {
        rmSync(profile, { recursive: true, force: true });
        break;
      } catch {
        spawnSync(process.execPath, ['-e', 'setTimeout(()=>{},250)']);
      }
    }
    profile = null;
  }
}

async function connect(wsUrl) {
  const ws = new WebSocket(wsUrl);
  await new Promise((r, j) => {
    ws.onopen = r;
    ws.onerror = j;
  });
  let id = 0;
  const pending = new Map();
  const listeners = [];
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id && pending.has(m.id)) {
      pending.get(m.id)(m);
      pending.delete(m.id);
    } else if (m.method) {
      for (const l of listeners) l(m);
    }
  };
  const send = (method, params = {}, sessionId) =>
    new Promise((resolve, reject) => {
      const i = ++id;
      pending.set(i, (m) => (m.error ? reject(new Error(`${method}: ${JSON.stringify(m.error)}`)) : resolve(m.result)));
      ws.send(JSON.stringify({ id: i, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
  return { send, on: (f) => listeners.push(f), close: () => ws.close() };
}

/** Opens a fresh tab, navigates, awaits `window.__bench`, returns its value plus console/CSP logs. */
async function runPage(cdp, path, timeoutMs = 180000, screenshot = null) {
  const { targetId } = await cdp.send('Target.createTarget', { url: 'about:blank' });
  const { sessionId } = await cdp.send('Target.attachToTarget', { targetId, flatten: true });
  const consoleLog = [];
  cdp.on((m) => {
    if (m.sessionId !== sessionId) return;
    if (m.method === 'Runtime.consoleAPICalled') {
      consoleLog.push(`console.${m.params.type}: ${m.params.args.map((a) => a.value ?? a.description ?? '').join(' ')}`.slice(0, 300));
    } else if (m.method === 'Runtime.exceptionThrown') {
      consoleLog.push(`exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text}`.slice(0, 300));
    } else if (m.method === 'Log.entryAdded') {
      consoleLog.push(`log.${m.params.entry.source}.${m.params.entry.level}: ${m.params.entry.text}`.slice(0, 300));
    }
  });
  const s = (method, params) => cdp.send(method, params, sessionId);
  await s('Runtime.enable');
  await s('Log.enable');
  await s('Page.enable');
  await s('Page.navigate', { url: origin + path });
  const deadline = Date.now() + timeoutMs;
  let value;
  for (;;) {
    const r = await s('Runtime.evaluate', { expression: 'typeof window.__bench', returnByValue: true });
    if (r.result.value === 'object') break;
    if (Date.now() > deadline) throw new Error(`page ${path} never defined window.__bench; console: ${consoleLog.join(' | ')}`);
    await new Promise((res) => setTimeout(res, 20));
  }
  const r = await s('Runtime.evaluate', { expression: 'window.__bench', awaitPromise: true, returnByValue: true, timeout: timeoutMs });
  if (r.exceptionDetails) throw new Error(`page ${path} failed: ${r.exceptionDetails.exception?.description ?? r.exceptionDetails.text}`);
  value = r.result.value;
  if (screenshot) {
    const { cssContentSize } = await s('Page.getLayoutMetrics');
    const clip = { x: 0, y: 0, width: Math.ceil(cssContentSize.width), height: Math.ceil(cssContentSize.height), scale: 1 };
    const shot = await s('Page.captureScreenshot', { format: 'png', clip, captureBeyondViewport: true });
    writeFileSync(screenshot, Buffer.from(shot.data, 'base64'));
  }
  await cdp.send('Target.closeTarget', { targetId });
  return { value, console: consoleLog };
}

const stats = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  const mid = s.length >> 1;
  const median = s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
  return { median: Math.round(median), worst: Math.round(s[s.length - 1]), best: Math.round(s[0]), runs: s.length };
};

const results = { date: new Date().toISOString(), edge: null, node: process.version, bundleBytes };
let galleryFailed = false;
let seenFailed = false;
const watchdog = setTimeout(() => {
  log('watchdog: giving up');
  stopEdge();
  process.exit(3);
}, 30 * 60 * 1000);

try {
  if (want('fidelity') || want('csp') || want('speed') || want('gallery') || want('seen')) {
    const wsUrl = await startEdge();
    const cdp = await connect(wsUrl);
    results.edge = (await cdp.send('Browser.getVersion')).product;
    log('edge', results.edge);

    if (want('fidelity')) {
      const r = await runPage(cdp, `/p/fidelity?profile=${process.env.FIDELITY_PROFILE ?? ''}&composite=${process.env.FIDELITY_COMPOSITE ?? '1'}`);
      results.fidelity = r.value;
      results.fidelityConsole = r.console;
      log('fidelity done', r.value.length, 'renders');
    }
    if (want('csp')) {
      const strict = await runPage(cdp, '/p/csp');
      const open = await runPage(cdp, '/p/csp?csp=0');
      results.csp = { strict: strict.value, strictConsole: strict.console, open: open.value, openConsole: open.console };
      log('csp done');
    }
    if (want('speed')) {
      const variants = [
        ['wrapper-faithful (CSP)', '/p/speed-wrapper'],
        ['direct-interpreter (CSP)', '/p/speed-direct?expr=interpreter'],
        ['direct-eval (no CSP)', '/p/speed-direct?expr=eval&csp=0'],
      ];
      results.speed = {};
      // One warm-up per variant so the first measured run does not pay browser start-up.
      for (const [, path] of variants) await runPage(cdp, path);
      const samples = Object.fromEntries(variants.map(([n]) => [n, []]));
      const errors = {};
      for (let i = 0; i < RUNS; i++) {
        for (const [name, path] of variants) {
          const r = await runPage(cdp, path);
          samples[name].push(r.value.ms);
          if (r.value.errors.length) errors[name] = r.value.errors;
          if (i === 0) results.speed[`${name} paths`] = r.value.marks;
        }
      }
      for (const [name] of variants) results.speed[name] = { ...stats(samples[name]), samples: samples[name].map(Math.round) };
      results.speed.errors = errors;
      log('speed done');
    }
    if (want('gallery')) {
      const r = await runPage(cdp, '/p/gallery', 180000, join(out, 'gallery.png'));
      // The page's own console must be clean too: any error, warning or exception is a failure.
      const noisy = r.console.filter((l) => /^(exception|console\.(error|warning|warn)|log\.\w+\.(error|warning))/.test(l));
      const failures = [...(r.value.failures ?? []), ...noisy.map((l) => `console: ${l}`)];
      results.gallery = { ...r.value, console: r.console, failures };
      galleryFailed = failures.length > 0;
      log('gallery done:', r.value.charts?.length ?? 0, 'charts,', r.value.components?.length ?? 0, 'components,', failures.length, 'failure(s)');
      for (const f of failures) log('  FAIL', f);
    }
    if (want('seen')) {
      const r = await runPage(cdp, '/p/seen');
      const noisy = r.console.filter((l) => /^(exception|console\.(error|warning|warn)|log\.\w+\.(error|warning))/.test(l));
      const failures = [...(r.value.failures ?? []), ...noisy.map((l) => `console: ${l}`)];
      results.seen = { ...r.value, console: r.console, failures };
      seenFailed = failures.length > 0;
      log('seen done:', r.value.cases?.length ?? 0, 'cases,', r.value.items ?? 0, 'items read in', r.value.ms ?? '?', 'ms,', failures.length, 'failure(s)');
      for (const f of failures) log('  FAIL', f);
    }
    cdp.close();
    stopEdge();
  }

  if (want('node')) {
    const nodeBundle = join(out, 'node-bench.mjs');
    await build({
      entryPoints: [join(here, 'node-bench.ts')],
      outfile: nodeBundle,
      bundle: true,
      format: 'esm',
      platform: 'node',
      target: 'node22',
      packages: 'external',
      logLevel: 'warning',
    });
    const r = spawnSync(process.execPath, [nodeBundle, String(RUNS)], { encoding: 'utf8', cwd: dirname(here), maxBuffer: 64 * 1024 * 1024 });
    if (r.status !== 0) throw new Error(`node bench failed: ${r.stderr}`);
    results.nodeHeadless = JSON.parse(r.stdout);
    log('node done');
  }
} finally {
  clearTimeout(watchdog);
  stopEdge();
  server.close();
}

const file = join(out, `results-${tasks.length ? tasks.join('-') : 'all'}.json`);
writeFileSync(file, JSON.stringify(results, null, 2));
log('wrote', file);
if (galleryFailed || seenFailed) process.exitCode = 1;
