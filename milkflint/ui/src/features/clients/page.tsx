import { tx } from '@/i18n/core';
import { macVendor, useMacVendors } from '@/lib/mac-vendor';
import { T } from '@/i18n/react';
// All devices: every device the router knows of, opening on how many are
// online and how (Wi-Fi by band, or wired), then the list. A row opens the
// device's side sheet: rename it, fix its address on each network, limit its speed, and
// the way to block it or see its data usage. A limited device's row says so. The list shows all of them, or those on Wi-Fi or
// on a cable now, and searches by name, IPv4 or IPv6 address, MAC or DUID.
// Devices that have left can be removed: one from its sheet, or the
// offline ones nobody set up all at once.
// Polled every 5 s.
import { SearchIcon, XIcon } from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { type ReactElement, useCallback, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { clientMac } from '@/lib/api/network';
import { useLive } from '@/lib/query/use-live';
import { pageLink, useSubPath } from '@/lib/router';
import { useRouterMode } from '@/lib/router-mode';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { ConfirmDialog } from '../firewall/parts';
import { useWed } from '../tuning/use-wed';
import { ReservationActions } from './reservation-actions';
import type { Device } from './api';
import { DevicePanel } from './device-panel';
import { DevicesList } from './devices-list';
import {
  type DeviceCounts,
  deviceCounts,
  type DeviceKind,
  deviceLabel,
  type HiddenMatch,
  leftDevices,
  removable,
  ofKind,
  searchMatch,
} from './model';
import { clientsQueries } from './queries';
import { useDeviceEdits } from './use-device-edits';

const KINDS: readonly { value: DeviceKind; label: string }[] = [
  {
    value: 'all',
    get label(): string {
      return tx('clients', 'page.all');
    },
  },
  { value: 'wifi', label: 'Wi-Fi' },
  {
    value: 'wired',
    get label(): string {
      return tx('clients', 'connection.wired');
    },
  },
];

/** Why a filtered list is empty, with no search typed. */
const NONE_OF_KIND: Readonly<Record<DeviceKind, string>> = {
  get all(): string {
    return tx('clients', 'empty.none');
  },
  get wifi(): string {
    return tx('clients', 'page.noDeviceIsOnTheWiFi');
  },
  get wired(): string {
    return tx('clients', 'page.noDeviceIsOnlineOnEthernetRight');
  },
};

/** How many of those being removed the confirm names; the rest are counted. */
const NAMED_IN_CONFIRM = 8;

function DevicesAnswer({
  counts,
  left,
  busy,
  onRemoveLeft,
}: {
  counts: DeviceCounts;
  /** how many offline devices nobody set up there are: "Remove offline devices" takes them */
  left: number;
  busy: boolean;
  onRemoveLeft: () => void;
}): ReactElement {
  const offline = counts.known - counts.online;
  return (
    <Answer columns={3}>
      <AnswerCell
        title={tx('clients', 'answer.online.title')}
        value={
          <>
            <Figure>{counts.online}</Figure>
            <span className="text-sm text-muted-foreground tabular">
              <T ns="clients" k="page.ofKnown" values={{ known: counts.known }} />
            </span>
          </>
        }
        action={
          left > 0 && (
            <Button variant="outline" size="sm" disabled={busy} onClick={onRemoveLeft}>
              {tx('clients', 'page.removeOfflineDevices')}
            </Button>
          )
        }
      >
        {counts.unknown === true
          ? tx('clients', 'connection.partial')
          : offline === 0
            ? tx('clients', 'answer.online.all')
            : tx('clients', 'answer.online.offline', { n: offline })}
      </AnswerCell>
      <AnswerCell
        title={tx('clients', 'answer.wifi.title')}
        value={<Figure>{counts.wifi}</Figure>}
        action={<GoLink to={pageLink('wifi')}>{tx('clients', 'link.wifi')}</GoLink>}
      >
        {counts.bands.length === 0
          ? tx('clients', 'answer.wifi.none')
          : counts.bands.map((b) => tx('clients', 'answer.wifi.band', { count: b.count, band: b.band })).join(' · ')}
      </AnswerCell>
      <AnswerCell title={tx('clients', 'connection.wired')} value={<Figure>{counts.wired}</Figure>}>
        {tx('clients', 'answer.wired.text')}
      </AnswerCell>
    </Answer>
  );
}

export function ClientsPage(): ReactElement {
  const { data, error, loading, refresh } = useLive(clientsQueries.devices());
  const vendors = useMacVendors();
  const edits = useDeviceEdits();
  const { busy } = edits;
  // the offline ones being removed, waiting on the confirm
  const [removing, setRemoving] = useState<{ devices: Device[]; staying: number }>();
  const mode = useRouterMode();
  // the speed limits: read once, and again after a save (useApply invalidates every read)
  const limitsQuery = useQuery(clientsQueries.limits());
  const limits = limitsQuery.data ?? (limitsQuery.isError ? null : undefined);
  const wed = useWed();
  // the device whose sheet is open; #/clients/<MAC> opens on one (Home's traffic map links to them)
  const asked = clientMac(useSubPath());
  const navigate = useNavigate();
  const [clicked, setEditing] = useState<string>();
  const editing = clicked ?? (asked === '' ? undefined : asked);
  const [query, setQuery] = useState('');
  const [kind, setKind] = useState<DeviceKind>('all');

  // the devices of the kind picked that match the search, and what each was found by that its row doesn't show
  const { shown, found } = useMemo(() => {
    const list: Device[] = [];
    const by = new Map<string, HiddenMatch>();
    for (const d of data?.devices ?? []) {
      if (!ofKind(d, kind)) continue;
      const m = searchMatch(d, query, macVendor(d.mac, vendors));
      if (m === undefined) continue;
      list.push(d);
      if (m !== 'shown') by.set(d.mac, m);
    }
    return { shown: list, found: by };
  }, [data, query, kind, vendors]);
  const filtered = query.trim() !== '' || kind !== 'all';
  const counts = useMemo(() => (data === undefined ? undefined : deviceCounts(data.devices)), [data]);
  const editingDevice = data?.devices.find((d) => d.mac === editing);
  const close = useCallback(() => {
    setEditing(undefined);
    // closed for good: the page's own address, so it doesn't open again on a reload
    if (asked !== '') void navigate({ ...pageLink('clients'), replace: true });
  }, [asked, navigate]);
  const limited = useCallback((mac: string) => mode !== 'ap' && limits?.limits.has(mac) === true, [mode, limits]);
  const left = useMemo(() => {
    const macs = new Set(data === undefined ? [] : leftDevices(data.devices, limited));
    return (data?.devices ?? []).filter((d) => macs.has(d.mac));
  }, [data, limited]);
  const offline = data?.devices.filter(removable).length ?? 0;
  // A device can reconnect, acquire a reservation or become unobservable
  // while the confirmation is open. Never add a newly offline device to it.
  if (removing !== undefined) {
    const eligible = new Set(left.map((d) => d.mac));
    const devices = removing.devices.filter((d) => eligible.has(d.mac));
    if (devices.length !== removing.devices.length) setRemoving(devices.length === 0 ? undefined : { ...removing, devices });
  }

  return (
    <>
      <PageHeader title={tx('clients', 'header.title')} description={tx('clients', 'page.everyDeviceOnYourNetworkRenameOne')} />
      <div className="flex flex-col gap-4">
        <ApplyStatus state={edits.status} />
        {error !== undefined && data === undefined ? (
          <LoadError error={error} retry={refresh} />
        ) : loading && data === undefined ? (
          <FormSkeleton />
        ) : (
          data !== undefined &&
          counts !== undefined && (
            <>
              <DevicesAnswer
                counts={counts}
                left={left.length}
                busy={busy}
                onRemoveLeft={() => {
                  setRemoving({ devices: left, staying: offline - left.length });
                }}
              />
              <div className="mt-2 flex flex-wrap items-center justify-between gap-x-4 gap-y-3">
                <h2 className="text-base font-semibold">
                  {tx('clients', 'list.title')}{' '}
                  <span className="text-sm font-normal text-muted-foreground tabular">
                    {filtered
                      ? tx('clients', 'page.of', { length: String(shown.length), length2: String(data.devices.length) })
                      : `· ${String(data.devices.length)}`}
                  </span>
                </h2>
                <div className="flex w-full flex-wrap items-center gap-3 sm:w-auto">
                  {data.lanDhcp !== false && <ReservationActions data={data} disabled={busy} />}
                  <Segmented label={tx('clients', 'page.whichDevices')} value={kind} options={KINDS} onChange={setKind} />
                  <div className="relative w-full sm:w-72">
                    <SearchIcon
                      className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
                      aria-hidden="true"
                    />
                    <Input
                      type="search"
                      aria-label={tx('clients', 'search.label')}
                      placeholder={tx('clients', 'page.searchNameIPMACOrDUID')}
                      value={query}
                      className="pl-9"
                      onChange={(e) => {
                        setQuery(e.target.value);
                      }}
                    />
                  </div>
                </div>
              </div>
              {shown.length > 0 ? (
                <DevicesList
                  devices={shown}
                  busy={busy}
                  found={found}
                  limits={mode === 'ap' ? undefined : limits?.limits}
                  limitsOff={wed.on}
                  onEdit={setEditing}
                />
              ) : (
                <Card className="items-start gap-3 px-5 py-6 text-sm">
                  {query.trim() === '' ? (
                    <>
                      <p className="text-muted-foreground">{NONE_OF_KIND[kind]}</p>
                      {kind === 'all' ? (
                        <GoLink to={pageLink('wifi')}>{tx('clients', 'link.wifi')}</GoLink>
                      ) : (
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => {
                            setKind('all');
                          }}
                        >
                          {tx('clients', 'page.showAllDevices')}
                        </Button>
                      )}
                    </>
                  ) : (
                    <>
                      <p className="text-muted-foreground">
                        <T
                          ns="clients"
                          k="page.noDeviceMatches"
                          values={{
                            value: kind === 'wifi' ? 'Wi-Fi ' : kind === 'wired' ? tx('clients', 'page.wired') : '',
                            value2: query.trim(),
                          }}
                        />
                      </p>
                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() => {
                          setQuery('');
                        }}
                      >
                        <XIcon /> {tx('clients', 'empty.clear')}
                      </Button>
                    </>
                  )}
                </Card>
              )}
            </>
          )
        )}
      </div>
      {editingDevice !== undefined && data !== undefined && (
        <DevicePanel
          // one of its own for each: the address can go from one device to another while it's open
          key={editingDevice.mac}
          device={editingDevice}
          data={data}
          edits={edits}
          onClose={close}
        />
      )}
      {removing !== undefined && (
        <RemoveLeftDialog
          {...removing}
          onClose={() => {
            setRemoving(undefined);
          }}
          onConfirm={() => {
            setRemoving(undefined);
            edits.remove(
              removing.devices.map((d) => d.mac),
              [],
            );
          }}
        />
      )}
    </>
  );
}

