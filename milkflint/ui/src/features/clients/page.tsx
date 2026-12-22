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
import { useLive } from '@/lib/query/use-live';
import { pageLink, useSubPath } from '@/lib/router';
import { useRouterMode } from '@/lib/router-mode';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { ConfirmDialog } from '../firewall/parts';
import { plural } from '../firewall/summary';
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
  ofKind,
  searchMatch,
} from './model';
import { clientsQueries } from './queries';
import { useDeviceEdits } from './use-device-edits';

const KINDS: readonly { value: DeviceKind; label: string }[] = [
  { value: 'all', label: 'All' },
  { value: 'wifi', label: 'Wi-Fi' },
  { value: 'wired', label: 'Wired' },
];

/** Why a filtered list is empty, with no search typed. */
const NONE_OF_KIND: Readonly<Record<DeviceKind, string>> = {
  all: 'No devices yet. They show up here when they join the Wi-Fi or plug into a LAN port.',
  wifi: 'No device is on the Wi-Fi right now.',
  wired: 'No device is online on Ethernet right now.',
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
        title="Online now"
        value={
          <>
            <Figure>{counts.online}</Figure>
            <span className="text-sm text-muted-foreground tabular">of {counts.known} known</span>
          </>
        }
        action={
          left > 0 && (
            <Button variant="outline" size="sm" disabled={busy} onClick={onRemoveLeft}>
              Remove offline devices
            </Button>
          )
        }
      >
        {offline === 0
          ? 'Every device the router knows of.'
          : `${plural(offline, 'other is', 'others are')} offline: seen earlier, or named here.`}
      </AnswerCell>
      <AnswerCell
        title="On Wi-Fi"
        value={<Figure>{counts.wifi}</Figure>}
        action={<GoLink to={pageLink('wifi')}>Wi-Fi networks</GoLink>}
      >
        {counts.bands.length === 0 ? 'None right now.' : counts.bands.map((b) => `${String(b.count)} on ${b.band}`).join(' · ')}
      </AnswerCell>
      <AnswerCell title="Wired" value={<Figure>{counts.wired}</Figure>}>
        Through a LAN port, or a switch or access point behind one.
      </AnswerCell>
    </Answer>
  );
}

export function ClientsPage(): ReactElement {
  const { data, error, loading, refresh } = useLive(clientsQueries.devices());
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
  const asked = useSubPath().toLowerCase();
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
      const m = searchMatch(d, query);
      if (m === undefined) continue;
      list.push(d);
      if (m !== 'shown') by.set(d.mac, m);
    }
    return { shown: list, found: by };
  }, [data, query, kind]);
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
  const offline = counts === undefined ? 0 : counts.known - counts.online;

  return (
    <>
      <PageHeader
        title="All devices"
        description="Every device on your network: rename one, give it a fixed address, limit its speed, or block it."
      />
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
                  Devices{' '}
                  <span className="text-sm font-normal text-muted-foreground tabular">
                    {filtered
                      ? `· ${String(shown.length)} of ${String(data.devices.length)}`
                      : `· ${String(data.devices.length)}`}
                  </span>
                </h2>
                <div className="flex w-full flex-wrap items-center gap-3 sm:w-auto">
                  {data.lanDhcp !== false && <ReservationActions data={data} disabled={busy} />}
                  <Segmented label="Which devices" value={kind} options={KINDS} onChange={setKind} />
                  <div className="relative w-full sm:w-72">
                    <SearchIcon
                      className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
                      aria-hidden="true"
                    />
                    <Input
                      type="search"
                      aria-label="Search devices"
                      placeholder="Search name, IP, MAC or DUID"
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
                        <GoLink to={pageLink('wifi')}>Wi-Fi networks</GoLink>
                      ) : (
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => {
                            setKind('all');
                          }}
                        >
                          Show all devices
                        </Button>
                      )}
                    </>
                  ) : (
                    <>
                      <p className="text-muted-foreground">
                        No {kind === 'wifi' ? 'Wi-Fi ' : kind === 'wired' ? 'wired ' : ''}device matches “{query.trim()}”.
                      </p>
                      <Button
                        variant="outline"
                        size="sm"
                        onClick={() => {
                          setQuery('');
                        }}
                      >
                        <XIcon /> Clear the search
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
      title={`Remove ${plural(n, 'offline device', 'offline devices')}?`}
      action="Remove"
      onClose={onClose}
      onConfirm={onConfirm}
    >
      <ul aria-label="Devices to remove" className="grid gap-1">
        {named.map((d) => (
          <li key={d.mac} className="flex flex-wrap gap-x-2">
            <span className="font-medium text-foreground">{deviceLabel(d.name)}</span>
            <span className="font-mono text-xs leading-5">{d.ip ?? d.mac}</span>
          </li>
        ))}
        {n > named.length && <li>and {plural(n - named.length, 'other', 'others')}</li>}
      </ul>
      <p>
        The router forgets {n === 1 ? 'its address lease' : 'their address leases'}.{' '}
        {n === 1 ? 'If it’s only asleep or quiet, it shows' : 'Any that are only asleep or quiet show'} up again when{' '}
        {n === 1 ? 'it next talks' : 'they next talk'} to the router.
      </p>
      {staying > 0 && (
        <p>
          {plural(staying, 'other stays', 'others stay')}: you gave {staying === 1 ? 'it' : 'them'} a name, a fixed address or a
          speed limit. Remove {staying === 1 ? 'it' : 'those'} from {staying === 1 ? 'its' : 'their'} own{' '}
          {staying === 1 ? 'sheet' : 'sheets'}.
        </p>
      )}
    </ConfirmDialog>
  );
}
