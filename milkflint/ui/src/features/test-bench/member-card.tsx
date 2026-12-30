import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import {
  CheckIcon,
  CrownIcon,
  EthernetPortIcon,
  LaptopIcon,
  PencilIcon,
  SmartphoneIcon,
  TabletIcon,
  UserMinusIcon,
  WifiIcon,
  XIcon,
} from 'lucide-react';
import { type ReactElement, type SyntheticEvent, useState } from 'react';
import { SignalBars } from '@/components/charts/signal-bars';
import { type Column, DataTable } from '@/components/data-table';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { formatNumber } from '@/lib/format';
import { errorMessage } from '@/lib/utils';
import type { Link, Member } from './api';
import { Arrowed, Dir } from '@/components/dir';
import { presence } from './summary';
import { agentText, parseAgent } from './ua';

/** "5 GHz · ch 44 · 80 MHz" */
function wifiText(l: Link): string {
  const parts = [
    l.band === undefined || l.band === null ? undefined : `${l.band} GHz`,
    l.channel === undefined || l.channel === null ? undefined : tx('test-bench', 'member.channel', { channel: l.channel }),
    l.width === undefined || l.width === null ? undefined : `${String(l.width)} MHz`,
  ];
  const text = parts.filter((p) => p !== undefined).join(' · ');
  return text === '' ? 'Wi-Fi' : text;
}

const mbit = (v: number | null | undefined): string => (v === undefined || v === null ? '—' : formatNumber(v, v < 100 ? 1 : 0));

export function LinkLine({ link }: { link: Link | null | undefined }): ReactElement {
  if (link === undefined || link === null) {
    return <span className="text-muted-foreground">{tx('test-bench', 'member.link.unknown')}</span>;
  }
  if (link.kind === 'wired') {
    const speed =
      link.speed === undefined || link.speed === null
        ? undefined
        : link.speed >= 1000
          ? `${formatNumber(link.speed / 1000, 1)} Gbit/s`
          : `${String(link.speed)} Mbit/s`;
    return (
      <span className="inline-flex min-w-0 items-center gap-1.5">
        <EthernetPortIcon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
        <span className="truncate">
          {tx('test-bench', 'memberCard.wired')} {link.port ?? link.dev ?? tx('test-bench', 'member.portUnknown')}
          {speed !== undefined && ` · ${speed}`}
        </span>
      </span>
    );
  }
  return (
    <span className="flex min-w-0 flex-col gap-0.5">
      <span className="inline-flex min-w-0 items-center gap-1.5">
        <WifiIcon className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
        <span className="truncate">{wifiText(link)}</span>
        {link.generation !== undefined && link.generation !== null && (
          <span className="shrink-0 text-muted-foreground">
            <T ns="test-bench" k="memberCard.wiFi" values={{ generation: link.generation }} />
          </span>
        )}
      </span>
      {link.signal !== undefined && link.signal !== null && (
        <span className="inline-flex flex-wrap items-center gap-x-1.5 text-muted-foreground">
          <SignalBars dbm={link.signal} className="ml-0.5" />
          {/* the router's send rate is the device's download */}
          <span className="inline-flex items-center gap-1 tabular">
            {link.signal} {tx('test-bench', 'memberCard.dBm')} <Dir d="down" /> {mbit(link.tx_mbit)} <Dir d="up" />{' '}
            {mbit(link.rx_mbit)} Mbit/s
          </span>
        </span>
      )}
    </span>
  );
}

function DeviceIcon({ ua }: { ua: string | null | undefined }): ReactElement {
  const a = parseAgent(ua);
  const Icon = a.device === 'phone' ? SmartphoneIcon : a.device === 'tablet' ? TabletIcon : LaptopIcon;
  return <Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden="true" />;
}

/** Whether the device is there and its page in front, in a word. */
function Presence({ m }: { m: Member }): ReactElement {
  const p = presence(m);
  if (p === 'away')
    return (
      <Badge variant="warning">
        <T ns="test-bench" k="memberCard.awayS" values={{ value: formatNumber(m.seen_ms / 1000) }} />
      </Badge>
    );
  if (p === 'hidden') return <Badge variant="warning">{tx('test-bench', 'member.hidden')}</Badge>;
  return <Badge variant="success">{tx('test-bench', 'member.ready')}</Badge>;
}

