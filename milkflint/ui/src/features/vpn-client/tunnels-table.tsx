import { tx } from '@/i18n/core';
// The tunnels, highest first: a device two of them name goes through the
// higher one. Each row moves up and down and switches on and off at once (as
// the firewall's rules do), and opens its sheet to edit.
import { ArrowDownIcon, ArrowUpIcon, SquarePenIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { type Column, DataTable } from '@/components/data-table';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { cn } from '@/lib/utils';
import { rowClick } from '../firewall/forms';
import { Traffic } from '../remote-access/parts';
import type { TunnelLive } from './live';
import { type ClientData, kindName, labelOf, serverText, takenText, type TunnelForm, whoSummary } from './model';

const BADGE = { ok: 'success', warn: 'warning', wait: 'info', off: 'secondary' } as const;

export function LiveBadge({ live }: { live: TunnelLive }): ReactElement {
  return <Badge variant={BADGE[live.tone]}>{live.word}</Badge>;
}

export interface TunnelActions {
  open: (t: TunnelForm) => void;
  move: (t: TunnelForm, dir: -1 | 1) => void;
  toggle: (t: TunnelForm, on: boolean) => void;
  /** a save is applying: the row controls wait */
  busy: boolean;
}

interface Row {
  t: TunnelForm;
  index: number;
  live: TunnelLive;
}

function MoveButtons({ r, count, actions }: { r: Row; count: number; actions: TunnelActions }): ReactElement {
  const name = labelOf(r.t);
  return (
    <span className="flex items-center">
      <Button
        variant="ghost"
        size="icon"
        className="size-8 text-muted-foreground hover:text-foreground"
        aria-label={tx('vpn-client', 'tunnelsTable.moveUp', { name })}
        title={tx('vpn-client', 'tunnelsTable.moveUp2')}
        disabled={r.index === 0 || actions.busy}
        onClick={() => {
          actions.move(r.t, -1);
        }}
      >
        <ArrowUpIcon />
      </Button>
      <Button
        variant="ghost"
        size="icon"
        className="size-8 text-muted-foreground hover:text-foreground"
        aria-label={tx('vpn-client', 'tunnelsTable.moveDown', { name })}
        title={tx('vpn-client', 'tunnelsTable.moveDown2')}
        disabled={r.index === count - 1 || actions.busy}
        onClick={() => {
          actions.move(r.t, 1);
        }}
      >
        <ArrowDownIcon />
      </Button>
    </span>
  );
}

function OnSwitch({ r, actions }: { r: Row; actions: TunnelActions }): ReactElement {
  return (
    <Switch
      checked={r.t.enabled}
      aria-label={tx('vpn-client', 'tunnelsTable.on', { value: labelOf(r.t) })}
      disabled={actions.busy}
      onCheckedChange={(v) => {
        actions.toggle(r.t, v);
      }}
    />
  );
}

function EditButton({ r, actions }: { r: Row; actions: TunnelActions }): ReactElement {
  return (
    <Button
      variant="ghost"
      size="icon"
      className="size-8 text-muted-foreground hover:text-foreground"
      aria-label={tx('vpn-client', 'tunnelsTable.edit', { value: labelOf(r.t) })}
      title={tx('vpn-client', 'tunnelsTable.edit2')}
      onClick={() => {
        actions.open(r.t);
      }}
    >
      <SquarePenIcon />
    </Button>
  );
}

function NameCell({ t }: { t: TunnelForm }): ReactElement {
  return (
    <span className="flex min-w-0 flex-col">
      <span className="truncate font-medium">{labelOf(t)}</span>
      <span className="truncate text-xs text-muted-foreground">
        {kindName(t)} · <span className="font-mono">{serverText(t)}</span>
      </span>
    </span>
  );
}

function WhoCell({ t, tunnels, data }: { t: TunnelForm; tunnels: readonly TunnelForm[]; data: ClientData }): ReactElement {
  const taken = takenText(tunnels, t);
  return (
    <span className="flex min-w-0 flex-col">
      <span className="line-clamp-2">{t.enabled ? whoSummary(t, data) : tx('vpn-client', 'tunnelsTable.noOneWhileItsOff')}</span>
      {taken !== undefined && <span className="text-xs text-muted-foreground">{taken}</span>}
    </span>
  );
}

function StateCell({ live }: { live: TunnelLive }): ReactElement {
  return (
    <span className="flex flex-col items-start gap-1">
      <LiveBadge live={live} />
      {live.traffic !== undefined && live.tone === 'ok' && (
        <span className="text-xs whitespace-nowrap text-muted-foreground">
          <Traffic down={live.traffic.down} up={live.traffic.up} />
        </span>
      )}
    </span>
  );
}

export function TunnelsTable({
  tunnels,
  lives,
  data,
  actions,
}: {
  tunnels: readonly TunnelForm[];
  lives: ReadonlyMap<string, TunnelLive>;
  data: ClientData;
  actions: TunnelActions;
}): ReactElement {
  const rows: Row[] = tunnels.map((t, index) => ({
    t,
    index,
    live: lives.get(t.name) ?? { tone: 'off', word: tx('vpn-client', 'conn.off.badge'), text: '' },
  }));
  const count = rows.length;
  // one tunnel has no order to change
  const order: Column<Row>[] = [
    {
      label: tx('vpn-client', 'tunnelsTable.order'),
      className: 'w-24',
      cell: (r) => (
        <span className="flex items-center gap-1">
          <span className="w-4 text-right text-xs text-muted-foreground tabular">{r.index + 1}</span>
          <MoveButtons r={r} count={count} actions={actions} />
        </span>
      ),
    },
  ];
  const columns: Column<Row>[] = [
    ...(count > 1 ? order : []),
    { label: tx('vpn-client', 'tunnelsTable.tunnel'), className: 'max-w-72', cell: (r) => <NameCell t={r.t} /> },
    {
      label: tx('vpn-client', 'whoCard.title'),
      className: 'max-w-64 text-sm',
      cell: (r) => <WhoCell t={r.t} tunnels={tunnels} data={data} />,
    },
    { label: tx('vpn-client', 'tunnelsTable.state'), cell: (r) => <StateCell live={r.live} /> },
    { label: tx('vpn-client', 'answer.kill.on'), className: 'w-14', cell: (r) => <OnSwitch r={r} actions={actions} /> },
    {
      label: tx('vpn-client', 'tunnelsTable.edit2'),
      className: 'w-12 py-1 text-right',
      hidden: true,
      cell: (r) => <EditButton r={r} actions={actions} />,
    },
  ];
  return (
    <DataTable
      label={tx('vpn-client', 'tunnelsTable.vPNTunnelsHighestFirst')}
      columns={columns}
      rows={rows}
      rowKey={(r) => r.t.name}
      empty={null}
      framed={false}
      inset
      wide="md"
      rowProps={(r) => ({
        onClick: rowClick(() => {
          actions.open(r.t);
        }),
        className: cn('cursor-pointer', !r.t.enabled && 'text-muted-foreground'),
      })}
      card={(r) => (
        <div className="flex flex-col gap-2 px-4 py-3">
          <span className="flex items-start justify-between gap-3">
            <span className="flex min-w-0 gap-2">
              {count > 1 && <span className="pt-px text-xs text-muted-foreground tabular">{r.index + 1}</span>}
              <NameCell t={r.t} />
            </span>
            <LiveBadge live={r.live} />
          </span>
          <span className="text-sm text-muted-foreground">
            <WhoCell t={r.t} tunnels={tunnels} data={data} />
          </span>
          <span className="flex items-center justify-between gap-2">
            {count > 1 ? <MoveButtons r={r} count={count} actions={actions} /> : <span />}
            <span className="flex items-center gap-2">
              <OnSwitch r={r} actions={actions} />
              <EditButton r={r} actions={actions} />
            </span>
          </span>
        </div>
      )}
    />
  );
}
