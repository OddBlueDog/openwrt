// The demo's router, in the browser: it answers the app's calls to /ubus
// from a recording of the UI VM (ui/demo/recording.json, made by
// scripts/demo-record.ts) and keeps every setting the app saves in memory,
// so a save shows on every page until the page is reloaded. Nothing leaves
// the browser: other router addresses answer that the demo doesn't have them.
import { z } from 'zod';
import { sampleHistory, sampleTemperatures } from '@/dev/sample-sensors';
import type { Section as UciSection } from '@/lib/api/uci';
import { connectionsSchema } from '@/features/lan/connections-api';
import type { Recording, Section } from './recording';
import { answerAt } from './replay';
import { DemoTailnet } from './tailscale';
import { DemoUpgrade } from './upgrade';
import {
  demoConnections,
  demoCores,
  demoLinks,
  demoVaryingLines,
  netqualityStatus,
  netqualityHistory,
  trafficHistory,
  WifiScans,
} from './synthetic';

const temperatures = () => sampleTemperatures(['phy0', 'phy1'], 'eth1');
type Config = Section[];
type Reply = [number, unknown?];

const OK = 0;
const INVALID_ARGUMENT = 2;
const METHOD_NOT_FOUND = 3;
const NOT_FOUND = 4;

/**
 * Whether a log's line is about banIP's work, as the router tells (banip_line in milkflint-collectors' lines.rs): a packet
 * it dropped, with the log's time before it or as dmesg has it, or its own. Another program's that names banIP isn't one.
 */
