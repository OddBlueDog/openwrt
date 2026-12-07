// Records the demo's data (ui/demo/recording.raw.json, not kept in git:
// scripts/demo-dress.ts makes ui/demo/recording.json from it): signs in to a UI VM,
// opens every page and its tabs in a headless Chromium, and keeps what the
// router answered to each call the pages made, live data sampled a few
// times; then every UCI config. Only ever records a VM: never point it at a
// real router, as the recording is published with the demo.
//
//   DEMO_VM=http://127.0.0.1:8190 node scripts/demo-record.ts
//   node scripts/demo-dress.ts && node scripts/demo-check.ts
//
// The VM's pretend devices should be sending traffic while it records, so
// the rates and charts move. demo-check lists anything that looks private.
import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { chromium, type Page, type Request } from 'playwright';
import { featureIds } from '../src/features/ids.ts';

const vm = process.env['DEMO_VM'] ?? 'http://127.0.0.1:8190';
if (!/^http:\/\/127\.0\.0\.1:\d+$/.test(vm)) {
  console.error('DEMO_VM must be a VM on this Mac (http://127.0.0.1:<port>)');
  process.exit(1);
}
const out = fileURLToPath(new URL('../demo/recording.raw.json', import.meta.url));
const HOME_MS = Number(process.env['DEMO_HOME_MS'] ?? 60_000);
const PAGE_MS = Number(process.env['DEMO_PAGE_MS'] ?? 12_000);
const TAB_MS = Number(process.env['DEMO_TAB_MS'] ?? 8_000);

interface Sample {
  /** ms since the recording started */
  t: number;
  /** [ubus status, data] or the JSON-RPC error's code */
  r: [number, unknown?] | { error: number };
}
interface Entry {
  params: unknown;
  samples: Sample[];
}

const started = Date.now();
const calls = new Map<string, Map<string, Entry>>();

/** JSON with sorted keys, so the same arguments give the same key. */
function stable(v: unknown): string {
  if (Array.isArray(v)) return `[${v.map(stable).join(',')}]`;
  if (v !== null && typeof v === 'object')
    return `{${Object.keys(v)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${stable((v as Record<string, unknown>)[k])}`)
      .join(',')}}`;
  return JSON.stringify(v);
}

interface RpcCall {
  id: number;
  params: [string, string, string, unknown];
}
interface RpcReply {
  id: number;
  result?: [number, unknown?];
  error?: { code: number };
}

async function onRequest(req: Request): Promise<void> {
  if (!req.url().endsWith('/ubus') || req.method() !== 'POST') return;
  const res = await req.response();
  if (res === null) return;
  let sent: RpcCall[];
  let got: RpcReply[];
  try {
    const body: unknown = req.postDataJSON();
    sent = (Array.isArray(body) ? body : [body]) as RpcCall[];
    const reply: unknown = await res.json();
    got = (Array.isArray(reply) ? reply : [reply]) as RpcReply[];
  } catch {
    return;
  }
  const byId = new Map(got.map((g) => [g.id, g]));
  for (const c of sent) {
    const [, object, method, params] = c.params;
    // sign-in and session checks hold the session: the demo answers them itself
    if (object === 'session') continue;
    const g = byId.get(c.id);
    if (g === undefined) continue;
    const r: Sample['r'] = g.error !== undefined ? { error: g.error.code } : (g.result ?? [9]);
    const name = `${object}.${method}`;
    const forName = calls.get(name) ?? new Map<string, Entry>();
    calls.set(name, forName);
    const key = stable(params ?? {});
    const entry = forName.get(key) ?? { params: params ?? {}, samples: [] };
    forName.set(key, entry);
    entry.samples.push({ t: Date.now() - started, r });
  }
}

async function signIn(page: Page): Promise<void> {
  await page.goto(`${vm}/milkflint/`);
  const password = page.locator('input[type="password"]');
  await password.waitFor({ timeout: 30_000 });
  await password.fill('');
  await page.locator('button[type="submit"]').click();
  await page.waitForFunction(() => sessionStorage.getItem('milkflint.session') !== null, undefined, { timeout: 30_000 });
}

async function visit(page: Page, hash: string, ms: number): Promise<void> {
  console.log(`  ${hash} (${String(ms / 1000)} s)`);
  await page.evaluate((h) => {
    (globalThis as unknown as { location: { hash: string } }).location.hash = h;
  }, hash);
  await page.waitForTimeout(ms);
}

/** The page's own tab links: #/<id>/<tab>. */
async function tabsOf(page: Page, id: string): Promise<string[]> {
  const hrefs: string[] = [];
  for (const a of await page.locator('a[href^="#/"]').all()) hrefs.push((await a.getAttribute('href')) ?? '');
  return [...new Set(hrefs.filter((h) => h.startsWith(`#/${id}/`)))];
}

