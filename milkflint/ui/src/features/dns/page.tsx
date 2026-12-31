import { tx } from '@/i18n/core';
import { midSentence } from '@/i18n/intl';
import { T } from '@/i18n/react';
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
  localNameSection,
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
import { coversDotless, otherExceptions } from './rebind';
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
    get label(): string {
      return tx('dns', 'mode.auto.label');
    },
    get hint(): string {
      return tx('dns', 'mode.auto.hint');
    },
    icon: WandSparklesIcon,
  },
  static: {
    get label(): string {
      return tx('dns', 'mode.static.label');
    },
    get hint(): string {
      return tx('dns', 'mode.static.hint');
    },
    icon: LockOpenIcon,
  },
  encrypted: {
    get label(): string {
      return tx('dns', 'mode.encrypted.label');
    },
    get hint(): string {
      return tx('dns', 'mode.encrypted.hint');
    },
    icon: LockIcon,
  },
};

// One server or several (up to MAX_SERVERS), and how several work together:
// under the type, for plain and encrypted DNS alike.
const pairs: Record<Pair, { label: string; hint: (mode: Mode) => string }> = {
  one: {
    get label(): string {
      return tx('dns', 'pair.one.label');
    },
    hint: () => tx('dns', 'pair.one.hint'),
  },
  parallel: {
    get label(): string {
      return tx('dns', 'page.fastest');
    },
    hint: () => tx('dns', 'page.eachLookupGoesToEveryServerAt', { MAX_SERVERS: String(MAX_SERVERS) }),
  },
  fallback: {
    get label(): string {
      return tx('dns', 'pair.fallback.label');
    },
    hint: (mode) =>
      mode === 'encrypted'
        ? tx('dns', 'page.lookupsGoToTheMainServerAnd', { TIMEOUT_S: String(TIMEOUT_S) })
        : tx('dns', 'page.lookupsGoToTheMainServerAnd2'),
  },
};

// The encryption types: the first sentence shows under the field's label,
// the rest behind "Why?". Each keeps lookups private; they differ in how
// easily a network can block them.
const protoHints: Record<Proto, string> = {
  get doh(): string {
    return tx('dns', 'page.looksLikeOrdinaryWebTrafficSoIt');
  },
  get doh3(): string {
    return tx('dns', 'page.dNSOverHTTPSOnTheNewerHTTP');
  },
  get dot(): string {
    return tx('dns', 'page.hasAPortOfItsOwn853');
  },
  get doq(): string {
    return tx('dns', 'page.hasAPortOfItsOwn8532');
  },
};

/** What server `i` of `count` is called. */
function slotTitle(pair: Pair, i: number, count: number): string {
  if (pair === 'one') return tx('dns', 'slot.one.title');
  if (pair === 'parallel') return tx('dns', 'page.server', { value: String(i + 1) });
  if (i === 0) return tx('dns', 'slot.fallback.mainTitle');
  return count === 2 ? tx('dns', 'slot.fallback.backupTitle') : tx('dns', 'page.backupServer', { i: String(i) });
}

