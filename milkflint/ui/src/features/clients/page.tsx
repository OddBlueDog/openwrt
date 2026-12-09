// All devices: every device the router knows of, opening on how many are
// online and how (Wi-Fi by band, or wired), then the list. A row opens the
// device's side sheet: rename it, fix its address on each network, limit its speed, and
// the way to block it or see its data usage. A limited device's row says so. The list shows all of them, or those on Wi-Fi or
// on a cable now, and searches by name, IPv4 or IPv6 address, MAC or DUID.
// Devices that have left can be removed: one from its sheet, or the
// offline ones nobody set up all at once.
// Polled every 5 s.
import { SearchIcon, XIcon } from 'lucide-react';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactElement, useCallback, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { errorMessage } from '@/lib/utils';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { useRouterMode } from '@/lib/router-mode';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { ConfirmDialog } from '../firewall/parts';
import { useWed } from '../tuning/use-wed';
import { DeviceSheet } from './device-sheet';
import { type Device, forgetDevices } from './api';
import { DevicesList } from './devices-list';
import {
  type DeviceCounts,
  deviceCounts,
  type DeviceKind,
  deviceLabel,
  forgetChanges,
  forgetWhat,
  type HiddenMatch,
  leftDevices,
  ofKind,
  searchMatch,
} from './model';
import { clientsQueries, refreshDevices } from './queries';

const plural = (n: number, one: string, many: string): string => `${String(n)} ${n === 1 ? one : many}`;

const KINDS: readonly { value: DeviceKind; label: string }[] = [
  { value: 'all', label: 'All' },
  { value: 'wifi', label: 'Wi-Fi' },
  { value: 'wired', label: 'Wired' },
];

/** Why a filtered list is empty, with no search typed. */
const NONE_OF_KIND: Readonly<Record<DeviceKind, string>> = {
  all: 'No devices yet. They show up here when they join the Wi-Fi or plug into a LAN port.',
  wifi: 'No device is on the Wi-Fi right now.',
  wired: 'No device is online on a cable right now.',
};

/** What's being removed, waiting on the confirm: one device from its sheet, or those that have left. */
type Removing = { kind: 'one'; device: Device } | { kind: 'left'; devices: Device[]; staying: number };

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

/** What a removal's toast says: who went, and what stayed and why (answering now, or a lease dnsmasq kept: those stay listed). */
function removedState(asked: number, r: { online: string[]; kept: string[] }, name?: string): ApplyState {
  const gone = asked - r.online.length - r.kept.length;
  const notes = [
    ...(r.online.length > 0
      ? [`${plural(r.online.length, 'is', 'are')} online again, so ${r.online.length === 1 ? 'it stays' : 'they stay'}.`]
      : []),
    ...(r.kept.length > 0
      ? [
          `The router couldn’t release ${r.kept.length === 1 ? 'one address lease' : `${String(r.kept.length)} address leases`}: ${r.kept.length === 1 ? 'that device leaves' : 'those devices leave'} the list when ${r.kept.length === 1 ? 'it expires' : 'they expire'}.`,
        ]
      : []),
  ];
  return {
    phase: 'done',
    nothingChanged: gone === 0,
    title:
      gone === 0
        ? 'Nothing removed'
        : name !== undefined && asked === 1
          ? `Removed ${name}`
          : `Removed ${plural(gone, 'device', 'devices')}`,
    note: notes.length === 0 ? undefined : notes.join(' '),
  };
}

