import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { formatLocale } from '@/i18n/intl';
// The Connections tab: a graph of TCP, UDP and other connections while the
// tab is open, what the router is tracking now, a summary of the whole table,
// then the busiest connections (up to 500), for one device or all, IPv4,
// IPv6 or both, and matching the search box. The search filters the rows
// shown at once, and the router searches its whole table for the same words
// (0.4 s after the last key), so a match outside the 500 busiest is found
// too. It reads again after max(5 s, 100 times what the last read cost the
// router), and only while this tab is shown.
import { SearchIcon } from 'lucide-react';
import { type ReactElement, useEffect, useMemo, useState } from 'react';
import { LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { useQuery } from '@tanstack/react-query';
import { useLive } from '@/lib/query/use-live';
import type { AddressName } from '@/lib/api/names';
import { overlaps, parseNet } from '@/lib/ip-prefix';
import { type PriorityEntry, useOpenPriorities } from '../priority-entry';
import { LeaveForPriorities } from '../priority-shortcut';
import { connectionProblem } from '../priorities/priority-eligibility';
import type { getConnections } from './connections-api';
import { ConnectionsGraph } from './connections-graph';
import { recordSample } from './connections-history';
import { lanQueries } from './queries';
import { type Column, DataTable } from '@/components/data-table';
import {
  connColumns,
  connRows,
  connSearchText,
  type ConnRow,
  cutText,
  type DeviceSum,
  foldDevices,
  matchesWords,
  remoteText,
  searchTerms,
  searchWords,
} from './connections';

type Family = 'all' | 'ipv4' | 'ipv6';
const none = new Map<string, AddressName>();
const num = (n: number): string => n.toLocaleString(formatLocale());
const ROWS = 500;
const SEARCH_WAIT_MS = 400;

function Stat({ label, value }: { label: string; value: number }): ReactElement {
  return (
    <div className="flex flex-col">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="text-base font-medium tabular">{num(value)}</dd>
    </div>
  );
}

export function ConnectionsTab({ dirty = false }: { dirty?: boolean }): ReactElement {
  const open = useOpenPriorities();
  const [pending, setPending] = useState<PriorityEntry>();
  // The settings panel already loads this. Don't add a settings read.
  const saved = useQuery({ ...lanQueries.settings(), enabled: false }).data;
  const endpoints = useQuery({ ...lanQueries.networks(), enabled: false }).data?.endpoints;
  const [device, setDevice] = useState('all');
  const [family, setFamily] = useState<Family>('all');
  const [query, setQuery] = useState('');
  const [asked, setAsked] = useState('');
  useEffect(() => {
    const t = window.setTimeout(() => {
      setAsked(query);
    }, SEARCH_WAIT_MS);
    return () => {
      window.clearTimeout(t);
    };
  }, [query]);
  const words = useMemo(() => searchWords(query), [query]);
  const askedWords = searchWords(asked);
  const names = useQuery(lanQueries.addressNames()).data ?? none;
  // The list asked for depends on the device's addresses, which the last answer tells.
  const [known, setKnown] = useState<DeviceSum[]>([]);
  const chosen = known.find((d) => d.key === device);
  // a device that drains out of the list keeps the addresses it last had
  const [kept, setKept] = useState<DeviceSum | undefined>();
  if (chosen !== undefined && (kept?.key !== chosen.key || kept.addrs.join(',') !== chosen.addrs.join(','))) setKept(chosen);
  const current = chosen ?? (kept?.key === device ? kept : undefined);
  const addrs = device === 'all' ? undefined : (current?.addrs ?? (device === 'router' ? ['router'] : [device]));
  // the words, not the owners they name, choose a new read: those change with every answer
  const key = `${device}|${family}|${addrs?.join(',') ?? ''}|${askedWords.join(' ')}`;
  const [shown, setShown] = useState<Awaited<ReturnType<typeof getConnections>> | undefined>();
  const { data, error, loading, refresh, at } = useLive(
    lanQueries.connections(key, () => ({
      rows: ROWS,
      ...(family === 'all' ? {} : { family }),
      ...(addrs === undefined ? {} : { addrs }),
      ...(askedWords.length === 0 ? {} : { search: searchTerms(askedWords, shown?.devices ?? [], names) }),
    })),
  );
  if (data !== undefined && data !== shown) setShown(data);
  useEffect(() => {
    if (data !== undefined) recordSample({ t: at ?? Date.now(), ...data.proto });
  }, [data, at]);
  const devices = useMemo(() => (shown === undefined ? [] : foldDevices(shown.devices, names)), [shown, names]);
  const sameDevices = devices.map((d) => `${d.key}:${d.addrs.join(',')}`).join(';');
  if (sameDevices !== known.map((d) => `${d.key}:${d.addrs.join(',')}`).join(';')) setKnown(devices);
  const rows = useMemo(() => {
    const all = connRows(shown?.rows ?? [], names);
    return words.length === 0 ? all : all.filter((r) => matchesWords(connSearchText(r.c, names.get(r.c.owner)), words));
  }, [shown, names, words]);

  // The rows for the previous filter stay on screen while waiting. Never
  // send one of them to the editor as if it were from a newer reading.
  const searched = data !== undefined && words.join(' ') === askedWords.join(' ');
  const ready = searched && data === shown && error === undefined;
  const columns = useMemo<Column<ConnRow>[]>(() => {
    const main = saved && parseNet(saved.ipaddr + '/' + saved.prefix);
    return [
      ...connColumns,
      {
        label: tx('lan', 'connectionsTab.trafficPriority'),
        hidden: true,
        cell: ({ c, label }) => {
          if (connectionProblem(c, endpoints) !== undefined || (main && overlaps(main, parseNet(c.remote)))) return null;
          return (
            <Button
              type="button"
              variant="link"
              size="sm"
              className="px-0"
              aria-label={tx('lan', 'connectionsTab.createPriorityRuleForTo', {
                label,
                value: c.l4.toUpperCase(),
                value2: remoteText(c),
              })}
              disabled={!ready || at === undefined}
              onClick={() => {
                if (!ready || at === undefined) return;
                const entry: PriorityEntry = { kind: 'connection', connection: c, at };
                if (dirty) setPending(entry);
                else open(entry);
              }}
            >
              {tx('lan', 'connectionsTab.createPriorityRule')}
            </Button>
          );
        },
      },
    ];
  }, [saved, endpoints, ready, at, dirty, open]);

  if (shown === undefined) {
    return loading ? (
      <p className="text-sm text-muted-foreground">{tx('lan', 'addressesTab.reading')}</p>
    ) : (
      <LoadError error={error} retry={refresh} />
    );
  }
  const router = devices.find((d) => d.key === 'router');
  const others = devices.filter((d) => d.key !== 'router');
  const matching = rows.length + (searched ? shown.cut : 0);
  const cut = words.length > 0 ? '' : cutText(shown.rows.length, shown.cut);
  return (
    <div className="flex flex-col gap-4">
      <ConnectionsGraph />
      <dl className="flex flex-wrap gap-x-8 gap-y-3" aria-label={tx('lan', 'connectionsTab.summary')}>
        <Stat label={tx('lan', 'connectionsTab.connections')} value={shown.total} />
        <Stat label="IPv4" value={shown.family.ipv4} />
        <Stat label="IPv6" value={shown.family.ipv6} />
        <Stat label="TCP" value={shown.proto.tcp} />
        <Stat label="UDP" value={shown.proto.udp} />
        <Stat label={tx('lan', 'connectionsGraph.other')} value={shown.proto.other} />
        <Stat label={tx('lan', 'connectionsTab.offloaded')} value={shown.offloaded} />
      </dl>
      <p className="text-sm text-muted-foreground">
        <T ns="lan" k="connectionsTab.theRouterCanTrackUpTo" values={{ value: num(shown.max) }} />
      </p>
      {shown.partial && (
        <p className="text-sm text-muted-foreground">
          <T
            ns="lan"
            k="connectionsTab.showingTheFirstOfTrackedConnections"
            values={{ value: num(shown.total), value2: num(shown.count) }}
          />
        </p>
      )}
      <div className="flex flex-wrap gap-3">
        <div className="relative w-full sm:w-72">
          <SearchIcon
            className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
            aria-hidden="true"
          />
          <Input
            type="search"
            aria-label={tx('lan', 'connectionsTab.searchConnections')}
            placeholder={tx('lan', 'connectionsTab.searchDeviceAddressOrPort')}
            value={query}
            className="pl-9"
            onChange={(e) => {
              setQuery(e.target.value);
            }}
          />
        </div>
        <Select value={device} onValueChange={setDevice}>
          <SelectTrigger aria-label={tx('lan', 'connectionsTab.device')} className="w-56">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">{tx('lan', 'connectionsTab.allDevices')}</SelectItem>
            {others.map((d) => (
              <SelectItem key={d.key} value={d.key}>
                {d.label} · {num(d.n)}
              </SelectItem>
            ))}
            {current !== undefined && current.key !== 'router' && !others.some((d) => d.key === current.key) && (
              <SelectItem value={current.key}>{current.label} · 0</SelectItem>
            )}
            <SelectItem value="router">
              <T
                ns="lan"
                k="connectionsTab.theRouterItself"
                values={{ value: router === undefined ? '' : ` · ${num(router.n)}` }}
              />
            </SelectItem>
          </SelectContent>
        </Select>
        <Select
          value={family}
          onValueChange={(v) => {
            setFamily(v === 'ipv4' || v === 'ipv6' ? v : 'all');
          }}
        >
          <SelectTrigger aria-label={tx('lan', 'connectionsTab.internetProtocol')} className="w-36">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">{tx('lan', 'connectionsTab.iPv4AndIPv6')}</SelectItem>
            <SelectItem value="ipv4">IPv4</SelectItem>
            <SelectItem value="ipv6">IPv6</SelectItem>
          </SelectContent>
        </Select>
      </div>
      {words.length > 0 && (
        <p className="text-sm text-muted-foreground" aria-live="polite">
          {matching === 0
            ? tx('lan', 'connectionsTab.noConnectionsMatch')
            : `${num(matching)} ${matching === 1 ? tx('lan', 'connectionsTab.connectionMatches') : tx('lan', 'connectionsTab.connectionsMatch')}${
                searched && shown.cut > 0 ? tx('lan', 'connectionsTab.theBusiestShown', { value: num(rows.length) }) : ''
              }.`}
        </p>
      )}
      <DataTable
        label={tx('lan', 'connectionsTab.connections')}
        columns={columns}
        wide="lg"
        rows={rows}
        rowKey={(r) => r.id}
        empty={
          words.length > 0
            ? tx('lan', 'connectionsTab.noConnectionsMatchTheSearch')
            : tx('lan', 'connectionsTab.noConnectionsMatch')
        }
        defaultOrder={tx('lan', 'defaultOrder.BusiestFirst')}
        pageSize={100}
      />
      {pending && (
        <LeaveForPriorities
          onClose={() => {
            setPending(undefined);
          }}
          onConfirm={() => {
            open(pending);
          }}
        />
      )}
      {cut !== '' && (
        <p className="text-sm text-muted-foreground">
          <T ns="lan" k="connectionsTab.aSortOrdersTheseTheSearchLooks" values={{ cut }} />
        </p>
      )}
    </div>
  );
}