/** The page's tab strip (role="tab" buttons): each one not selected, in turn. */
async function clickTabs(page: Page): Promise<void> {
  const count = await page.locator('[role="tab"]').count();
  for (let i = 0; i < count; i++) {
    const tab = page.locator('[role="tab"]').nth(i);
    if ((await tab.getAttribute('aria-selected')) === 'true') continue;
    console.log(`    tab ${(await tab.textContent()) ?? String(i)}`);
    await tab.click().catch(() => undefined);
    await page.waitForTimeout(TAB_MS);
  }
}

// every config the pages read, and the ones a save of theirs may write
const CONFIGS = [
  ...['adguardhome', 'banip', 'ddns', 'dhcp', 'dnsproxy', 'dropbear', 'firewall', 'luci', 'mesh11sd', 'milkflint'],
  ...['network', 'nlbwmon', 'openvpn', 'pppoe', 'rpcd', 'sqm', 'system', 'uhttpd', 'upnpd', 'usteer', 'wireless'],
];

const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
const page = await context.newPage();
page.on('requestfinished', (req) => void onRequest(req));
page.on('requestfailed', (req) => void onRequest(req));

console.log(`==> Recording ${vm}`);
await signIn(page);
await visit(page, '#/dashboard', HOME_MS);
for (const id of featureIds) {
  if (id === 'dashboard') continue;
  await visit(page, `#/${id}`, PAGE_MS);
  for (const tab of await tabsOf(page, id)) await visit(page, tab, TAB_MS);
  await clickTabs(page);
}
// Home again at the end: its widgets' second set of samples
await visit(page, '#/dashboard', 15_000);

console.log('==> Every UCI config');
const asked = [...(calls.get('uci.get')?.values() ?? [])].map((e) => String((e.params as { config?: unknown }).config));
const uci = await page.evaluate(
  async (configs) => {
    const session = (JSON.parse(sessionStorage.getItem('milkflint.session') ?? '{}') as { id?: string }).id;
    const ubus = async (object: string, method: string, params: object): Promise<unknown> => {
      const res = await fetch('/ubus', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'call', params: [session, object, method, params] }),
      });
      const body = (await res.json()) as { result?: [number, unknown?] };
      return body.result?.[0] === 0 ? body.result[1] : undefined;
    };
    const all: Record<string, unknown> = {};
    for (const config of configs) {
      const got = (await ubus('uci', 'get', { config })) as { values?: unknown } | undefined;
      if (got?.values !== undefined) all[config] = got.values;
    }
    return all;
  },
  [...new Set([...CONFIGS, ...asked])].sort(),
);
await browser.close();

const recording = {
  recordedAt: Math.round(started / 1000),
  uci,
  calls: Object.fromEntries(
    [...calls.entries()].sort(([a], [b]) => a.localeCompare(b)).map(([name, entries]) => [name, [...entries.values()]]),
  ),
};
writeFileSync(out, `${JSON.stringify(recording)}\n`);
const n = [...calls.values()].reduce((s, m) => s + m.size, 0);
console.log(`==> ${String(calls.size)} methods, ${String(n)} argument sets, ${Object.keys(uci).length} configs: ${out}`);