/** The line under server `i` of `count`; `main`, the main server's name. */
function slotHint(pair: Pair, i: number, count: number, mode: Mode, main: string): string {
  if (pair === 'one') return tx('dns', 'slot.one.hint');
  if (pair === 'parallel') {
    if (count > 2) return tx('dns', 'page.askedAtTheSameTimeAsThe');
    return i === 0 ? tx('dns', 'slot.parallel.mainHint') : tx('dns', 'slot.parallel.backupHint', { main });
  }
  if (i === 0) return tx('dns', 'slot.fallback.mainHint');
  // dnsproxy asks its fallbacks all at once; dnsmasq's strictorder one after another
  if (mode === 'encrypted')
    return count === 2
      ? tx('dns', 'slot.fallback.backupHintEncrypted', { main })
      : tx('dns', 'page.askedWithTheOtherBackupsOnlyIf', { main });
  return i === 1 ? tx('dns', 'slot.fallback.backupHint', { main }) : tx('dns', 'page.askedOnlyIfTheServersAboveDont');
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
              <SelectItem value="custom">{tx('dns', 'slot.custom')}</SelectItem>
            </SelectContent>
          </Select>
          {custom ? (
            <Input
              id={`${id}-custom`}
              aria-label={
                mode === 'static' ? tx('dns', 'slot.customAddresses', { title }) : tx('dns', 'slot.customAddress', { title })
              }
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
              <SelectTrigger id={`${id}-server`} aria-label={tx('dns', 'slot.filtering', { title })}>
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
            aria-label={tx('dns', 'page.remove', { value: midSentence(title) })}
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
            ? tx('dns', 'slot.custom.hintPlain')
            : tx('dns', 'page.doHHttpsDoH3H3DoTTlsDoQ')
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
        : `${bad.length === 1 ? tx('dns', 'page.notAServerAddress') : tx('dns', 'page.notServerAddresses')}: ${bad.slice(0, 3).join(', ')}${bad.length > 3 ? '…' : ''}`
      : items.length > MAX_SERVERS
        ? tx('dns', 'page.upToServersThisListHas', { MAX_SERVERS: String(MAX_SERVERS), length: String(items.length) })
        : undefined;
  return (
    <div className="flex flex-col gap-2 py-3.5">
      <label htmlFor="dns-paste" className="text-sm font-medium">
        {tx('dns', 'page.pasteAList')}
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
        <T
          ns="dns"
          k="page.oneALineUpToEachBecomes"
          values={{
            MAX_SERVERS,
            value: mode === 'static' ? tx('dns', 'page.iPv4OrIPv6Addresses') : tx('dns', 'page.doHHttpsDoH3H3DoTTlsDoQ2'),
          }}
        />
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
          <T ns="dns" k="page.useServers" values={{ count: items.length }} />
        </Button>
        <Button size="sm" variant="ghost" onClick={onCancel}>
          {tx('common', 'cancel')}
        </Button>
      </div>
    </div>
  );
}

export function DnsPage(): ReactElement {
  return (
    <>
      <PageHeader title="DNS" description={tx('dns', 'page.description')} />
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
          const foldErrors =
            errors.form.rebindExceptions !== undefined ||
            errors.form.domain !== undefined ||
            Object.keys(errors.records).length > 0;
          const otherRebind = otherExceptions(data.rebindDomains);
          const dotless = otherRebind.filter(coversDotless);
          return (
            <>
              <Answer columns={3} label={tx('dns', 'answer.label')}>
                <AnswerCell
                  title={tx('dns', 'answer.devices.title')}
                  value={<Figure>{now.devices.value}</Figure>}
                  action={now.devices.who === 'adguard' ? <GoLink to={pageLink('adguardhome')}>AdGuard Home</GoLink> : undefined}
                >
                  {now.devices.text}
                </AnswerCell>
                <AnswerCell
                  title={tx('dns', 'answer.upstream.title')}
                  value={
                    <>
                      <Figure>{now.upstream.value}</Figure>
                      {now.upstream.outside === true ? (
                        <Badge variant="outline">{tx('dns', 'answer.upstream.badge.outside')}</Badge>
                      ) : notRunning ? (
                        <Badge variant="warning">{tx('dns', 'answer.upstream.badge.notRunning')}</Badge>
                      ) : now.upstream.encrypted ? (
                        <Badge variant="success">{tx('dns', 'answer.upstream.badge.encrypted')}</Badge>
                      ) : (
                        <Badge variant="outline">{tx('dns', 'answer.upstream.badge.plain')}</Badge>
                      )}
                    </>
                  }
                  action={
                    notRunning && now.upstream.outside !== true ? (
                      <GoLink to={pageLink('logs')}>{tx('dns', 'answer.upstream.log')}</GoLink>
                    ) : undefined
                  }
                >
                  {notRunning && now.upstream.outside !== true ? tx('dns', 'answer.upstream.notRunning') : now.upstream.text}
                </AnswerCell>
                <AnswerCell title={tx('dns', 'answer.protection.title')} value={<Figure>{now.protection.value}</Figure>}>
                  {now.protection.text}
                </AnswerCell>
              </Answer>

              <Card>
                <CardHeading
                  title={tx('dns', 'servers.title')}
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
                        {tx('dns', 'page.filteredMilk')}
                      </Link>{' '}
                      {tx('dns', 'page.isOnYourDevicesLookupsGoThrough')}
                    </Note>
                  )}
                  {aghOn && (
                    <Note tone="info" icon={<ShieldBanIcon />}>
                      <Link {...pageLink('adguardhome')} className="font-medium link underline-offset-4">
                        AdGuard Home
                      </Link>{' '}
                      {tx('dns', 'page.filtersYourDevicesLookupsFirstWhatIt')}
                    </Note>
                  )}
                  <section aria-labelledby="dns-how" className="flex flex-col gap-3">
                    <h3 id="dns-how" className="text-sm font-medium">
                      {tx('dns', 'mode.title')}
                    </h3>
                    <ChoiceCards
                      label={tx('dns', 'mode.title')}
                      columns={3}
                      value={form.mode}
                      options={(Object.keys(modes) as Mode[]).map((m) => ({
                        value: m,
                        label: modes[m].label,
                        icon: modes[m].icon,
                        hint: m === 'encrypted' && !data.proxyInstalled ? tx('dns', 'mode.encrypted.missing') : modes[m].hint,
                        ...(m === 'encrypted' && data.proxyInstalled
                          ? { badge: <Badge variant="secondary">{tx('dns', 'mode.encrypted.recommended')}</Badge> }
                          : {}),
                        disabled: m === 'encrypted' && !data.proxyInstalled,
                      }))}
                      onChange={(m) => {
                        set('mode', m);
                      }}
                    />
                  </section>

                  {chosen && (
                    <section aria-label={tx('dns', 'pair.label')} className="flex flex-col gap-4">
                      <div className="divide-y border-t">
                        <Field
                          id="dns-pair"
                          label={tx('dns', 'pair.label')}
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
                            label={tx('dns', 'pair.label')}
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
                                <PlusIcon /> {tx('dns', 'page.addAServer')}
                              </Button>
                            )}
                            <Button
                              variant="ghost"
                              size="sm"
                              onClick={() => {
                                setPasting(true);
                              }}
                            >
                              <ClipboardPasteIcon /> {tx('dns', 'page.pasteAList')}
                            </Button>
                            {form.pair !== 'one' && (
                              <span className="text-xs text-muted-foreground">
                                <T ns="dns" k="page.ofServers" values={{ count, MAX_SERVERS }} />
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
                            label={tx('dns', 'proto.label')}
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
                                  (count === 2
                                    ? tx('dns', 'page.usedForBothServers')
                                    : tx('dns', 'page.usedForAllServers', { count: String(count) }))}
                              </p>
                            )}
                          </Field>
                        )}
                      </div>
                      {filter !== undefined && (
                        <Note tone="warning" icon={warn} title={tx('dns', 'filter.title')}>
                          {filter}
                        </Note>
                      )}
                      {dnssec !== undefined && (
                        <Note tone="warning" icon={warn} title={tx('dns', 'dnssec.title')}>
                          {dnssec}
                        </Note>
                      )}
                      {backupDnssec !== undefined && (
                        <Note
                          tone="warning"
                          icon={warn}
                          title={count === 2 ? tx('dns', 'dnssec.backupTitle') : tx('dns', 'page.notEveryServerChecksDNSSEC')}
                        >
                          {backupDnssec}
                        </Note>
                      )}
                      {sends.length > 0 &&
                        Object.keys(errors.others).length === 0 &&
                        Object.keys(errors.form).every((k) => k === 'domain' || k === 'cacheSize' || k.startsWith('own')) && (
                          <p className="text-xs text-muted-foreground">
                            {tx('dns', 'page.sendsTo')}{' '}
                            <span className="font-mono break-all text-foreground">{sends.join(', ')}</span>
                          </p>
                        )}
                    </section>
                  )}
                </CardContent>
              </Card>

              <Card>
                <CardHeading
                  title={tx('dns', 'devices.title')}
                  status={form.devices.own ? tx('dns', 'devices.statusOwn') : tx('dns', 'devices.statusRouter')}
                />
                <CardContent className="flex flex-col gap-4">
                  <ChoiceCards
                    label={tx('dns', 'devices.title')}
                    columns={2}
                    value={form.devices.own ? 'own' : 'router'}
                    options={[
                      {
                        value: 'router',
                        label: tx('dns', 'answer.devices.router.value'),
                        hint: tx('dns', 'devices.router.hint'),
                        icon: RouterIcon,
                      },
                      {
                        value: 'own',
                        label: tx('dns', 'devices.own.label'),
                        hint: tx('dns', 'devices.own.hint'),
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
                          label={tx('dns', 'devices.ipv4.label')}
                          {...explain(tx('dns', 'devices.ipv4.explain'), [`dhcp.${lan}.dhcp_option (6,…)`])}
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
                          label={tx('dns', 'devices.ipv6.label')}
                          {...explain(tx('dns', 'devices.ipv6.explain'), [`dhcp.${lan}.dns`, `dhcp.${lan}.dns_service`])}
                          error={errors.form.ownIpv6}
                        >
                          <Input
                            id="dns-own-ipv6"
                            className="font-mono"
                            autoComplete="off"
                            spellCheck={false}
                            placeholder={tx('dns', 'page.fd0053')}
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
                          <T
                            ns="dns"
                            k="page.localResolver"
                            values={{
                              ip: <span className="font-mono text-foreground">{data.routerIp}</span>,
                              example: <code className="font-mono">{`name.${form.domain}`}</code>,
                            }}
                          />
                        </li>
                        <li>{tx('dns', 'devices.note.renew')}</li>
                        <li>{tx('dns', 'devices.note.guests')}</li>
                      </ul>
                      {aghOn && (
                        <Note tone="warning" icon={warn}>
                          {tx('dns', 'devices.adguard')}
                        </Note>
                      )}
                      {form.mode === 'static' && loops(form.devices, planned.dnsmasq) && (
                        <Note tone="warning" icon={warn} title={tx('dns', 'devices.loop.title')}>
                          {tx('dns', 'devices.loop.text')}
                        </Note>
                      )}
                    </>
                  )}
                  <MoreSettings
                    summary={moreSummary(form, { uncovered, invalid: foldErrors, otherExceptions: otherRebind.length })}
                  >
                    <Field
                      id="dns-intercept"
                      label={tx('dns', 'intercept.label')}
                      {...explain(
                        tx('dns', 'page.theRouterAnswersDevicesSetToUse', {
                          value: aghOn ? tx('dns', 'page.throughAdGuardHome') : '',
                        }),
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
                      {form.devices.own && <p className="text-xs text-muted-foreground">{tx('dns', 'intercept.offOwn')}</p>}
                      {uncovered && <p className="text-xs text-muted-foreground">{tx('dns', 'intercept.uncovered')}</p>}
                    </Field>
                    <Field
                      id="dns-block-dot"
                      label={tx('dns', 'page.blockEncryptedDNSThatSkipsTheRouter')}
                      {...explain(tx('dns', 'page.devicesSendingDNSOverTLSOrQUIC'), [`firewall.${BLOCK_DOT}`])}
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
                        <p className="text-xs text-muted-foreground">{tx('dns', 'page.offWhileDevicesUseAnotherDNSServer')}</p>
                      ) : (
                        localServers(form).length > 0 && (
                          <p className="text-xs text-muted-foreground">
                            <T ns="dns" k="page.offWhileTheRouterAsksADNS" values={{ value: localServers(form).join(', ') }} />
                          </p>
                        )
                      )}
                    </Field>
                    {blockDotOn(form) && (
                      <div className="py-3.5">
                        <Note tone="warning" icon={warn} title={tx('dns', 'page.devicesSetToOneEncryptedDNSServer')}>
                          {tx('dns', 'page.aDeviceToldToUseOneEncrypted')}
                        </Note>
                      </div>
                    )}
                    <Field
                      id="dns-rebind"
                      label={tx('dns', 'rebind.label')}
                      {...explain(tx('dns', 'rebind.explain'), [`${DNSMASQ}.rebind_protection`])}
                    >
                      <Switch
                        id="dns-rebind"
                        checked={form.rebind}
                        onCheckedChange={(v) => {
                          set('rebind', v);
                        }}
                      />
                    </Field>
                    {form.rebind && (
                      <Field
                        id="dns-rebind-exceptions"
                        label={tx('dns', 'rebindExceptions.label')}
                        {...explain(
                          tx('dns', 'rebindExceptions.explain'),
                          [`${DNSMASQ}.rebind_domain`],
                          aghOn && <p>{tx('dns', 'rebindExceptions.adguard')}</p>,
                        )}
                        error={errors.form.rebindExceptions}
                      >
                        <Input
                          id="dns-rebind-exceptions"
                          className="font-mono placeholder:font-sans"
                          value={form.rebindExceptions}
                          placeholder={tx('dns', 'rebindExceptions.none')}
                          spellCheck={false}
                          autoCapitalize="none"
                          autoCorrect="off"
                          aria-invalid={errors.form.rebindExceptions !== undefined}
                          onChange={(e) => {
                            set('rebindExceptions', e.target.value);
                          }}
                        />
                        {otherRebind.length > 0 && (
                          <p className="text-xs text-muted-foreground">
                            {tx('dns', 'rebindExceptions.others', { list: otherRebind.join(', ') })}
                          </p>
                        )}
                        {dotless.length > 0 && (
                          <p className="text-xs text-muted-foreground">
                            {tx('dns', 'rebindExceptions.dotless', { list: dotless.join(', ') })}
                          </p>
                        )}
                        {data.rebindUnused !== undefined && (
                          <p className="text-xs text-warning">
                            {tx('dns', 'rebindExceptions.unused', { value: data.rebindUnused })}
                          </p>
                        )}
                      </Field>
                    )}
                    <Field
                      id="dns-domain"
                      label={tx('dns', 'domain.label')}
                      {...explain(tx('dns', 'domain.explain', { domain: form.domain }), [
                        `${DNSMASQ}.domain`,
                        `${DNSMASQ}.local`,
                      ])}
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
                                {tx('dns', 'names.title')}
                              </h3>
                              <p className="text-xs text-muted-foreground">
                                <T
                                  ns="dns"
                                  k="page.customNameDescription"
                                  values={{
                                    section: <code className="font-mono">{localNameSection.type}</code>,
                                    config: <code className="font-mono">{localNameSection.config}</code>,
                                  }}
                                />
                              </p>
                            </div>
                            <Button
                              variant="outline"
                              size="sm"
                              onClick={() => {
                                list.pushValue({ key: `new-${String(nextKey++)}`, section: undefined, name: '', ip: '' });
                              }}
                            >
                              <PlusIcon /> {tx('dns', 'names.add')}
                            </Button>
                          </div>
                          {list.state.value.length === 0 ? (
                            <p className="text-sm text-muted-foreground">{tx('dns', 'names.empty')}</p>
                          ) : (
                            <ul className="flex max-w-2xl flex-col gap-3">
                              {list.state.value.map((r, i) => {
                                const which = r.name === '' ? tx('dns', 'page.customName', { value: String(i + 1) }) : r.name;
                                const rowError = errors.records[r.key];
                                return (
                                  <li key={r.key} className="flex flex-col gap-1">
                                    <div className="flex items-start gap-2">
                                      <div className="grid min-w-0 flex-1 gap-2 sm:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] sm:items-center">
                                        <formApi.Field name={`records[${i}].name`}>
                                          {(field) => (
                                            <Input
                                              aria-label={tx('dns', 'names.name', { which })}
                                              placeholder={tx('dns', 'names.placeholder')}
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
                                              aria-label={tx('dns', 'names.ip', { which })}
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
                                        aria-label={tx('dns', 'names.remove', { which })}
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