export function banipLine(line: string): boolean {
  const packet = /^(\[ *[0-9.]+\] )?banIP\//;
  // after "Thu Dec 31 12:00:00 2026 "
  const rest = line.slice(25);
  return (
    packet.test(line) ||
    packet.test(/^kern\.[a-z]+ kernel: (.*)$/.exec(rest)?.[1] ?? '') ||
    /^[a-z0-9]+\.[a-z]+ banIP-[^:[ ]*(\[[0-9]+\])?: /.test(rest)
  );
}

/** JSON with sorted keys, as the recorder keys argument sets. */
function stable(v: unknown): string {
  if (Array.isArray(v)) return `[${v.map(stable).join(',')}]`;
  if (v !== null && typeof v === 'object')
    return `{${Object.keys(v)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${stable((v as Record<string, unknown>)[k])}`)
      .join(',')}}`;
  return JSON.stringify(v);
}

const clone = <T>(v: T): T => structuredClone(v);
const isRecord = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === 'object' && !Array.isArray(v);
const text = (v: unknown): string => (typeof v === 'string' ? v : '');

/** A made-up id: hex digits. */
function hex(n: number): string {
  const bytes = crypto.getRandomValues(new Uint8Array(Math.ceil(n / 2)));
  return [...bytes]
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('')
    .slice(0, n);
}

/**
 * UCI as rpcd keeps it: the saved configs, and the session's staged changes
 * (each staged config whole, as its next apply leaves it), which its own
 * reads see before they're applied.
 */
class Uci {
  private saved = new Map<string, Config>();
  private staged = new Map<string, Config>();
  /** what an apply with rollback replaced, until it's confirmed */
  private before: Map<string, Config> | null = null;

  constructor(configs: Recording['uci']) {
    for (const [name, values] of Object.entries(configs)) {
      const sections = Object.values(values).sort((a, b) => (a['.index'] ?? 0) - (b['.index'] ?? 0));
      this.saved.set(name, sections);
    }
  }

  multiWan(): Config {
    return this.saved.get('mwan3') ?? [];
  }

  /** Smart Queue's queues, as saved. */
  queues(): Config {
    return (this.saved.get('sqm') ?? []).filter((s) => s['.type'] === 'queue');
  }

  /** One section of a saved config, as the app's own readers take it: options are text or lists of it. */
  section(config: string, name: string): UciSection | undefined {
    return this.saved.get(config)?.find((s) => s['.name'] === name) as UciSection | undefined;
  }

  /** The router's name, as saved (Name & time). */
  hostname(): string | undefined {
    const v = this.saved.get('system')?.find((s) => s['.type'] === 'system')?.['hostname'];
    return typeof v === 'string' ? v : undefined;
  }

  private view(config: string): Config | undefined {
    return this.staged.get(config) ?? this.saved.get(config);
  }

  private stage(config: string): Config {
    let c = this.staged.get(config);
    if (c === undefined) {
      c = clone(this.saved.get(config) ?? []);
      this.staged.set(config, c);
    }
    return c;
  }

  call(method: string, args: Record<string, unknown>): Reply {
    const config = text(args['config']);
    switch (method) {
      case 'configs':
        return [OK, { configs: [...new Set([...this.saved.keys(), ...this.staged.keys()])].sort() }];
      case 'get': {
        const sections = this.view(config);
        if (sections === undefined) return [NOT_FOUND];
        const all: Section[] = sections.map((s, i) => ({ ...s, '.anonymous': s['.anonymous'] ?? false, '.index': i }));
        const name = text(args['section']);
        if (name !== '') {
          const s = all.find((x) => x['.name'] === name);
          if (s === undefined) return [NOT_FOUND];
          const option = text(args['option']);
          if (option === '') return [OK, { values: s }];
          return s[option] === undefined ? [NOT_FOUND] : [OK, { value: s[option] }];
        }
        const type = text(args['type']);
        return [
          OK,
          { values: Object.fromEntries(all.filter((s) => type === '' || s['.type'] === type).map((s) => [s['.name'], s])) },
        ];
      }
      case 'changes': {
        const changes: Record<string, unknown[]> = {};
        for (const name of this.staged.keys()) changes[name] = [['set', 'demo', 'staged']];
        return [OK, { changes }];
      }
      case 'revert':
        this.staged.delete(config);
        return [OK];
      case 'add': {
        const sections = this.stage(config);
        const named = text(args['name']);
        const name = named !== '' ? named : `cfg${hex(6)}`;
        if (sections.some((s) => s['.name'] === name)) return [INVALID_ARGUMENT];
        const s: Section = { '.type': text(args['type']), '.name': name, '.anonymous': named === '' };
        setValues(s, args['values']);
        sections.push(s);
        return [OK, { section: name }];
      }
      case 'set': {
        const s = this.stage(config).find((x) => x['.name'] === text(args['section']));
        if (s === undefined) return [NOT_FOUND];
        setValues(s, args['values']);
        return [OK];
      }
      case 'delete': {
        const sections = this.stage(config);
        const name = text(args['section']);
        const i = sections.findIndex((x) => x['.name'] === name);
        if (i < 0) return [NOT_FOUND];
        const options = Array.isArray(args['options']) ? args['options'].map(text) : [];
        if (text(args['option']) !== '') options.push(text(args['option']));
        const s = sections[i];
        if (options.length === 0) sections.splice(i, 1);
        else if (s !== undefined) for (const o of options) Reflect.deleteProperty(s, o);
        return [OK];
      }
      case 'order': {
        const order = Array.isArray(args['sections']) ? args['sections'].map(text) : [];
        const sections = this.stage(config);
        const rank = (s: Section): number => {
          const i = order.indexOf(s['.name']);
          return i < 0 ? order.length : i;
        };
        sections.sort((a, b) => rank(a) - rank(b));
        return [OK];
      }
      case 'apply': {
        this.before = args['rollback'] === true ? new Map(this.saved) : null;
        for (const [name, sections] of this.staged) this.saved.set(name, sections);
        this.staged.clear();
        return [OK];
      }
      case 'confirm':
        this.before = null;
        return [OK];
      case 'rollback':
        if (this.before === null) return [NOT_FOUND];
        this.saved = this.before;
        this.before = null;
        return [OK];
      case 'commit':
        return [OK];
      default:
        return [METHOD_NOT_FOUND];
    }
  }
}

/** uci set: an empty value deletes the option, as libuci does. */
function setValues(s: Section, values: unknown): void {
  if (!isRecord(values)) return;
  for (const [option, v] of Object.entries(values)) {
    const value = Array.isArray(v) ? v.map(String) : typeof v === 'number' || typeof v === 'boolean' ? String(v) : v;
    if (value === '' || value === undefined || value === null || (Array.isArray(value) && value.length === 0))
      Reflect.deleteProperty(s, option);
    else if (typeof value === 'string' || Array.isArray(value)) s[option] = value;
  }
}

/** Methods that change something: answered as done, when the recording has no answer for them. */
const WRITES =
  /^(set|save|apply|add|delete|del|remove|clear|reset|start|stop|restart|reload|run|test|write|update|install|uninstall|enable|disable|cancel|kick|block|unblock|wake|flush|import|create|rename|move|join|leave|scan|check|refresh|reboot|upgrade|toggle|confirm|forget|rotate|generate|sign|renew|release|list_set|list_add|list_del|pair|unpair|logout|login)(_|$)/;

export class FakeRouter {
  private readonly uci: Uci;
  private readonly started = Date.now();
  /** seconds to move the recording's times by, so they read as now */
  private readonly shift: number;
  /** answers kept from the app's own saves (Home's layout, the themes...) */
  private readonly kept = new Map<string, unknown>();
  // The recording has no LuCI language packs. English is built in.
  private language = 'auto';
  /** while a pretend restart lasts: calls fail as if the router were away */
  private awayUntil = 0;

  private readonly recording: Recording;
  /** Nearby networks' scans, made up (synthetic.ts) */
  private readonly scans = new WifiScans(Date.now() / 1000);
  /** Tailscale and its devices, made up (tailscale.ts) */
  private readonly tailnet = new DemoTailnet((config, section) => this.uci.section(config, section));

  /** The Upgrade and Packages pages, made up (upgrade.ts) */
  private readonly upgrade: DemoUpgrade;

  constructor(recording: Recording) {
    this.recording = recording;
    this.upgrade = new DemoUpgrade(recording.calls['system.board']?.[0]?.samples[0]?.r);
    this.uci = new Uci({
      mwan3: { globals: { '.name': 'globals', '.type': 'globals', enabled: '0', mmx_mask: '0x3F00' } },
      tailscale: { settings: { '.name': 'settings', '.type': 'settings', port: '41641' } },
      ...recording.uci,
    });
    this.shift = Date.now() / 1000 - recording.recordedAt;
  }

  /** Whether /ubus answers now (not during a pretend restart). */
  reachable(): boolean {
    return Date.now() >= this.awayUntil;
  }

  answer(object: string, method: string, args: Record<string, unknown>): Reply {
    const name = `${object}.${method}`;
    switch (name) {
      case 'milkflint.language.get':
        return [OK, { language: this.language, luci: { lang: this.language === 'en' ? 'en' : 'auto', languages: [] } }];
      case 'milkflint.language.set': {
        const language = text(args['language']);
        if (language === '') return [OK, { error: 'language' }];
        this.language = language;
        return [OK, { saved: true, luci: this.language === 'en' ? 'en' : 'auto' }];
      }
      case 'mwan3.status': {
        const interfaces = Object.fromEntries(
          this.uci
            .multiWan()
            .filter((s) => s['.type'] === 'interface')
            .map((s) => [
              s['.name'],
              {
                up: true,
                running: true,
                tracking: 'active',
                status: 'online',
                track_ip: [s['track_ip']].flat().map((ip) => ({ ip, status: 'up', latency: 12, packetloss: 0 })),
              },
            ]),
        );
        const installed = Object.fromEntries(
          ['ipv4', 'ipv6'].map((family) => [
            family,
            this.uci.multiWan().filter((s) => s['.type'] === 'rule' && s['family'] === family).length,
          ]),
        );
        return [OK, { interfaces, installed, policies: { ipv4: {}, ipv6: {} } }];
      }
      case 'milkflint.autorate.status': {
        // its service runs only while a queue's speed varies
        const status = demoVaryingLines(this.uci.queues(), Date.now() / 1000);
        return status.lines.length > 0 ? [OK, status] : [NOT_FOUND];
      }
      case 'milkflint.sensors.history':
        return [OK, sampleHistory(temperatures())];
      case 'session.login':
        return [
          OK,
          {
            ubus_rpc_session: hex(32),
            timeout: 3600,
            expires: 3600,
            acls: {},
            data: { username: text(args['username']) === '' ? 'root' : text(args['username']) },
          },
        ];
      case 'session.access':
        return [OK, { access: true }];
      case 'session.destroy':
        return [OK];
      case 'system.reboot':
      case 'milkflint.maintenance.reboot':
        this.awayUntil = Date.now() + 20_000;
        return [OK];
    }
    if (object === 'uci') return this.uci.call(method, args);
    if (object === 'milkflint.tailscale') {
      const said = this.tailnet.answer(method, Date.now());
      return said === undefined ? [METHOD_NOT_FOUND] : [OK, said];
    }

    if (object === 'milkflint.upgrade') {
      const said = this.upgrade.answer(method, args, Date.now());
      return said === undefined ? [METHOD_NOT_FOUND] : [OK, said];
    }

    // a pair the app writes and reads back (Home's layout, the themes): the last save, on its read
    const pair = /^(.*)\.(set|save)$/.exec(name);
    if (pair !== null) this.kept.set(`${pair[1] ?? ''}.get`, clone(args));
    const kept = this.kept.get(name);
    if (kept !== undefined) return [OK, clone(kept)];

    if (name === 'milkflint.devices.links') {
      const hints = this.recording.calls['luci-rpc.getHostHints']?.[0]?.samples[0]?.r;
      return [OK, demoLinks(Array.isArray(hints) && isRecord(hints[1]) ? Object.keys(hints[1]) : [])];
    }

    if (name === 'milkflint.wifiscan.start') return [OK, this.scans.start(args['phys'], Date.now() / 1000)];
    if (name === 'milkflint.wifiscan.results') return [OK, this.scans.results(Date.now() / 1000)];
    const entries = this.recording.calls[name];
    // The recorder samples the summary first. A finder request with a
    // different row count or owner must start from the full table instead.
    if (name === 'milkflint.connections.list') {
      const table = entries?.find((e) => isRecord(e.params) && e.params['rows'] === 500);
      if (table !== undefined) {
        const elapsed = Date.now() - this.started;
        const sample = answerAt(table, elapsed, this.shift);
        if (Array.isArray(sample) && sample[0] === OK) {
          const data = connectionsSchema.safeParse(sample[1]);
          if (data.success) return [OK, demoConnections(data.data, args, elapsed)];
        }
      }
    }
    if (name === 'milkflint.logs.read') {
      // the same few lines however many are asked for
      const log = entries?.find((e) => isRecord(e.params) && e.params['kind'] === args['kind'])?.samples[0]?.r;
      if (Array.isArray(log) && isRecord(log[1]) && Array.isArray(log[1]['lines'])) {
        // its own log keeps them
        const hide = args['hide_banip'] === true && args['kind'] !== 'banip';
        const lines = log[1]['lines'].filter((l) => !hide || !banipLine(String(l)));
        return [OK, { ...log[1], lines }];
      }
    }
    if (name === 'milkflint.traffic.periods') {
      const month = new Date().toISOString().slice(0, 7);
      return [OK, { installed: true, enabled: true, periods: [month + '-01'] }];
    }
    if (name === 'milkflint.traffic.history') {
      const devices = this.recording.calls['milkflint.traffic.usage']?.[0]?.samples[0]?.r;
      if (Array.isArray(devices) && isRecord(devices[1])) {
        const { columns, data } = devices[1];
        if (Array.isArray(columns) && Array.isArray(data)) {
          const usage = data.flatMap((row: unknown) => {
            if (!Array.isArray(row)) return [];
            const mac: unknown = row[columns.indexOf('mac')];
            const down: unknown = row[columns.indexOf('rx_bytes')];
            const up: unknown = row[columns.indexOf('tx_bytes')];
            return typeof mac === 'string' && typeof down === 'number' && typeof up === 'number' ? [{ mac, down, up }] : [];
          });
          return [OK, trafficHistory(usage, text(args['mac']), Date.now() / 1000)];
        }
      }
    }
    if (name === 'milkflint.netquality.status' || name === 'milkflint.netquality.history') {
      const template = this.recording.calls['milkflint.netquality.status']
        ?.find((e) => stable(e.params) === '{"since":0}')
        ?.samples.at(-1)?.r;
      if (Array.isArray(template) && template[0] === OK && isRecord(template[1])) {
        if (name === 'milkflint.netquality.history') {
          const { span, step } = args;
          if (typeof span !== 'number' || span <= 0 || typeof step !== 'number' || step < 60) return [INVALID_ARGUMENT];
          return [OK, netqualityHistory(template[1], span, step, Date.now() / 1000)];
        }
        return [OK, netqualityStatus(template[1], typeof args['since'] === 'number' ? args['since'] : 0, Date.now() / 1000)];
      }
    }
    if (entries !== undefined && entries.length > 0) {
      const key = stable(args);
      // the same arguments; else the same call asked otherwise (another
      // device, another day), except for files and commands, which differ by name
      const exact = entries.find((e) => stable(e.params) === key);
      const entry = exact ?? (object === 'file' ? undefined : entries[0]);
      if (entry !== undefined) {
        const r = answerAt(entry, Date.now() - this.started, this.shift);
        if (!Array.isArray(r)) return [6];
        // what the router reports from its settings follows a save of them
        const [code, data] = r;
        if (name === 'rc.list' && isRecord(data)) {
          const enabled = this.uci.multiWan().some((s) => s['.type'] === 'globals' && s['enabled'] === '1');
          data['mwan3'] = { start: 19, enabled, running: enabled };
        }
        if (name === 'milkflint.stats' && isRecord(data)) data['temperatures'] = temperatures();
        if (name === 'system.board' && isRecord(data)) data['hostname'] = this.uci.hostname() ?? data['hostname'];
        if (name === 'milkflint.home.history' && isRecord(data) && Array.isArray(data['samples'])) {
          for (const s of data['samples']) {
            if (isRecord(s) && s['cores'] === undefined && typeof s['cpu'] === 'number' && typeof s['t'] === 'number')
              s['cores'] = demoCores(s['cpu'], s['t']);
          }
        }
        return [code, data];
      }
    }
    // UCI changes in the demo have no classifier behind them.
    if (name === 'milkflint.priorities')
      return [
        OK,
        {
          classifier_state: 'off',
          message: 'The demo keeps your settings in this tab. A router is needed to prioritise traffic and count rule matches.',
          hits: {},
        },
      ];
    if (object === 'file' && method === 'exec' && args['command'] === '/usr/bin/dropbearkey')
      return [OK, { code: 0, stderr: '           ECDSA has sizes 256 384 521 \n' }];
    if (object === 'file' && method === 'exec') return [OK, { code: 0, stdout: '', stderr: '' }];
    if (object === 'file' && method === 'read') return [NOT_FOUND];
    // done, in the words the app's replies use for it
    if (WRITES.test(method)) return [OK, { ok: true, saved: true, started: true, stopping: true, deleted: true, removed: true }];
    // for whoever looks after the demo: a call the recording lacks (re-record, or answer it here)
    // eslint-disable-next-line no-console
    console.debug(`[demo] nothing recorded for ${name}`);
    return [METHOD_NOT_FOUND];
  }
}

/** One call of the app's batch, as lib/ubus.ts sends it. */
const rpcCall = z.object({
  id: z.number(),
  params: z.tuple([z.string(), z.string(), z.string(), z.record(z.string(), z.unknown()).optional()]),
});
const rpcBody = z.union([rpcCall, z.array(rpcCall)]);

const NOT_IN_DEMO = (): Response =>
  new Response('Not in the demo: there is no real router behind it.', { status: 503, headers: { 'Content-Type': 'text/plain' } });

/** Whether a request stays with the demo: its own files, and nothing of the router's it can't answer. */
function allowed(url: URL): boolean {
  return url.origin === location.origin && !url.pathname.startsWith('/cgi-bin/') && !url.pathname.startsWith('/ubus');
}

/**
 * Routes the app's requests for the router to `router`. Nothing else leaves
 * the page: a request for another site (the Test Bench's load test and
 * probes) or for a part of the router the demo hasn't got fails as if the
 * network were down, from fetch and XMLHttpRequest alike.
 */
export function installFakeRouter(router: FakeRouter): void {
  const real = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const url = new URL(input instanceof Request ? input.url : String(input), location.href);
    if (url.origin === location.origin && url.pathname === '/ubus') {
      // a short wait, as a router on the network has
      await new Promise((r) => setTimeout(r, 20 + Math.random() * 40));
      if (!router.reachable()) throw new TypeError('Failed to fetch');
      const raw = input instanceof Request ? await input.text() : typeof init?.body === 'string' ? init.body : '[]';
      const body = rpcBody.parse(JSON.parse(raw));
      const replies = (Array.isArray(body) ? body : [body]).map(({ id, params: [session, object, method, args] }) => {
        if (object !== 'session' && session === '00000000000000000000000000000000')
          return { jsonrpc: '2.0', id, error: { code: -32002, message: 'Access denied' } };
        return { jsonrpc: '2.0', id, result: router.answer(object, method, args ?? {}) };
      });
      return Response.json(Array.isArray(body) ? replies : replies[0]);
    }
    if (url.origin === location.origin && !allowed(url)) return NOT_IN_DEMO();
    if (!allowed(url)) throw new TypeError('Failed to fetch');
    return real(input, init);
  };

  // XMLHttpRequest (the Test Bench's upload, the firmware upload): one the
  // demo won't send ends in an error event, as a request to nowhere does
  class DemoRequest extends XMLHttpRequest {
    private refused = false;

    override open(method: string, url: string | URL, async = true, username?: string | null, password?: string | null): void {
      this.refused = !allowed(new URL(String(url), location.href));
      super.open(method, url, async, username, password);
    }

    override send(body?: Document | XMLHttpRequestBodyInit | null): void {
      if (!this.refused) {
        super.send(body);
        return;
      }
      setTimeout(() => {
        this.dispatchEvent(new ProgressEvent('error'));
        this.dispatchEvent(new ProgressEvent('loadend'));
      }, 50);
    }
  }
  window.XMLHttpRequest = DemoRequest;
}