export function ClientsPage(): ReactElement {
  const { data, error, loading, refresh } = useLive(clientsQueries.devices());
  // a save refreshes the list (useApply invalidates every read)
  const { state, apply } = useApply();
  const client = useQueryClient();
  // a removal's own progress, shown instead of the last save's until the next save
  const [removal, setRemoval] = useState<ApplyState>();
  const [removing, setRemoving] = useState<Removing>();
  const mode = useRouterMode();
  // the speed limits: read once, and again after a save (useApply invalidates every read)
  const limitsQuery = useQuery(clientsQueries.limits());
  const limits = limitsQuery.data ?? (limitsQuery.isError ? null : undefined);
  const wed = useWed();
  const [editing, setEditing] = useState<string>();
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
  }, []);
  const limited = useCallback((mac: string) => mode !== 'ap' && limits?.limits.has(mac) === true, [mode, limits]);
  const left = useMemo(() => {
    const macs = new Set(data === undefined ? [] : leftDevices(data.devices, limited));
    return (data?.devices ?? []).filter((d) => macs.has(d.mac));
  }, [data, limited]);
  const offline = counts === undefined ? 0 : counts.known - counts.online;
  const busy = state.phase === 'applying' || removal?.phase === 'applying';

  // forget them (their leases and neighbour entries), then save what goes with them (a name, a limit):
  // one that answers again is left as it is, settings and all
  const remove = async (macs: readonly string[], changes: Change[], name?: string): Promise<void> => {
    setRemoval({ phase: 'applying' });
    try {
      const r = await forgetDevices(macs);
      if (changes.length > 0 && r.online.length === 0) {
        const end = await apply(changes);
        if (end.phase === 'failed') {
          setRemoval({ ...end, title: 'Couldn’t remove it' });
          return;
        }
      } else {
        await refreshDevices(client);
      }
      setRemoval(removedState(macs.length, r, name));
    } catch (err) {
      setRemoval({ phase: 'failed', title: 'Couldn’t remove', message: errorMessage(err) });
    }
  };

  return (
    <>
      <PageHeader
        title="All devices"
        description="Every device on your network: rename one, give it a fixed address, limit its speed, or block it."
      />
      <div className="flex flex-col gap-4">
        <ApplyStatus state={removal ?? state} />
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
                  setRemoving({ kind: 'left', devices: left, staying: offline - left.length });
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
        <DeviceSheet
          device={editingDevice}
          data={data}
          links={mode !== 'ap'}
          limits={limits}
          wed={{ on: wed.on, known: wed.known, offChanges: () => wed.offChanges() }}
          onClose={close}
          onSave={(changes) => {
            close();
            setRemoval(undefined);
            void apply(changes);
          }}
          onRemove={() => {
            setRemoving({ kind: 'one', device: editingDevice });
          }}
        />
      )}
      {removing !== undefined && (
        <RemoveDialog
          removing={removing}
          hasLimit={(mac) => limits?.limits.has(mac) === true}
          onClose={() => {
            setRemoving(undefined);
          }}
          onConfirm={() => {
            setRemoving(undefined);
            if (removing.kind === 'left') {
              void remove(
                removing.devices.map((d) => d.mac),
                [],
              );
              return;
            }
            const d = removing.device;
            close();
            void remove([d.mac], forgetChanges(d.mac, d.hosts, limits?.limits.get(d.mac)?.section), deviceLabel(d.name));
          }}
        />
      )}
    </>
  );
}

/** Are you sure? What goes, and that a device that comes back shows up again. */
function RemoveDialog({
  removing,
  hasLimit,
  onClose,
  onConfirm,
}: {
  removing: Removing;
  hasLimit: (mac: string) => boolean;
  onClose: () => void;
  onConfirm: () => void;
}): ReactElement {
  if (removing.kind === 'left') {
    const n = removing.devices.length;
    const named = removing.devices.slice(0, NAMED_IN_CONFIRM);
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
        {removing.staying > 0 && (
          <p>
            {plural(removing.staying, 'other stays', 'others stay')}: you gave {removing.staying === 1 ? 'it' : 'them'} a name, a
            fixed address or a speed limit. Remove {removing.staying === 1 ? 'it' : 'those'} from{' '}
            {removing.staying === 1 ? 'its' : 'their'} own {removing.staying === 1 ? 'sheet' : 'sheets'}.
          </p>
        )}
      </ConfirmDialog>
    );
  }
  const d = removing.device;
  const what = forgetWhat(d, hasLimit(d.mac));
  return (
    <ConfirmDialog title={`Remove ${deviceLabel(d.name)}?`} action="Remove" onClose={onClose} onConfirm={onConfirm}>
      <p>
        The router forgets its address lease{what === undefined ? '' : ` and ${what}`}. If it comes back, it shows up again
        {what === undefined ? '' : ' as a new device'}.
      </p>
    </ConfirmDialog>
  );
}