/** Are you sure? What goes, what stays, and that a device that comes back shows up again. */
function RemoveLeftDialog({
  devices,
  staying,
  onClose,
  onConfirm,
}: {
  devices: readonly Device[];
  /** offline ones that aren't removed: they were set up here */
  staying: number;
  onClose: () => void;
  onConfirm: () => void;
}): ReactElement {
  const n = devices.length;
  const named = devices.slice(0, NAMED_IN_CONFIRM);
  return (
    <ConfirmDialog
      title={tx('clients', 'page.removeCountPluralOneOther', { count: n })}
      action={tx('clients', 'deviceSheet.remove')}
      onClose={onClose}
      onConfirm={onConfirm}
    >
      <ul aria-label={tx('clients', 'page.devicesToRemove')} className="grid gap-1">
        {named.map((d) => (
          <li key={d.mac} className="flex flex-wrap gap-x-2">
            <span className="font-medium text-foreground">{deviceLabel(d.name)}</span>
            <span className="font-mono text-xs leading-5">{d.ip ?? d.mac}</span>
          </li>
        ))}
        {n > named.length && (
          <li>
            <T ns="clients" k="page.andCountPluralOneOther" values={{ count: n - named.length }} />
          </li>
        )}
      </ul>
      <p>{tx('clients', 'remove.leases', { count: n })}</p>
      {staying > 0 && <p>{tx('clients', 'remove.staying', { count: staying })}</p>}
    </ConfirmDialog>
  );
}