function NameEditor({
  name,
  onSave,
  onCancel,
}: {
  name: string;
  onSave: (name: string) => Promise<void>;
  onCancel: () => void;
}): ReactElement {
  const [value, setValue] = useState(name);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const submit = async (e: SyntheticEvent<HTMLFormElement>): Promise<void> => {
    e.preventDefault();
    setBusy(true);
    try {
      await onSave(value.trim());
    } catch (err) {
      setError(errorMessage(err));
      setBusy(false);
    }
  };
  return (
    <form onSubmit={(e) => void submit(e)} className="flex min-w-0 flex-1 flex-col gap-1">
      <div className="flex items-center gap-1">
        <Input
          aria-label={tx('test-bench', 'member.name.label')}
          value={value}
          maxLength={32}
          className="h-8 min-w-0"
          onChange={(e) => {
            setValue(e.target.value);
          }}
        />
        <Button
          type="submit"
          size="icon"
          variant="ghost"
          className="size-8"
          disabled={busy || value.trim() === ''}
          aria-label={tx('test-bench', 'member.name.save')}
        >
          <CheckIcon />
        </Button>
        <Button
          type="button"
          size="icon"
          variant="ghost"
          className="size-8"
          onClick={onCancel}
          aria-label={tx('test-bench', 'member.name.keep')}
        >
          <XIcon />
        </Button>
      </div>
      {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
    </form>
  );
}

export interface MemberActions {
  rename?: (name: string) => Promise<void>;
  makeCoordinator?: () => Promise<void>;
  remove?: () => Promise<void>;
}

export interface MemberEntry {
  m: Member;
  me: boolean;
  coordinator: boolean;
  /** what it's doing in the run, when one is on */
  phaseLabel: string | undefined;
  actions: MemberActions;
}

/** A member's row state: renaming, and an action under way or failed. */
interface RowState {
  editing: boolean;
  busy: boolean;
  error: string | undefined;
}
const IDLE: RowState = { editing: false, busy: false, error: undefined };

/** A member's row: its entry and its state, with what changes that. */
interface MemberRow extends RowState {
  e: MemberEntry;
  setEditing: (v: boolean) => void;
  act: (f: (() => Promise<void>) | undefined) => Promise<void>;
}

/** The rows, each with its state, kept by member here (its cells and its card share it). */
function useRows(entries: readonly MemberEntry[]): MemberRow[] {
  const [states, setStates] = useState<ReadonlyMap<string, RowState>>(new Map());
  return entries.map((e) => {
    const id = e.m.id;
    const set = (s: Partial<RowState>): void => {
      setStates((all) => new Map(all).set(id, { ...(all.get(id) ?? IDLE), ...s }));
    };
    return {
      e,
      ...(states.get(id) ?? IDLE),
      setEditing: (editing) => {
        set({ editing });
      },
      act: async (f) => {
        if (f === undefined) return;
        set({ busy: true, error: undefined });
        try {
          await f();
          set({ busy: false });
        } catch (err) {
          set({ busy: false, error: errorMessage(err) });
        }
      },
    };
  });
}

/** You and Coordinator, as marks beside a device. */
function Marks({ e }: { e: MemberEntry }): ReactElement | null {
  if (!e.me && !e.coordinator) return null;
  return (
    <span className="inline-flex flex-wrap items-center gap-1.5">
      {e.me && <Badge variant="secondary">{tx('test-bench', 'member.you')}</Badge>}
      {e.coordinator && (
        <Badge variant="outline">
          <CrownIcon /> {tx('test-bench', 'bench.coordinator.title')}
        </Badge>
      )}
    </span>
  );
}

/** The device's name (renamed in place) and its browser, with its address when `ip`; `marks` beside the name. */
function NameBlock({
  e,
  editing,
  setEditing,
  marks,
  ip,
}: {
  e: MemberEntry;
  editing: boolean;
  setEditing: (v: boolean) => void;
  marks: boolean;
  ip: boolean;
}): ReactElement {
  const { m, actions } = e;
  const rename = actions.rename;
  return (
    <div className="flex min-w-0 flex-1 items-start gap-2.5">
      <DeviceIcon ua={m.ua} />
      {editing && rename !== undefined ? (
        <NameEditor
          name={m.name}
          onSave={async (name) => {
            await rename(name);
            setEditing(false);
          }}
          onCancel={() => {
            setEditing(false);
          }}
        />
      ) : (
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-1">
            <span className="truncate font-medium">{m.name}</span>
            {rename !== undefined && (
              <Button
                type="button"
                size="icon"
                variant="ghost"
                className="size-6 text-muted-foreground"
                aria-label={tx('test-bench', 'member.rename', { name: m.name })}
                onClick={() => {
                  setEditing(true);
                }}
              >
                <PencilIcon className="size-3" />
              </Button>
            )}
            {marks && <Marks e={e} />}
          </div>
          <span className="truncate text-xs text-muted-foreground">
            {agentText(parseAgent(m.ua))}
            {ip && <span className="font-mono"> · {m.ip}</span>}
          </span>
        </div>
      )}
    </div>
  );
}

const clockText = (m: Member): string =>
  m.clock_us === undefined || m.clock_us === null
    ? tx('test-bench', 'member.clock.notSynced')
    : tx('test-bench', 'member.clock.uncertainty', { value: formatNumber(m.clock_us / 1000, m.clock_us < 10_000 ? 1 : 0) });

const iconButton = 'size-8 text-muted-foreground hover:text-foreground';

/** The bench's devices in the order they joined: name, browser, how it's connected, its clock and state. */
const memberColumns: readonly Column<MemberRow>[] = [
  {
    get label(): string {
      return tx('test-bench', 'member.column.device');
    },
    cell: (r) => (
      <>
        <NameBlock e={r.e} editing={r.editing} setEditing={r.setEditing} marks ip />
        {r.error !== undefined && <p className="mt-1 text-xs text-destructive">{r.error}</p>}
      </>
    ),
    className: 'min-w-48',
  },
  {
    get label(): string {
      return tx('test-bench', 'member.column.connected');
    },
    cell: (r) => <LinkLine link={r.e.m.link} />,
    className: 'max-w-72 text-xs',
  },
  {
    get label(): string {
      return tx('test-bench', 'member.column.clock');
    },
    cell: (r) => clockText(r.e.m),
    className: 'text-xs whitespace-nowrap text-muted-foreground tabular',
  },
  {
    get label(): string {
      return tx('test-bench', 'member.column.state');
    },
    cell: (r) => (
      <div className="flex flex-col items-start gap-1">
        <Presence m={r.e.m} />
        {r.e.phaseLabel !== undefined && (
          <span className="text-xs font-medium">
            <Arrowed text={r.e.phaseLabel} />
          </span>
        )}
      </div>
    ),
  },
  {
    get label(): string {
      return tx('test-bench', 'member.column.actions');
    },
    hidden: true,
    cell: ({ e: { m, actions }, busy, act }) => (
      <div className="flex justify-end gap-1">
        {actions.makeCoordinator !== undefined && (
          <Button
            type="button"
            size="icon"
            variant="ghost"
            className={iconButton}
            aria-label={tx('test-bench', 'member.makeCoordinator.label', { name: m.name })}
            title={tx('test-bench', 'member.makeCoordinator.label', { name: m.name })}
            disabled={busy}
            onClick={() => void act(actions.makeCoordinator)}
          >
            <CrownIcon />
          </Button>
        )}
        {actions.remove !== undefined && (
          <Button
            type="button"
            size="icon"
            variant="ghost"
            className={iconButton}
            aria-label={tx('test-bench', 'member.remove.label', { name: m.name })}
            title={tx('test-bench', 'member.remove.label', { name: m.name })}
            disabled={busy}
            onClick={() => void act(actions.remove)}
          >
            <UserMinusIcon />
          </Button>
        )}
      </div>
    ),
    className: 'text-right',
  },
];

/** You stand out among the rows. */
const meRow = (r: MemberRow): { className?: string } =>
  r.e.me ? { className: 'bg-primary-subtle/40 hover:bg-primary-subtle/40' } : {};

/** A device as stacked lines, when there’s no room for the table. */
function memberCard({ e, editing, setEditing, busy, error, act }: MemberRow): ReactElement {
  const { m, actions } = e;
  return (
    <div className="flex flex-col gap-2 px-5 py-3">
      <NameBlock e={e} editing={editing} setEditing={setEditing} marks={false} ip={false} />
      <div className="flex flex-wrap items-center gap-1.5 pl-6.5">
        <Presence m={m} />
        <Marks e={e} />
      </div>
      <div className="flex flex-col gap-1 pl-6.5 text-xs">
        <LinkLine link={m.link} />
        <span className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-muted-foreground">
          <span className="font-mono">{m.ip}</span>
          <span className="tabular">
            <T ns="test-bench" k="memberCard.clock" values={{ value: clockText(m) }} />
          </span>
        </span>
        {e.phaseLabel !== undefined && (
          <span className="font-medium">
            <Arrowed text={e.phaseLabel} />
          </span>
        )}
      </div>
      {(actions.makeCoordinator !== undefined || actions.remove !== undefined) && (
        <div className="flex flex-wrap gap-2 pl-6.5">
          {actions.makeCoordinator !== undefined && (
            <Button type="button" size="sm" variant="outline" disabled={busy} onClick={() => void act(actions.makeCoordinator)}>
              <CrownIcon /> {tx('test-bench', 'member.makeCoordinator.button')}
            </Button>
          )}
          {actions.remove !== undefined && (
            <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => void act(actions.remove)}>
              <UserMinusIcon /> {tx('test-bench', 'member.remove.button')}
            </Button>
          )}
        </div>
      )}
      {error !== undefined && <p className="pl-6.5 text-xs text-destructive">{error}</p>}
    </div>
  );
}

/** The bench's devices: name, browser, how it's connected, its address, clock and state. A table when there's room, stacked rows when not. */
export function MemberList({ entries }: { entries: readonly MemberEntry[] }): ReactElement {
  const rows = useRows(entries);
  return (
    <DataTable
      label={tx('test-bench', 'bench.devices.title')}
      columns={memberColumns}
      rows={rows}
      rowKey={(r) => r.e.m.id}
      empty={tx('test-bench', 'bench.devices.none')}
      framed={false}
      rowProps={meRow}
      card={memberCard}
      className="border-t"
    />
  );
}
