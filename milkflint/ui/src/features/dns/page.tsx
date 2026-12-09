// The DNS page: how the router looks names up for your devices. It opens on
// the answer (who your devices ask, where the router sends their lookups,
// what the cache and protection do), from the saved settings; then the
// servers (the everyday choice), your devices' DNS server with the rarer
// settings folded under More settings, and the DNS cache with what happens
// to each answer over time. Everything is read and written through UCI
// (dnsmasq in dhcp, dnsproxy, milkflint.dns, the firewall's intercept
// redirects), as LuCI does.
import { Link } from '@tanstack/react-router';
import {
  ArrowRightIcon,
  ClipboardPasteIcon,
  LockIcon,
  LockOpenIcon,
  type LucideIcon,
  PlusIcon,
  RouterIcon,
  ServerCogIcon,
  ShieldBanIcon,
  Trash2Icon,
  TriangleAlertIcon,
  WandSparklesIcon,
} from 'lucide-react';
import { useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { evaluate } from '@tanstack/react-form';
import { type ReactElement, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { SaveBar } from '@/components/save-bar';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import { useApply } from '@/hooks/use-apply';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { Segmented } from '../firewall/parts';
import { Answer, AnswerCell, ChoiceCards, Figure, GoLink } from '@/components/page-kit';
import { explain } from '@/components/explain';
import { MoreSettings } from '@/components/more-settings';
import { dnsAnswer, moreSummary, outsideNote } from './answer';
import { CacheCard } from './cache-card';
import { loops } from './device-dns';
import { BLOCK_DOT, INTERCEPT, interceptSection } from './intercept';
import {
  backupUseOf,
  blockDotOn,
  dnsErrors,
  type DnsForm,
  dnsFormKeys,
  dnsFormSchema,
  isAddress,
  isEncryptedUrl,
  localServers,
  mainPick,
  type Mode,
  type OtherServer,
  otherPicks,
  plan,
  serverPicks,
  serverZerosError,
  splitList,
  toChanges,
} from './model';
import { dnsQueries } from './queries';
import { dnsFilterQueries } from '../dnsfilter/queries';
import { isProviderId, type Proto, protoLabels, type ProviderId, providers } from './providers';
import {
  backupDnssecWarning,
  describe,
  dnssecWarning,
  filterWarning,
  matchingServer,
  MAX_SERVERS,
  type Pair,
  protoNote,
  type ServerPick,
  serverHint,
  serverOf,
  serversOf,
  shortName,
  suggestBackup,
  TIMEOUT_S,
} from './upstreams';

const DNSMASQ = 'dhcp.@dnsmasq[0]';

// How lookups are sent: the page's first choice. 'static' is plain DNS
// (the stock firmware's name for it, kept in milkflint.dns.mode).
const modes: Record<Mode, { label: string; hint: string; icon: LucideIcon }> = {
  auto: {
    label: 'Automatic',
    hint: 'Your internet provider’s DNS servers. Nothing to set up, but your provider sees every lookup.',
    icon: WandSparklesIcon,
  },
  static: {
    label: 'Plain DNS',
    hint: 'Servers you choose, unencrypted: your internet provider can still see and change lookups.',
    icon: LockOpenIcon,
  },
  encrypted: {
    label: 'Encrypted DNS',
    hint: 'Servers you choose, encrypted: your internet provider can’t see or change lookups.',
    icon: LockIcon,
  },
};

// One server or several (up to MAX_SERVERS), and how several work together:
// under the type, for plain and encrypted DNS alike.
const pairs: Record<Pair, { label: string; hint: (mode: Mode) => string }> = {
  one: { label: 'One server', hint: () => 'Every lookup goes to one provider.' },
  parallel: {
    label: 'Fastest',
    hint: () =>
      `Each lookup goes to every server at once and the first answer is used. Nothing waits when one is slow or down, but every provider sees your lookups. Add up to ${String(MAX_SERVERS)} servers.`,
  },
  fallback: {
    label: 'Main + backup',
    hint: (mode) =>
      mode === 'encrypted'
        ? `Lookups go to the main server, and to the backups only when the main one fails or is slow. Slow means no answer in ${String(TIMEOUT_S)} seconds. Several backups are asked at once. Backups see few lookups, but during an outage each one waits those seconds first.`
        : 'Lookups go to the main server, and to the backups, in order, only when the main one doesn’t answer. Backups see few lookups, but during an outage each one waits first.',
  },
};

// The encryption types: the first sentence shows under the field's label,
// the rest behind "Why?". Each keeps lookups private; they differ in how
// easily a network can block them.
const protoHints: Record<Proto, string> = {
  doh: 'Looks like ordinary web traffic, so it works on almost any network. It goes as HTTPS over TCP port 443, the way websites do.',
  doh3: 'DNS over HTTPS on the newer HTTP/3, which a few networks block. HTTP/3 runs over QUIC (UDP port 443) instead of TCP, so a lost packet holds up only its own lookup, not the ones behind it. The router doesn’t fall back to HTTP/2: if your connection blocks HTTP/3, the servers using it stop answering, so choose DNS over HTTPS instead.',
  dot: 'Has a port of its own (853), so a network can spot it and block it. It goes over TLS, as DNS over HTTPS does, without the web part.',
  doq: 'Has a port of its own (853), so a network can spot it and block it. It goes over QUIC (UDP), so a lost packet holds up only its own lookup.',
};

/** What server `i` of `count` is called. */
function slotTitle(pair: Pair, i: number, count: number): string {
  if (pair === 'one') return 'Server';
  if (pair === 'parallel') return `Server ${String(i + 1)}`;
  if (i === 0) return 'Main server';
  return count === 2 ? 'Backup server' : `Backup server ${String(i)}`;
}

/** The line under server `i` of `count`; `main`, the main server's name. */
function slotHint(pair: Pair, i: number, count: number, mode: Mode, main: string): string {
  if (pair === 'one') return 'Every lookup goes here.';
  if (pair === 'parallel') {
    if (count > 2) return 'Asked at the same time as the others.';
    return i === 0 ? 'Asked at the same time as server 2.' : `Asked at the same time as ${main}.`;
  }
  if (i === 0) return 'Every lookup goes here first.';
  // dnsproxy asks its fallbacks all at once; dnsmasq's strictorder one after another
  if (mode === 'encrypted')
    return count === 2
      ? `Asked only if ${main} fails or is slow.`
      : `Asked with the other backups, only if ${main} fails or is slow.`;
  return i === 1 ? `Asked only if ${main} doesn’t answer.` : 'Asked only if the servers above don’t answer.';
}

let nextKey = 0;
const newKey = (): string => `new-${String(nextKey++)}`;

function protosOf(provider: ProviderId | 'custom'): readonly Proto[] {
  return provider === 'custom' ? [] : providers[provider].protos;
}

// ---- the servers ------------------------------------------------------------

/** One server: its provider and level (or a custom address), what it blocks and checks, and what it's for. */
function ServerSlot({
  id,
  title,
  hint,
  uci,
  mode,
  pick,
  providerIds,
  error,
  onProvider,
  onServer,
  onCustom,
  onRemove,
  alignRemove = false,
}: {
  id: string;
  title: string;
  hint: string;
  uci: readonly string[];
  mode: Mode;
  pick: ServerPick;
  providerIds: readonly ProviderId[];
  error: string | undefined;
  onProvider: (v: ProviderId | 'custom') => void;
  onServer: (v: string) => void;
  onCustom: (v: string) => void;
  /** Takes the server out (only while there'd still be two). */
  onRemove?: (() => void) | undefined;
  /** Another server has a remove button: keep its room, so the fields line up. */
  alignRemove?: boolean;
}): ReactElement {
  const server = serverOf(pick);
  const custom = pick.provider === 'custom';
  return (
    <Field id={`${id}-provider`} label={title} {...explain(hint, uci)} error={error}>
      <div className="flex items-start gap-2">
        <div className="grid min-w-0 flex-1 gap-2 sm:grid-cols-2">
          <Select
            value={pick.provider}
            onValueChange={(v) => {
              if (v === 'custom' || isProviderId(v)) onProvider(v);
            }}
          >
            <SelectTrigger id={`${id}-provider`}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {providerIds.map((p) => (
                <SelectItem key={p} value={p}>
                  {providers[p].label}
                </SelectItem>
              ))}
              <SelectItem value="custom">Custom</SelectItem>
            </SelectContent>
          </Select>
          {custom ? (
            <Input
              id={`${id}-custom`}
              aria-label={`${title}: ${mode === 'static' ? 'addresses' : 'address'}`}
              className="font-mono"
              autoComplete="off"
              spellCheck={false}
              placeholder={mode === 'static' ? '192.0.2.53, 198.51.100.53' : 'https://dns.example/dns-query'}
              value={pick.custom}
              aria-invalid={error !== undefined}
              aria-describedby={error === undefined ? undefined : `${id}-provider-error`}
              onChange={(e) => {
                onCustom(e.target.value);
              }}
            />
          ) : (
            <Select value={server?.name ?? ''} onValueChange={onServer}>
              <SelectTrigger id={`${id}-server`} aria-label={`${title}: filtering`}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {serversOf(pick.provider).map((s) => (
                  <SelectItem key={s.name} value={s.name}>
                    {s.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
        </div>
        {onRemove !== undefined && (
          <Button
            variant="ghost"
            size="icon"
            className="text-muted-foreground hover:text-foreground"
            aria-label={`Remove ${title.toLowerCase()}`}
            onClick={onRemove}
          >
            <Trash2Icon />
          </Button>
        )}
        {onRemove === undefined && alignRemove && <span aria-hidden="true" className="size-9 shrink-0" />}
      </div>
      <p className="text-xs text-muted-foreground">
        {custom
          ? mode === 'static'
            ? 'IPv4 or IPv6 addresses, separated by commas.'
            : 'DoH (https://), DoH3 (h3://), DoT (tls://), DoQ (quic://), or a DNS stamp (sdns://) for DNSCrypt.'
          : server === undefined
            ? ''
            : serverHint(server)}
      </p>
    </Field>
  );
}

const warn = <TriangleAlertIcon />;

/** The UCI options server `i` writes, for its "Why?". */
function slotUci(i: number, mode: Mode, pair: Pair): string[] {
  const own =
    i === 0
      ? ['milkflint.dns.provider', 'milkflint.dns.server', 'milkflint.dns.custom']
      : i === 1
        ? ['milkflint.dns.backup', 'milkflint.dns.backup_server', 'milkflint.dns.backup_custom']
        : ['milkflint.dns.more'];
  const out =
    mode === 'static'
      ? [`${DNSMASQ}.server`]
      : i > 0 && pair === 'fallback'
        ? ['dnsproxy.servers.fallback']
        : ['dnsproxy.servers.upstream', 'dnsproxy.servers.bootstrap'];
  return [...own, ...out];
}

/** Comment lines (# …) in a pasted list, as AdGuard Home's upstream list has. */
const listItems = (text: string): string[] =>
  splitList(
    text
      .split('\n')
      .filter((l) => !l.trim().startsWith('#'))
      .join('\n'),
  );

/**
 * Servers pasted as a list, one a line (or with commas), each to become a
 * custom server in that order: up to MAX_SERVERS, each an encrypted DNS
 * address (or an IP address for plain DNS).
 */
function PasteList({
  mode,
  onUse,
  onCancel,
}: {
  mode: Mode;
  onUse: (items: string[]) => void;
  onCancel: () => void;
}): ReactElement {
  const [text, setText] = useState('');
  const items = [...new Set(listItems(text))];
  const ok = mode === 'static' ? isAddress : isEncryptedUrl;
  const bad = items.filter((x) => !ok(x));
  // only leading zeros wrong: how to write the first
  const zeros = bad.map((x) => serverZerosError(mode, x));
  const problem =
    bad.length > 0
      ? zeros.every((z) => z !== undefined)
        ? zeros[0]
        : `${bad.length === 1 ? 'Not a server address' : 'Not server addresses'}: ${bad.slice(0, 3).join(', ')}${bad.length > 3 ? '…' : ''}`
      : items.length > MAX_SERVERS
        ? `Up to ${String(MAX_SERVERS)} servers: this list has ${String(items.length)}.`
        : undefined;
  return (
    <div className="flex flex-col gap-2 py-3.5">
      <label htmlFor="dns-paste" className="text-sm font-medium">
        Paste a list
      </label>
      <Textarea
        id="dns-paste"
        value={text}
        rows={5}
        spellCheck={false}
        autoCapitalize="none"
        autoCorrect="off"
        placeholder={mode === 'static' ? '192.0.2.53\n198.51.100.53' : 'https://dns.example/dns-query\ntls://dns.example.net'}
        aria-invalid={problem !== undefined}
        aria-describedby="dns-paste-note"
        className="font-mono text-xs placeholder:font-sans"
        onChange={(e) => {
          setText(e.target.value);
        }}
      />
      <p id="dns-paste-note" className="text-xs text-muted-foreground">
        One a line, up to {MAX_SERVERS}. Each becomes a custom server, in this order, in place of the servers above.{' '}
        {mode === 'static'
          ? 'IPv4 or IPv6 addresses.'
          : 'DoH (https://), DoH3 (h3://), DoT (tls://), DoQ (quic://) or DNS stamps (sdns://).'}
      </p>
      {problem !== undefined && <p className="text-xs font-medium text-destructive">{problem}</p>}
      <div className="flex flex-wrap gap-2">
        <Button
          size="sm"
          disabled={items.length === 0 || problem !== undefined}
          onClick={() => {
            onUse(items);
          }}
        >
          Use {items.length > 1 ? `these ${String(items.length)}` : 'it'}
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </div>
  );
}

export function DnsPage(): ReactElement {
  return (
    <>
      <PageHeader title="DNS" description="How your devices look up names, protection, and names on your network." />
      <PageBoundary>
        <DnsSettings />
      </PageBoundary>
    </>
  );
}

const noErrors: ReturnType<typeof dnsErrors> = { form: {}, others: {}, records: {} };

function DnsSettings(): ReactElement {
  const { data } = useSuspenseQuery(dnsQueries.settings());
  const status = useLive(dnsQueries.status()).data;
  const filterOn = useLive(dnsFilterQueries.statusEvery15s()).data?.enabled === true;
  // AdGuard Home on the router, filtering in front of these settings (a firmware without it: nothing)
  const agh = useQuery(dnsQueries.adguard()).data ?? undefined;
  const aghOn = agh?.installed === true && agh.enabled === true && agh.mode !== 'ap';
  const { state, apply } = useApply();
  const schema = useMemo(() => dnsFormSchema(data), [data]);
  const settings = useSettingsForm({ schema, saved: data.form, onSave: (values) => apply(toChanges(values, data)) });
  const { form: formApi } = settings;
  const form = useFormValues(formApi);
  // several fields at once (a provider brings its server and protocol): each one that changes, as typed
  const update = (fn: (f: DnsForm) => DnsForm): void => {
    const next = fn(form);
    for (const key of dnsFormKeys) if (!evaluate(form[key], next[key])) formApi.setFieldValue(key, next[key]);
  };
  const set = <K extends keyof DnsForm>(key: K, value: DnsForm[K]): void => {
    update((f) => ({ ...f, [key]: value }));
  };
  // errors once a change or a save has checked the form
  const errors = settings.dirty || settings.invalid ? dnsErrors(form, data) : noErrors;
  const invalid =
    Object.keys(errors.form).length > 0 || Object.keys(errors.others).length > 0 || Object.keys(errors.records).length > 0;
  const [pasting, setPasting] = useState(false);
  // on, but a guest network has no redirect of its own yet (made before the switch covered them)
  const uncovered =
    form.intercept &&
    !form.devices.own &&
    data.form.intercept &&
    data.interceptZones.some((z) => !data.intercepts.some((x) => x.section === interceptSection(z) && x.enabled));
  const dirty = settings.dirty || uncovered;

  // the main server's provider: another server from it swaps places with the old main one; with one
  // server, the second slot's suggestion follows the new main one
  const setProvider = (v: ProviderId | 'custom'): void => {
    update((f) => {
      const protos = protosOf(v);
      const server = serversOf(v)[0]?.name ?? '';
      const next = { ...f, provider: v, server, proto: protos.includes(f.proto) ? f.proto : 'doh' };
      // several kept from before: left as they are (going back to several replaces any from the new main one's provider)
      if (f.pair === 'one' && f.others.length > 1) return next;
      if (f.pair === 'one') {
        const s = suggestBackup({ provider: v, server, custom: '' });
        const kept = f.others[0];
        return {
          ...next,
          others: [{ key: kept?.key ?? newKey(), provider: s.provider, server: s.server, custom: kept?.custom ?? '' }],
        };
      }
      const j = v === 'custom' ? -1 : f.others.findIndex((o) => o.provider === v);
      if (j < 0) return next;
      const swapped = (o: OtherServer): OtherServer =>
        f.provider === 'custom'
          ? { ...o, provider: 'custom', custom: f.custom }
          : {
              ...o,
              provider: f.provider,
              server: matchingServer(f.provider, serverOf({ provider: v, server, custom: '' })?.blocks),
            };
      return { ...next, others: f.others.map((o, i) => (i === j ? swapped(o) : o)) };
    });
  };
  const setOther = (i: number, change: (o: OtherServer, f: DnsForm) => OtherServer): void => {
    update((f) => ({ ...f, others: f.others.map((o, k) => (k === i ? change(o, f) : o)) }));
  };
  const setOtherProvider = (i: number, v: ProviderId | 'custom'): void => {
    setOther(i, (o, f) => ({
      ...o,
      provider: v,
      server: v === 'custom' ? '' : matchingServer(v, f.provider === 'custom' ? undefined : serverOf(mainPick(f))?.blocks),
    }));
  };
  // another server: a provider not in use yet that filters as the main one does
  const addServer = (): void => {
    update((f) => {
      const s = suggestBackup(mainPick(f), [f.provider, ...f.others.map((o) => o.provider)]);
      return { ...f, others: [...f.others, { key: newKey(), provider: s.provider, server: s.server, custom: '' }] };
    });
  };
  // a pasted list: its first server is the main one, the rest after it; several on one server are asked at once
  const useList = (items: readonly string[]): void => {
    update((f) => {
      const [first = '', ...rest] = items;
      const main = { provider: 'custom' as const, server: '', custom: first };
      const s = suggestBackup(main);
      return {
        ...f,
        ...main,
        pair: rest.length === 0 ? 'one' : f.pair === 'one' ? 'parallel' : f.pair,
        others:
          rest.length === 0
            ? [{ key: newKey(), provider: s.provider, server: s.server, custom: '' }]
            : rest.map((c) => ({ key: newKey(), provider: 'custom' as const, server: '', custom: c })),
      };
    });
    setPasting(false);
  };

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {(() => {
          const main = mainPick(form);
          const others = otherPicks(form);
          const picks = serverPicks(form);
          const count = picks.length;
          const use = backupUseOf(form.pair);
          const planned = plan(form);
          const chosen = form.mode !== 'auto';
          const filter = chosen ? filterWarning(picks, use) : undefined;
          // the router doesn't check DNSSEC itself: say when a chosen server doesn't either
          const dnssec = chosen ? dnssecWarning(main) : undefined;
          const backupDnssec = chosen ? backupDnssecWarning(others, use) : undefined;
          // a server after the first can't use the chosen encryption type: it falls back to DNS over HTTPS
          const protoFallback = form.mode === 'encrypted' ? protoNote(picks, form.proto) : undefined;
          const sends =
            form.mode === 'static' ? planned.dnsmasq : [...(planned.proxy?.upstream ?? []), ...(planned.proxy?.fallback ?? [])];
          const ids = Object.keys(providers) as ProviderId[];
          const mainName = shortName(main);
          // a DNS program set up outside MilkFlint (ctrld, ...) that devices' lookups reach
          const outside = status?.outside;
          const now = dnsAnswer(data.form, data.routerIp, aghOn, outside);
          const outsideWarning = outside === undefined ? undefined : outsideNote(outside, data.form.mode);
          const notRunning = data.form.mode === 'encrypted' && status?.running === false;
          const lan = data.lanDhcp?.['.name'] ?? 'lan';
          const foldErrors = errors.form.domain !== undefined || Object.keys(errors.records).length > 0;
          return (
            <>
              <Answer columns={3} label="DNS now">
                <AnswerCell
                  title="Your devices ask"
                  value={<Figure>{now.devices.value}</Figure>}
                  action={now.devices.who === 'adguard' ? <GoLink to={pageLink('adguardhome')}>AdGuard Home</GoLink> : undefined}
                >
                  {now.devices.text}
                </AnswerCell>
                <AnswerCell
                  title="The router sends lookups to"
                  value={
                    <>
                      <Figure>{now.upstream.value}</Figure>
                      {now.upstream.outside === true ? (
                        <Badge variant="outline">Set up outside MilkFlint</Badge>
                      ) : notRunning ? (
                        <Badge variant="warning">Not running</Badge>
                      ) : now.upstream.encrypted ? (
                        <Badge variant="success">Encrypted</Badge>
                      ) : (
                        <Badge variant="outline">Not encrypted</Badge>
                      )}
                    </>
                  }
                  action={
                    notRunning && now.upstream.outside !== true ? (
                      <GoLink to={pageLink('logs')}>The system log</GoLink>
                    ) : undefined
                  }
                >
                  {notRunning && now.upstream.outside !== true
                    ? 'Encrypted DNS is set up, but its service (dnsproxy) isn’t running.'
                    : now.upstream.text}
                </AnswerCell>
                <AnswerCell title="Cache and protection" value={<Figure>{now.protection.value}</Figure>}>
                  {now.protection.text}
                </AnswerCell>
              </Answer>

              <Card>
                <CardHeading
                  title="DNS servers"
                  status={outsideWarning?.status ?? describe(form.mode, picks, form.pair, form.proto)}
                />
                <CardContent className="flex flex-col gap-5">
                  {outsideWarning !== undefined && (
                    <Note tone="warning" icon={warn} title={outsideWarning.title}>
                      {outsideWarning.text}
                    </Note>
                  )}
                  {filterOn && (
                    <Note tone="info" icon={<ShieldBanIcon />}>
                      <Link {...pageLink('dnsfilter')} className="font-medium link underline-offset-4">
                        Filtered Milk
                      </Link>{' '}
                      is on: your devices’ lookups go through it first, and what it doesn’t block comes here.
                    </Note>
                  )}
                  {aghOn && (
                    <Note tone="info" icon={<ShieldBanIcon />}>
                      <Link {...pageLink('adguardhome')} className="font-medium link underline-offset-4">
                        AdGuard Home
                      </Link>{' '}
                      filters your devices’ lookups first; what it doesn’t block comes here. These servers, the cache and the
                      protection below are set here, not in AdGuard Home.
                    </Note>
                  )}
                  <section aria-labelledby="dns-how" className="flex flex-col gap-3">
                    <h3 id="dns-how" className="text-sm font-medium">
                      How lookups are sent
                    </h3>
                    <ChoiceCards
                      label="How lookups are sent"
                      columns={3}
                      value={form.mode}
                      options={(Object.keys(modes) as Mode[]).map((m) => ({
                        value: m,
                        label: modes[m].label,
                        icon: modes[m].icon,
                        hint:
                          m === 'encrypted' && !data.proxyInstalled
                            ? 'Needs the dnsproxy package, which isn’t in this firmware.'
                            : modes[m].hint,
                        ...(m === 'encrypted' && data.proxyInstalled
                          ? { badge: <Badge variant="secondary">Recommended</Badge> }
                          : {}),
                        disabled: m === 'encrypted' && !data.proxyInstalled,
                      }))}
                      onChange={(m) => {
                        set('mode', m);
                      }}
                    />
                  </section>

                  {chosen && (
                    <section aria-label="Servers" className="flex flex-col gap-4">
                      <div className="divide-y border-t">
                        <Field
                          id="dns-pair"
                          label="Servers"
                          {...explain(pairs[form.pair].hint(form.mode), [
                            'milkflint.dns.backup',
                            'milkflint.dns.backup_use',
                            'milkflint.dns.more',
                            ...(form.mode === 'static'
                              ? [`${DNSMASQ}.allservers`, `${DNSMASQ}.strictorder`]
                              : ['dnsproxy.global.upstream_mode']),
                          ])}
                        >
                          <Segmented
                            label="Servers"
                            value={form.pair}
                            options={(Object.keys(pairs) as Pair[]).map((p) => ({ value: p, label: pairs[p].label }))}
                            onChange={(p) => {
                              update((f) => {
                                if (p === 'one') return { ...f, pair: p };
                                // none yet, or one from a provider already in use (left from earlier): a fresh suggestion
                                const taken: (ProviderId | 'custom')[] = [f.provider];
                                const others = (f.others.length === 0 ? [undefined] : f.others).map((o): OtherServer => {
                                  if (o !== undefined && (o.provider === 'custom' || !taken.includes(o.provider))) {
                                    taken.push(o.provider);
                                    return o;
                                  }
                                  const s = suggestBackup(mainPick(f), taken);
                                  taken.push(s.provider);
                                  return {
                                    key: o?.key ?? newKey(),
                                    provider: s.provider,
                                    server: s.server,
                                    custom: o?.custom ?? '',
                                  };
                                });
                                return { ...f, pair: p, others };
                              });
                            }}
                          />
                        </Field>
                        <ServerSlot
                          id="dns"
                          title={slotTitle(form.pair, 0, count)}
                          hint={slotHint(form.pair, 0, count, form.mode, mainName)}
                          uci={slotUci(0, form.mode, form.pair)}
                          mode={form.mode}
                          pick={main}
                          providerIds={ids}
                          alignRemove={form.pair !== 'one' && form.others.length > 1}
                          error={errors.form.custom}
                          onProvider={setProvider}
                          onServer={(v) => {
                            set('server', v);
                          }}
                          onCustom={(v) => {
                            set('custom', v);
                          }}
                        />
                        {form.pair !== 'one' &&
                          form.others.map((o, i) => (
                            <ServerSlot
                              key={o.key}
                              id={i === 0 ? 'dns-backup' : `dns-server-${String(i + 2)}`}
                              title={slotTitle(form.pair, i + 1, count)}
                              hint={slotHint(form.pair, i + 1, count, form.mode, mainName)}
                              uci={slotUci(i + 1, form.mode, form.pair)}
                              mode={form.mode}
                              pick={o}
                              // each provider once: not the main one's, nor another server's
                              providerIds={ids.filter(
                                (p) =>
                                  p === o.provider ||
                                  (p !== form.provider && !form.others.some((x, k) => k !== i && x.provider === p)),
                              )}
                              error={errors.others[o.key]}
                              onProvider={(v) => {
                                setOtherProvider(i, v);
                              }}
                              onServer={(v) => {
                                setOther(i, (x) => ({ ...x, server: v }));
                              }}
                              onCustom={(v) => {
                                setOther(i, (x) => ({ ...x, custom: v }));
                              }}
                              onRemove={
                                form.others.length > 1
                                  ? () => {
                                      update((f) => ({ ...f, others: f.others.filter((_, k) => k !== i) }));
                                    }
                                  : undefined
                              }
                            />
                          ))}
                        {pasting ? (
                          <PasteList
                            mode={form.mode}
                            onUse={useList}
                            onCancel={() => {
                              setPasting(false);
                            }}
                          />
                        ) : (
                          <div className="flex flex-wrap items-center gap-2 py-3.5">
                            {form.pair !== 'one' && count < MAX_SERVERS && (
                              <Button variant="outline" size="sm" onClick={addServer}>
                                <PlusIcon /> Add a server
                              </Button>
                            )}
                            <Button
                              variant="ghost"
                              size="sm"
                              onClick={() => {
                                setPasting(true);
                              }}
                            >
                              <ClipboardPasteIcon /> Paste a list
                            </Button>
                            {form.pair !== 'one' && (
                              <span className="text-xs text-muted-foreground">
                                {count} of {MAX_SERVERS} servers
                              </span>
                            )}
                            {errors.form.others !== undefined && (
                              <span className="text-xs font-medium text-destructive">{errors.form.others}</span>
                            )}
                          </div>
                        )}
                        {form.mode === 'encrypted' && form.provider !== 'custom' && (
                          <Field
                            id="dns-proto"
                            label="Encryption"
                            {...explain(protoHints[form.proto], [
                              'milkflint.dns.proto',
                              'dnsproxy.servers.upstream',
                              ...(others.length > 0 && form.pair === 'fallback' ? ['dnsproxy.servers.fallback'] : []),
                            ])}
                          >
                            <Select
                              value={form.proto}
                              onValueChange={(v) => {
                                set('proto', v as Proto);
                              }}
                            >
                              <SelectTrigger id="dns-proto">
                                <SelectValue />
                              </SelectTrigger>
                              <SelectContent>
                                {protosOf(form.provider).map((p) => (
                                  <SelectItem key={p} value={p}>
                                    {protoLabels[p]}
                                  </SelectItem>
                                ))}
                              </SelectContent>
                            </Select>
                            {/* with several servers: all use it, or those that can't use DoH */}
                            {(protoFallback !== undefined || others.length > 0) && (
                              <p className="text-xs text-muted-foreground">
                                {protoFallback ??
                                  (count === 2 ? 'Used for both servers.' : `Used for all ${String(count)} servers.`)}
                              </p>
                            )}
                          </Field>
                        )}
                      </div>
                      {filter !== undefined && (
                        <Note tone="warning" icon={warn} title="They don’t filter the same">
                          {filter}
                        </Note>
                      )}
                      {dnssec !== undefined && (
                        <Note tone="warning" icon={warn} title="Doesn’t check DNSSEC">
                          {dnssec}
                        </Note>
                      )}
                      {backupDnssec !== undefined && (
                        <Note
                          tone="warning"
                          icon={warn}
                          title={count === 2 ? 'The second server doesn’t check DNSSEC' : 'Not every server checks DNSSEC'}
                        >
                          {backupDnssec}
                        </Note>
                      )}
                      {sends.length > 0 &&
                        Object.keys(errors.others).length === 0 &&
                        Object.keys(errors.form).every((k) => k === 'domain' || k === 'cacheSize' || k.startsWith('own')) && (
                          <p className="text-xs text-muted-foreground">
                            Sends to <span className="font-mono break-all text-foreground">{sends.join(', ')}</span>
                          </p>
                        )}
                    </section>
                  )}
                </CardContent>
              </Card>

              <Card>
                <CardHeading
                  title="Your devices’ DNS server"
                  status={
                    form.devices.own ? 'Devices on your home network ask another server directly.' : 'Devices ask the router.'
                  }
                />
                <CardContent className="flex flex-col gap-4">
                  <ChoiceCards
                    label="Your devices’ DNS server"
                    columns={2}
                    value={form.devices.own ? 'own' : 'router'}
                    options={[
                      {
                        value: 'router',
                        label: 'This router',
                        hint: 'Devices ask the router, which uses the DNS servers above and answers names on your network.',
                        icon: RouterIcon,
                      },
                      {
                        value: 'own',
                        label: 'Another server on your network',
                        hint: 'Such as a Pi-hole or AdGuard Home: devices ask it directly, so it sees and filters each device’s lookups.',
                        icon: ServerCogIcon,
                      },
                    ]}
                    onChange={(v) => {
                      update((f) => ({ ...f, devices: { ...f.devices, own: v === 'own' } }));
                    }}
                  />
                  {form.devices.own && (
                    <>
                      <div className="divide-y">
                        <Field
                          id="dns-own-ipv4"
                          label="IPv4 address"
                          {...explain(
                            'Give the server an address that doesn’t change (a reservation). Two addresses for two servers.',
                            [`dhcp.${lan}.dhcp_option (6,…)`],
                          )}
                          error={errors.form.ownIpv4}
                        >
                          <Input
                            id="dns-own-ipv4"
                            className="font-mono"
                            autoComplete="off"
                            spellCheck={false}
                            placeholder={data.routerIp.replace(/\.\d+$/, '.53')}
                            value={form.devices.ipv4}
                            aria-invalid={errors.form.ownIpv4 !== undefined}
                            onChange={(e) => {
                              const ipv4 = e.target.value;
                              update((f) => ({ ...f, devices: { ...f.devices, ipv4 } }));
                            }}
                          />
                        </Field>
                        <Field
                          id="dns-own-ipv6"
                          label="IPv6 address (optional)"
                          {...explain(
                            'If it has one that doesn’t change. Without one, the router stops offering itself for DNS over IPv6, so devices can’t skip your server that way.',
                            [`dhcp.${lan}.dns`, `dhcp.${lan}.dns_service`],
                          )}
                          error={errors.form.ownIpv6}
                        >
                          <Input
                            id="dns-own-ipv6"
                            className="font-mono"
                            autoComplete="off"
                            spellCheck={false}
                            placeholder="fd00::53"
                            value={form.devices.ipv6}
                            aria-invalid={errors.form.ownIpv6 !== undefined}
                            onChange={(e) => {
                              const ipv6 = e.target.value;
                              update((f) => ({ ...f, devices: { ...f.devices, ipv6 } }));
                            }}
                          />
                        </Field>
                      </div>
                      <ul className="flex max-w-3xl list-disc flex-col gap-1 pl-4 text-xs text-muted-foreground">
                        <li>
                          For its own lookups, your server can use the router (
                          <span className="font-mono text-foreground">{data.routerIp}</span>): it then gets the DNS servers above,
                          and names on your network (name.{form.domain}).
                        </li>
                        <li>Devices switch when they next renew their address; reconnecting one switches it at once.</li>
                        <li>Guest networks keep using the router.</li>
                      </ul>
                      {aghOn && (
                        <Note tone="warning" icon={warn}>
                          AdGuard Home on the router doesn’t filter your home network’s devices then: they ask your server
                          directly. Only the guest networks’ and Remote access’s lookups go through it.
                        </Note>
                      )}
                      {form.mode === 'static' && loops(form.devices, planned.dnsmasq) && (
                        <Note tone="warning" icon={warn} title="Lookups could go round in circles">
                          The router sends its own lookups to your server. If your server sends its lookups to the router too,
                          none get answered: give one of them a server on the internet.
                        </Note>
                      )}
                    </>
                  )}
                  <MoreSettings summary={moreSummary(form, { uncovered, invalid: foldErrors })}>
                    <Field
                      id="dns-intercept"
                      label="Catch devices with their own DNS"
                      {...explain(
                        `The router answers devices set to use another DNS server. That covers your home and guest networks${aghOn ? ', through AdGuard Home' : ''}. Apps that encrypt DNS themselves get past it. It’s one firewall redirect per network.`,
                        [`firewall.${INTERCEPT}`, `firewall.${INTERCEPT}_<zone>`],
                      )}
                    >
                      <Switch
                        id="dns-intercept"
                        checked={form.intercept && !form.devices.own}
                        disabled={form.devices.own}
                        onCheckedChange={(v) => {
                          set('intercept', v);
                        }}
                      />
                      {form.devices.own && (
                        <p className="text-xs text-muted-foreground">
                          Off while devices use another DNS server: it would catch that server’s own lookups too.
                        </p>
                      )}
                      {uncovered && (
                        <p className="text-xs text-muted-foreground">Not on every guest network yet: save to add it there.</p>
                      )}
                    </Field>
                    <Field
                      id="dns-block-dot"
                      label="Block encrypted DNS that skips the router"
                      {...explain(
                        'Devices sending DNS over TLS or QUIC (port 853) to a server of their own are refused, so most go back to asking the router. DNS over HTTPS, which browsers use, looks like web traffic and gets past it: AdGuard Home’s blocklists and banIP’s list of encrypted DNS servers can block that. Devices sent through a VPN tunnel aren’t covered. It’s one firewall rule.',
                        [`firewall.${BLOCK_DOT}`],
                      )}
                    >
                      <Switch
                        id="dns-block-dot"
                        checked={blockDotOn(form)}
                        disabled={form.devices.own || localServers(form).length > 0}
                        onCheckedChange={(v) => {
                          set('blockDot', v);
                        }}
                      />
                      {form.devices.own ? (
                        <p className="text-xs text-muted-foreground">
                          Off while devices use another DNS server: it would block that server’s own encrypted lookups.
                        </p>
                      ) : (
                        localServers(form).length > 0 && (
                          <p className="text-xs text-muted-foreground">
                            Off while the router asks a DNS server on your network ({localServers(form).join(', ')}): it would
                            block that server’s own encrypted lookups, and so everyone’s.
                          </p>
                        )
                      )}
                    </Field>
                    {blockDotOn(form) && (
                      <div className="py-3.5">
                        <Note tone="warning" icon={warn} title="Devices set to one encrypted DNS server lose DNS">
                          A device told to use one encrypted DNS server, and nothing else, can’t look anything up on this network
                          until that setting changes. For example: an Android phone with Private DNS set to a provider’s hostname,
                          an iPhone, iPad or Mac with a DNS profile that uses TLS or QUIC, or a Linux computer set to require DNS
                          over TLS. Android’s Automatic setting and browsers’ secure DNS keep working.
                        </Note>
                      </div>
                    )}
                    <Field
                      id="dns-rebind"
                      label="Rebinding protection"
                      {...explain(
                        'Stops websites pointing names at addresses inside your network. That’s what DNS rebinding attacks do.',
                        [`${DNSMASQ}.rebind_protection`],
                      )}
                    >
                      <Switch
                        id="dns-rebind"
                        checked={form.rebind}
                        onCheckedChange={(v) => {
                          set('rebind', v);
                        }}
                      />
                    </Field>
                    <Field
                      id="dns-domain"
                      label="Local domain"
                      {...explain(`Devices are reachable as name.${form.domain}.`, [`${DNSMASQ}.domain`, `${DNSMASQ}.local`])}
                      error={errors.form.domain}
                    >
                      <Input
                        id="dns-domain"
                        className="font-mono"
                        value={form.domain}
                        aria-invalid={errors.form.domain !== undefined}
                        onChange={(e) => {
                          set('domain', e.target.value.trim());
                        }}
                      />
                    </Field>
                    <formApi.Field name="records" mode="array">
                      {(list) => (
                        <section aria-labelledby="dns-names" className="flex flex-col gap-3 py-3.5">
                          <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
                            <div className="flex min-w-0 flex-col gap-1">
                              <h3 id="dns-names" className="text-sm font-medium">
                                Custom names
                              </h3>
                              <p className="text-xs text-muted-foreground">
                                Names the router answers itself, for every device on your network. Each is a{' '}
                                <code className="font-mono">domain</code> section in dhcp.
                              </p>
                            </div>
                            <Button
                              variant="outline"
                              size="sm"
                              onClick={() => {
                                list.pushValue({ key: `new-${String(nextKey++)}`, section: undefined, name: '', ip: '' });
                              }}
                            >
                              <PlusIcon /> Add
                            </Button>
                          </div>
                          {list.state.value.length === 0 ? (
                            <p className="text-sm text-muted-foreground">None yet. For example: nas, at 192.168.1.20.</p>
                          ) : (
                            <ul className="flex max-w-2xl flex-col gap-3">
                              {list.state.value.map((r, i) => {
                                const which = r.name === '' ? `custom name ${String(i + 1)}` : r.name;
                                const rowError = errors.records[r.key];
                                return (
                                  <li key={r.key} className="flex flex-col gap-1">
                                    <div className="flex items-start gap-2">
                                      <div className="grid min-w-0 flex-1 gap-2 sm:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] sm:items-center">
                                        <formApi.Field name={`records[${i}].name`}>
                                          {(field) => (
                                            <Input
                                              aria-label={`Name, ${which}`}
                                              placeholder="nas"
                                              className="font-mono"
                                              value={field.state.value}
                                              aria-invalid={rowError !== undefined}
                                              onChange={(e) => {
                                                field.handleChange(e.target.value.trim());
                                              }}
                                              onBlur={field.handleBlur}
                                            />
                                          )}
                                        </formApi.Field>
                                        <ArrowRightIcon
                                          className="hidden size-4 text-muted-foreground sm:block"
                                          aria-hidden="true"
                                        />
                                        <formApi.Field name={`records[${i}].ip`}>
                                          {(field) => (
                                            <Input
                                              aria-label={`IP address, ${which}`}
                                              placeholder="192.168.1.20"
                                              className="font-mono"
                                              value={field.state.value}
                                              aria-invalid={rowError !== undefined}
                                              onChange={(e) => {
                                                field.handleChange(e.target.value.trim());
                                              }}
                                              onBlur={field.handleBlur}
                                            />
                                          )}
                                        </formApi.Field>
                                      </div>
                                      <Button
                                        variant="ghost"
                                        size="icon"
                                        className="text-muted-foreground hover:text-foreground"
                                        aria-label={`Remove ${which}`}
                                        onClick={() => {
                                          list.removeValue(i);
                                        }}
                                      >
                                        <Trash2Icon />
                                      </Button>
                                    </div>
                                    {rowError !== undefined && <p className="text-xs font-medium text-destructive">{rowError}</p>}
                                  </li>
                                );
                              })}
                            </ul>
                          )}
                        </section>
                      )}
                    </formApi.Field>
                  </MoreSettings>
                </CardContent>
              </Card>

              <CacheCard form={form} set={set} sizeError={errors.form.cacheSize} adguard={aghOn} />
            </>
          );
        })()}
      </div>
      <SaveBar
        visible={dirty}
        busy={state.phase === 'applying'}
        invalid={invalid}
        onSave={settings.save}
        onRevert={settings.discard}
      />
    </>
  );
}
