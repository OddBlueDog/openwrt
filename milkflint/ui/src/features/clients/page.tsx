// All devices: every device the router knows of, opening on how many are
// online and how (Wi-Fi by band, or wired), then the list. A row opens the
// device's side sheet: rename it, reserve its address, limit its speed, and
// the way to block it or see its data usage. A limited device's row says so. The list shows all of them, or those on Wi-Fi or
// on a cable now, and searches by name, IPv4 or IPv6 address, MAC or DUID.
// Polled every 5 s.
import { SearchIcon, XIcon } from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, useCallback, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { useApply } from '@/hooks/use-apply';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { useRouterMode } from '@/lib/router-mode';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { useWed } from '../tuning/use-wed';
import { DeviceSheet } from './device-sheet';
import type { Device } from './api';
import { DevicesList } from './devices-list';
import { type DeviceCounts, deviceCounts, type DeviceKind, type HiddenMatch, ofKind, searchMatch } from './model';
import { clientsQueries } from './queries';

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

function DevicesAnswer({ counts }: { counts: DeviceCounts }): ReactElement {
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
  // a save refreshes the list (useApply invalidates every read)
  const { state, apply } = useApply();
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

  return (
    <>
      <PageHeader
        title="All devices"
        description="Every device on your network: rename one, give it a fixed address, limit its speed, or block it."
      />
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {error !== undefined && data === undefined ? (
          <LoadError error={error} retry={refresh} />
        ) : loading && data === undefined ? (
          <FormSkeleton />
        ) : (
          data !== undefined &&
          counts !== undefined && (
            <>
              <DevicesAnswer counts={counts} />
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
                  busy={state.phase === 'applying'}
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
            void apply(changes);
          }}
        />
      )}
    </>
  );
}
