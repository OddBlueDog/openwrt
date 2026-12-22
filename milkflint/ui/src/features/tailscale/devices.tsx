// The tailnet's other devices: whether each is online and how it's reached,
// and in its sheet its addresses, what it shares and a ping.
import { ActivityIcon, ChevronRightIcon, LoaderCircleIcon } from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { CardHeading, InfoRow } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { EditorSheet } from '@/components/editor-sheet';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { errorMessage } from '@/lib/utils';
import { Traffic } from '../remote-access/parts';
import type { Peer, TailscaleStatus } from './model';
import { Copyable } from './parts';
import { usePing } from './queries';
import { peerState, pingText, reachedText, systemName, wayText } from './view';

/** From this many devices, a box to find one. */
const FIND_FROM = 9;
const PAGE = 25;

function PeerSheet({ peer, now, onClose }: { peer: Peer; now: number; onClose: () => void }): ReactElement {
  const ping = usePing();
  const state = peerState(peer, now);
  const address = peer.addresses[0];
  const way = wayText(peer);
  const about = [systemName(peer.os), peer.owner].filter((x) => x !== null && x !== '').join(' · ');
  const said = ping.isError ? errorMessage(ping.error) : ping.data === undefined ? undefined : pingText(ping.data);
  return (
    <EditorSheet
      title={peer.name}
      description={about === '' ? 'In your tailnet' : about}
      focusSheet
      onClose={onClose}
      status={
        <p role="status" className="text-sm">
          {said}
        </p>
      }
      actions={
        <Button
          variant="outline"
          disabled={ping.isPending || address === undefined}
          onClick={() => {
            if (address !== undefined) ping.mutate(address);
          }}
        >
          {ping.isPending ? <LoaderCircleIcon className="animate-spin" /> : <ActivityIcon />}
          Ping
        </Button>
      }
    >
      <div className="flex flex-col px-6 py-3">
        <InfoRow label="State">
          <Badge variant={state.tone}>{state.text}</Badge>
        </InfoRow>
        {way !== undefined && <InfoRow label="Reached">{way}</InfoRow>}
        {peer.via === 'direct' && peer.through !== null && (
          <InfoRow label="At">
            <Copyable value={peer.through} label="where it’s reached" />
          </InfoRow>
        )}
        {peer.dns_name !== null && (
          <InfoRow label="Name">
            <Copyable value={peer.dns_name} label="its name" />
          </InfoRow>
        )}
        {peer.addresses.map((a, i) => (
          <InfoRow key={a} label={i === 0 ? 'Address' : ''}>
            <Copyable value={a} label="its address" />
          </InfoRow>
        ))}
        {(peer.rx > 0 || peer.tx > 0) && (
          <InfoRow label="Since Tailscale started">
            <Traffic down={peer.rx} up={peer.tx} />
          </InfoRow>
        )}
        {peer.tags.length > 0 && <InfoRow label="Tags">{peer.tags.map((t) => t.replace(/^tag:/, '')).join(', ')}</InfoRow>}
        {peer.shared_in && <InfoRow label="From">Another tailnet</InfoRow>}
        {peer.exit_option && <InfoRow label="Exit node">Can be used as one</InfoRow>}
        {peer.routes.length > 0 && <InfoRow label="Shares">{peer.routes.join(', ')}</InfoRow>}
      </div>
    </EditorSheet>
  );
}

function columnsFor(now: number, open: (id: string) => void): Column<Peer>[] {
  return [
    {
      label: 'Device',
      sort: (p) => p.name,
      cell: (p) => (
        <button
          type="button"
          onClick={() => {
            open(p.id);
          }}
          className="flex min-w-0 cursor-pointer items-center gap-1 rounded-sm text-left font-medium hover:text-primary"
        >
          <span className="min-w-0 [overflow-wrap:anywhere]">{p.name}</span>
          <ChevronRightIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
        </button>
      ),
    },
    {
      label: 'State',
      sort: (p) => (p.online ? 0 : 1),
      cell: (p) => {
        const s = peerState(p, now);
        return <Badge variant={s.tone}>{s.text}</Badge>;
      },
    },
    {
      label: 'Address',
      sort: (p) => p.addresses[0],
      cell: (p) => (p.addresses[0] === undefined ? '' : <Copyable value={p.addresses[0]} label={`${p.name}’s address`} />),
    },
    { label: 'System', sort: (p) => systemName(p.os), cell: (p) => systemName(p.os) },
    {
      label: 'Reached',
      title: 'How this router reaches it, while they talk',
      cell: (p) => <span className="text-muted-foreground">{reachedText(p)}</span>,
    },
  ];
}

export function DevicesCard({ status, now }: { status: TailscaleStatus; now: number }): ReactElement {
  const [open, setOpen] = useState<string>();
  const [find, setFind] = useState('');
  const { peers, peers_total } = status;
  const peer = peers.find((p) => p.id === open);
  const q = find.trim().toLowerCase();
  const shown = peers.filter((p) =>
    [p.name, p.dns_name, p.owner, systemName(p.os), ...p.addresses, ...p.tags].some((x) => x?.toLowerCase().includes(q) === true),
  );
  const columns = useMemo(() => columnsFor(now, setOpen), [now]);
  return (
    <Card className="gap-4 pb-0">
      <CardHeading
        title="Devices in your tailnet"
        status={
          peers.length < peers_total
            ? `The first ${String(peers.length)} of ${String(peers_total)}, those online first.`
            : undefined
        }
        action={
          peers.length >= FIND_FROM && (
            <Input
              type="search"
              aria-label="Find a device"
              placeholder="Find a device"
              className="w-48"
              value={find}
              onChange={(e) => {
                setFind(e.target.value);
              }}
            />
          )
        }
      />
      <DataTable
        label="Devices in your tailnet"
        columns={columns}
        rows={shown}
        rowKey={(p) => p.id}
        framed={false}
        inset
        pageSize={PAGE}
        empty={
          peers.length === 0
            ? 'Only this router so far. Install Tailscale on your phone or laptop and sign in the same way: it shows up here.'
            : 'No device matches.'
        }
        defaultOrder="Online first"
      />
      {peer !== undefined && (
        <PeerSheet
          key={peer.id}
          peer={peer}
          now={now}
          onClose={() => {
            setOpen(undefined);
          }}
        />
      )}
    </Card>
  );
}
