// One ordered list per fw4 chain, with the same rows on a phone. Search
// reveals standard rules without changing the saved folding preference.
// Reordering is only available with the full chain in view.
import { useNavigate } from '@tanstack/react-router';
import {
  ArrowDownIcon,
  ArrowUpIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  GripVerticalIcon,
  LayersIcon,
  PlusIcon,
} from 'lucide-react';
import { type ComponentProps, type ReactElement, useCallback, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Switch } from '@/components/ui/switch';
import { tx } from '@/i18n/core';
import type { Section } from '@/lib/api/uci';
import { easing, motionMs } from '@/lib/motion';
import { addressLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import { type DevctlRow, devctlRows } from '../device-control/model';
import type { Counters, FirewallData } from './api';
import { type Actions, hitsText } from './forms';
import {
  builtInRule,
  enabledChange,
  type FirewallConfig,
  isInternetZone,
  managerOf,
  moveTo,
  portsText,
  type Rule,
  scheduleText,
  verdictLabel,
  zoneTitle,
} from './model';
import { foldOpenWrt, type Inbound, inboundPath, moveTarget, namesText, ruleOrigin, type RuleRow } from './summary';
import { OffBadge, OnSwitch, OriginMark, Verdict, ZoneIcon } from './table-parts';

export type RuleMode = 'all' | 'reorder' | Inbound;

interface Chain {
  /** Stable across translations and duplicate display names. */
  key: string;
  from: string;
  to: string;
  /** The initial path when adding a rule here. An empty string is the router. */
  src: string;
  dest: string;
  rules: Rule[];
}

function zoneName(name: string, cfg: FirewallConfig): string {
  if (name === '*') return tx('firewall', 'rules.chain.anyZone');
  const title = zoneTitle(name, cfg);
  // VLANs and tunnels can have identical display names.
  return title === name || name === 'lan' || name === 'wan' ? title : `${title} (${name})`;
}

// (a zone's name has no spaces, so "any zone" is never one)
const keyName = (name: string): string => (name === '*' ? 'any zone' : name);

function chainOf(r: Rule, cfg: FirewallConfig): Omit<Chain, 'rules'> {
  if (r.src === undefined)
    return {
      key: r.dest === undefined ? 'the router out' : `the router to ${keyName(r.dest)}`,
      from: tx('firewall', 'rules.chain.router'),
      to: r.dest === undefined ? tx('firewall', 'rules.chain.anywhere') : zoneName(r.dest, cfg),
      src: '',
      dest: r.dest ?? '',
    };
  if (r.dest === undefined)
    return {
      key: `${keyName(r.src)} to the router`,
      from: zoneName(r.src, cfg),
      to: tx('firewall', 'rules.chain.router'),
      src: r.src,
      dest: '',
    };
  return {
    key: `${keyName(r.src)} forwarded`,
    from: zoneName(r.src, cfg),
    to: tx('firewall', 'rules.chain.forwarded'),
    src: r.src,
    dest: r.dest,
  };
}

/** Rules grouped by chain, in the order each chain first appears. */
function chains(rules: readonly Rule[], cfg: FirewallConfig): Chain[] {
  const byKey = new Map<string, Chain>();
  for (const r of rules) {
    const c = chainOf(r, cfg);
    const chain = byKey.get(c.key) ?? { ...c, rules: [] };
    chain.rules.push(r);
    byKey.set(c.key, chain);
  }
  return [...byKey.values()];
}

function protoText(r: Rule): string {
  if (r.proto.includes('all'))
    return r.family === 'any'
      ? tx('firewall', 'rules.any')
      : tx('firewall', 'rulesTable.any', { value: r.family === 'ipv4' ? 'v4' : 'v6' });
  const icmp6 = r.family === 'ipv6' && r.proto.length === 1 && r.proto[0] === 'icmp';
  const p = icmp6 ? 'icmpv6' : r.proto.join('/');
  return r.family === 'any' || icmp6 ? p : `${p} · ${r.family === 'ipv4' ? 'v4' : 'v6'}`;
}

function matchText(r: Rule): string {
  const parts: string[] = [protoText(r)];
  if (r.destPort.length > 0) parts.push(r.destPort.join(' '));
  if (r.srcPort.length > 0) parts.push(tx('firewall', 'rules.match.fromPorts', { ports: portsText(r.srcPort) }));
  if (r.icmpTypes.length > 0)
    parts.push(
      r.icmpTypes.length <= 2 ? r.icmpTypes.join(' ') : tx('firewall', 'rules.match.icmpTypes', { count: r.icmpTypes.length }),
    );
  if (r.limit !== undefined) parts.push(`≤${r.limit.replace(/\/(sec|second)$/, '/s').replace(/\/(minute|min)$/, '/min')}`);
  const when = scheduleText(r.schedule);
  if (when !== undefined) parts.push(when);
  return parts.join(' · ');
}

/** What an OpenWrt rule is for, or which page made it (Device control's: who it's for and when, in words). */
function why(r: Rule, dc: DevctlRow | undefined): string | undefined {
  if (dc !== undefined) return dc.text;
  const managed = managerOf(r.section);
  if (managed !== undefined) return tx('firewall', 'rulesTable.madeByThePage', { title: managed.title });
  return builtInRule(r)?.description();
}

const SHOW_KEY = 'milkflint.firewall.show-openwrt-rules';

/** "Show OpenWrt's rules", remembered in this browser (off when storage isn't there). */
function useShowOpenWrt(): [boolean, (v: boolean) => void] {
  const [show, setShow] = useState(() => {
    try {
      return window.localStorage.getItem(SHOW_KEY) === '1';
    } catch {
      return false;
    }
  });
  const set = useCallback((v: boolean): void => {
    setShow(v);
    try {
      window.localStorage.setItem(SHOW_KEY, v ? '1' : '0');
    } catch {
      // private window or storage blocked: it holds for this visit only
    }
  }, []);
  return [show, set];
}

/** The chain already gives the source zone. Keep specific devices and the
 * actual destination in the row, including the address behind a device name. */
function trafficText(r: Rule, data: FirewallData): string {
  const devices = (values: readonly string[], names: ReadonlyMap<string, string>): string => {
    const [first] = values;
    if (first === undefined) return '';
    const name = names.get(first);
    const value = name === undefined ? first : `${name} (${first})`;
    return values.length > 1 ? `${value} +${String(values.length - 1)}` : value;
  };
  const from = [devices(r.srcMac, data.names.byMac), devices(r.srcIp, data.names.byIp)].filter(Boolean).join(' · ');
  const to =
    r.dest !== undefined
      ? zoneName(r.dest, data.cfg)
      : r.src === undefined
        ? tx('firewall', 'rules.chain.anywhere')
        : tx('firewall', 'rules.chain.router');
  const end = [to, devices(r.destIp, data.names.byIp)].filter(Boolean).join(' · ');
  return from === '' ? end : `${from} → ${end}`;
}

function matches(r: Rule, chain: Chain, data: FirewallData, dc: DevctlRow | undefined, words: string[]): boolean {
  const text = [
    r.name,
    r.label,
    r.section,
    r.src,
    r.dest,
    chain.from,
    chain.to,
    r.target,
    verdictLabel(r.target),
    r.family,
    ...r.srcMac,
    ...r.srcIp,
    ...r.destIp,
    ...r.icmpTypes,
    ...r.proto,
    ...r.srcPort,
    ...r.destPort,
    ...r.srcMac.map((m) => data.names.byMac.get(m)),
    ...[...r.srcIp, ...r.destIp].map((ip) => data.names.byIp.get(ip)),
    r.dest === undefined ? undefined : zoneName(r.dest, data.cfg),
    matchText(r),
    why(r, dc),
    managerOf(r.section)?.title,
    ruleOrigin(r) === 'openwrt' ? 'OpenWrt' : undefined,
    r.enabled ? tx('firewall', 'rules.column.on') : tx('firewall', 'table.off'),
  ]
    .join(' ')
    .toLowerCase();
  return words.every((word) => text.includes(word));
}

function Folded({ rules, onShow }: { rules: readonly Rule[]; onShow: () => void }): ReactElement {
  const off = rules.filter((r) => !r.enabled).length;
  return (
    <button
      type="button"
      className="flex w-full cursor-pointer items-center gap-3 rounded-xl px-4 py-3.5 text-left hover:bg-accent"
      onClick={onShow}
    >
      <LayersIcon className="size-5 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 text-sm wrap-anywhere">
        <span className="font-medium">
          {tx('firewall', 'rulesTable.countPluralOneOtherFromOpenWrt', { count: rules.length })}
        </span>
        {off > 0 && <span className="text-muted-foreground"> {tx('firewall', 'rulesTable.off', { off })}</span>}
        <span className="mt-0.5 block text-xs text-muted-foreground">{namesText(rules, 3)}</span>
      </span>
      <span className="inline-flex shrink-0 items-center gap-1 text-xs font-medium link">
        <span className="sr-only @md:not-sr-only">{tx('firewall', 'rules.folded.show')}</span>
        <ChevronDownIcon className="size-4" />
      </span>
    </button>
  );
}

// UCI reallocates anonymous section IDs by position when it commits. Key
// those rows by their options so focus and motion follow the actual rule.
// Names alone can be missing or repeated. Writes always use the live ID.
function anonymousKeys(sections: readonly Section[]): Map<string, string> {
  const keys = new Map<string, string>();
  const counts = new Map<string, number>();
  for (const section of sections) {
    if (section['.type'] !== 'rule' || section['.anonymous'] !== true) continue;
    const options = JSON.stringify(Object.entries(section).filter(([key]) => !key.startsWith('.')));
    const n = counts.get(options) ?? 0;
    counts.set(options, n + 1);
    keys.set(section['.name'], `${options}:${n}`);
  }
  return keys;
}

interface ListContext {
  data: FirewallData;
  counters: Counters | undefined;
  actions: Actions;
  dc: ReadonlyMap<string, DevctlRow>;
  keys: ReadonlyMap<string, string>;
  reordering: boolean;
  show: boolean;
  showAll: () => void;
}

// Measure only when a move is requested. Offsets relative to the chain
// ignore scrolling and the apply banner. Wait for the router's new order
// before sliding either row, so a rejected change never looks successful.
function useRuleMove(rules: readonly Rule[], { data, actions, reordering }: ListContext) {
  const order = data.cfg.order;
  const list = useRef<HTMLOListElement>(null);
  const pending = useRef<
    { rules: readonly Rule[]; positions: { row: HTMLLIElement; top: number; lifted: boolean }[] } | undefined
  >(undefined);
  const refocus = useRef<HTMLButtonElement | null>(null);

  const move = (from: string, to: string): void => {
    if (!reordering || actions.applying || from === to || !order.includes(from) || !order.includes(to)) return;
    const active = document.activeElement;
    if (active instanceof HTMLButtonElement && list.current?.contains(active) === true) refocus.current = active;
    const positions = Array.from(list.current?.querySelectorAll<HTMLLIElement>(':scope > li') ?? [], (row) => ({
      row,
      top: row.offsetTop,
      lifted: row.dataset['section'] === from,
    }));
    pending.current = { rules, positions };
    actions.apply([moveTo(order, from, to)]);
  };

  useLayoutEffect(() => {
    // Disabling the controls while saving drops focus. Let a keyboard user
    // move again after a save or a rollback without stealing focus back.
    if (!actions.applying && refocus.current !== null) {
      const button = refocus.current;
      refocus.current = null;
      if (reordering && button.isConnected && document.activeElement === document.body) {
        const next = button.disabled
          ? Array.from(button.parentElement?.querySelectorAll<HTMLButtonElement>('button:enabled') ?? []).find(
              (b) => b.offsetWidth > 0,
            )
          : button;
        next?.focus();
      }
    }
    const before = pending.current;
    if (before === undefined || (actions.applying && before.rules === rules)) return;
    pending.current = undefined;
    if (!reordering || before.rules === rules) return;
    const duration = motionMs('slow');
    if (duration === 0) return;
    const timing = { duration, easing: easing() };
    for (const { row, top, lifted } of before.positions) {
      if (!row.isConnected) continue;
      const dy = top - row.offsetTop;
      if (dy === 0) continue;
      row.animate(
        [
          {
            transform: `translateY(${dy}px)`,
            backgroundColor: lifted ? 'var(--primary-subtle)' : 'var(--card)',
            zIndex: lifted ? 1 : 0,
          },
          { transform: 'none', backgroundColor: 'var(--card)', zIndex: lifted ? 1 : 0 },
        ],
        timing,
      );
    }
  }, [rules, reordering, actions.applying]);
  return { list, move };
}

function ChainList({ chain, ctx }: { chain: Chain & { visible: Rule[] }; ctx: ListContext }): ReactElement {
  const id = useId();
  const navigate = useNavigate();
  const { actions, dc, reordering, show } = ctx;
  const { list, move } = useRuleMove(chain.rules, ctx);
  const rows = foldOpenWrt(chain.visible, show);
  const dragging = useRef<string | undefined>(undefined);
  const [over, setOver] = useState<string>();
  const number = new Map(chain.rules.map((r, i) => [r.section, i + 1]));
  // Only the grip starts a drag. The source belongs to this chain, never to
  // another chain or to the text of an external drop.
  const endDrag = (): void => {
    dragging.current = undefined;
    setOver(undefined);
  };
  const dropProps = (r: Rule): ComponentProps<'li'> => ({
    onDragOver: (event) => {
      if (!reordering || actions.applying || dragging.current === undefined || dragging.current === r.section) return;
      event.preventDefault();
      setOver(r.section);
    },
    onDrop: (event) => {
      event.preventDefault();
      const from = dragging.current;
      endDrag();
      if (!reordering || actions.applying || from === undefined || from === r.section || !number.has(from)) return;
      move(from, r.section);
    },
  });

  const add = `${tx('firewall', 'rules.add')} · ${chain.from} → ${chain.to}`;
  return (
    <div className="grid min-w-0 items-start gap-2 @3xl:grid-cols-[minmax(10rem,20%)_minmax(0,1fr)] @3xl:gap-4">
      <div className="group flex min-w-0 items-center gap-2 @3xl:items-start @3xl:pt-4">
        <span className="@3xl:mt-0.5">
          <ZoneIcon name={chain.src} />
        </span>
        <h3
          id={id}
          className="flex min-w-0 flex-wrap items-baseline gap-x-2 gap-y-0.5 text-sm font-semibold wrap-anywhere @3xl:flex-col"
        >
          <span>{chain.from}</span>
          <span className="text-xs font-normal text-muted-foreground">{chain.to}</span>
        </h3>
        {!reordering && (
          <Button
            variant="ghost"
            size="icon"
            className="ml-auto size-8 text-muted-foreground @3xl:-mt-1.5"
            aria-label={add}
            title={add}
            disabled={actions.applying}
            onClick={() => {
              actions.editRule(undefined, {
                name: '',
                target: 'ACCEPT',
                src: chain.src,
                dest: chain.visible[0]?.dest ?? chain.dest,
                proto: 'tcp udp',
                ports: '',
              });
            }}
          >
            <PlusIcon />
          </Button>
        )}
      </div>
      <ol ref={list} aria-labelledby={id} className="relative min-w-0 rounded-xl border bg-card text-card-foreground shadow-xs">
        {rows.map((row) => {
          if (row.kind === 'openwrt') {
            const first = row.rules[0]?.section ?? '';
            return (
              <li key={`fold-${ctx.keys.get(first) ?? first}`} className="relative border-t first:border-t-0">
                <Folded rules={row.rules} onShow={ctx.showAll} />
              </li>
            );
          }
          const r = row.rule;
          const who = dc.get(r.section);
          const open = (): void => {
            if (who !== undefined && !who.byHand) void navigate(addressLink(who.href));
            else actions.editRule(r);
          };
          const label = r.name ?? r.label;
          const edit =
            who !== undefined && !who.byHand
              ? tx('firewall', 'rulesTable.editOnDeviceControl', { value: label })
              : tx('firewall', 'nat.edit', { value: label });
          return (
            <li
              key={ctx.keys.get(r.section) ?? r.section}
              data-section={r.section}
              value={number.get(r.section)}
              {...dropProps(r)}
              className={cn(
                'relative flex min-w-0 items-center gap-2 pr-2 pl-3 first:rounded-t-xl last:rounded-b-xl hover:bg-accent/50 @lg:gap-3 @lg:pr-3 @lg:pl-4',
                'before:absolute before:inset-x-3 before:top-0 before:left-12 before:border-t before:border-border first:before:hidden @lg:before:left-14',
                over === r.section && 'bg-primary-subtle outline -outline-offset-1 outline-primary',
              )}
            >
              <span
                aria-hidden
                className="relative flex w-6 shrink-0 items-center justify-center self-stretch before:absolute before:inset-y-0 before:w-px before:bg-rule in-[li:first-child]:before:top-1/2 in-[li:last-child]:before:bottom-1/2"
              >
                <span className="relative flex size-6 items-center justify-center rounded-full border bg-card text-xs text-muted-foreground tabular">
                  {number.get(r.section)}
                </span>
              </span>
              <RuleDetails r={r} ctx={ctx} edit={edit} onOpen={open} />
              {reordering ? (
                <MoveControls
                  r={r}
                  rows={rows}
                  actions={actions}
                  onMove={move}
                  onDrag={() => {
                    dragging.current = r.section;
                  }}
                  onEnd={endDrag}
                />
              ) : (
                <span className="flex shrink-0 items-center gap-2 pr-1 @lg:gap-4 [&_button]:relative [&_button]:z-10">
                  <OnSwitch
                    on={r.enabled}
                    name={label}
                    disabled={actions.applying}
                    onToggle={() => {
                      actions.apply([enabledChange(r.section, !r.enabled)]);
                    }}
                  />
                  <ChevronRightIcon aria-hidden className="size-4 text-muted-foreground" />
                </span>
              )}
            </li>
          );
        })}
      </ol>
    </div>
  );
}

function RuleDetails({ r, ctx, edit, onOpen }: { r: Rule; ctx: ListContext; edit: string; onOpen: () => void }): ReactElement {
  const dc = ctx.dc.get(r.section);
  const origin = ruleOrigin(r);
  const managed = managerOf(r.section);
  const description = why(r, dc);
  const hits = ctx.counters?.rules.get(r.label);
  return (
    <div className="flex min-w-0 flex-1 flex-col gap-x-3 gap-y-1 py-3.5 @lg:flex-row @lg:items-center">
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-sm [&_a]:relative [&_a]:z-10">
          <Verdict target={r.target} off={!r.enabled} />
          <button
            type="button"
            aria-label={edit}
            disabled={ctx.actions.applying}
            onClick={onOpen}
            className={cn(
              'min-w-0 cursor-pointer text-left font-medium wrap-anywhere disabled:cursor-wait',
              !ctx.reordering && 'after:absolute after:inset-0',
              !r.enabled && 'text-muted-foreground',
            )}
          >
            {r.name ?? r.label}
          </button>
          {origin === 'openwrt' && <OriginMark origin="openwrt" />}
          {managed !== undefined && <OriginMark origin={managed} {...(dc === undefined ? {} : { to: dc.href })} />}
          {!r.enabled && <OffBadge />}
        </div>
        <div className="text-xs wrap-anywhere text-muted-foreground tabular">
          {trafficText(r, ctx.data)} · {matchText(r)}
        </div>
        {description !== undefined && (origin !== 'page' || dc !== undefined) && (
          <span className="text-xs wrap-anywhere text-muted-foreground">{description}</span>
        )}
      </div>
      <span
        className={cn('text-xs text-muted-foreground tabular @lg:text-right', hits === undefined && 'hidden @lg:inline')}
        title={hits === undefined ? undefined : tx('firewall', 'rulesTable.packetsSinceStart', { count: hits })}
      >
        {hits === undefined ? (
          <>
            <span className="sr-only">{tx('firewall', 'rules.column.hits')}</span>–
          </>
        ) : (
          tx('firewall', 'rulesTable.matches', { count: hits, total: hitsText(hits) })
        )}
      </span>
    </div>
  );
}

function MoveControls({
  r,
  rows,
  actions,
  onMove,
  onDrag,
  onEnd,
}: {
  r: Rule;
  rows: readonly RuleRow[];
  actions: Actions;
  onMove: (from: string, to: string) => void;
  onDrag: () => void;
  onEnd: () => void;
}): ReactElement {
  const title = r.name ?? r.label;
  const move = (dir: 'up' | 'down'): void => {
    const to = moveTarget(rows, r.section, dir);
    if (to !== undefined) onMove(r.section, to);
  };
  const arrow = (dir: 'up' | 'down', Icon: typeof ArrowUpIcon): ReactElement => (
    <Button
      variant="ghost"
      size="icon"
      aria-label={tx('firewall', 'rulesTable.moveUpOrDown', { title, dir })}
      disabled={actions.applying || moveTarget(rows, r.section, dir) === undefined}
      onClick={() => {
        move(dir);
      }}
    >
      <Icon />
    </Button>
  );
  const canDrag = !actions.applying && rows.length > 1;
  return (
    <span className="flex flex-col items-center py-1 @md:flex-row">
      <button
        type="button"
        className="hidden size-9 cursor-grab items-center justify-center rounded-lg text-muted-foreground hover:bg-accent active:cursor-grabbing disabled:cursor-not-allowed @md:flex"
        aria-label={tx('firewall', 'rulesTable.moveDragOrUseTheUpAnd', { value: title })}
        title={tx('firewall', 'rules.grip.title')}
        disabled={!canDrag}
        draggable={canDrag}
        onDragStart={(event) => {
          event.dataTransfer.effectAllowed = 'move';
          event.dataTransfer.setData('text/plain', r.section);
          onDrag();
        }}
        onDragEnd={onEnd}
        onKeyDown={(event) => {
          if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
          event.preventDefault();
          move(event.key === 'ArrowUp' ? 'up' : 'down');
        }}
      >
        <GripVerticalIcon className="size-4" />
      </button>
      {arrow('up', ArrowUpIcon)}
      {arrow('down', ArrowDownIcon)}
    </span>
  );
}

export function RulesTable({
  data,
  counters,
  actions,
  mode = 'all',
  search = '',
}: {
  data: FirewallData;
  counters: Counters | undefined;
  actions: Actions;
  mode?: RuleMode;
  search?: string;
}): ReactElement {
  const id = useId();
  const normal = useShowOpenWrt();
  // Reveal every possible move on entry without changing the normal list.
  const moving = useState(true);
  const dc = useMemo(() => devctlRows(data.cfg, data.sections, data.milkflint, (mac) => data.names.byMac.get(mac)), [data]);
  const keys = useMemo(() => anonymousKeys(data.sections), [data.sections]);
  const term = search.toLowerCase().trim();
  const reviewing = mode === 'router' || mode === 'devices';
  const filtered = term !== '' || reviewing;
  const reordering = mode === 'reorder' && !filtered;
  const [show, setShow] = reordering ? moving : normal;
  const groups = useMemo(() => {
    const words = term === '' ? [] : term.split(/\s+/);
    const internet = new Set(data.cfg.zones.filter(isInternetZone).map((z) => z.name));
    return chains(data.cfg.rules, data.cfg).flatMap((chain) => {
      const visible = filtered
        ? chain.rules.filter(
            (r) =>
              (!reviewing || inboundPath(r, internet) === mode) &&
              (words.length === 0 || matches(r, chain, data, dc.get(r.section), words)),
          )
        : chain.rules;
      return visible.length === 0 ? [] : [{ ...chain, visible }];
    });
  }, [data, term, dc, reviewing, mode, filtered]);
  const ctx: ListContext = {
    data,
    counters,
    actions,
    dc,
    keys,
    reordering,
    show: filtered || show,
    showAll: () => {
      setShow(true);
    },
  };
  const hasStandard = data.cfg.rules.some((r) => ruleOrigin(r) === 'openwrt');
  return (
    <section className="@container flex min-w-0 flex-col gap-4" aria-label={tx('firewall', 'rulesTable.trafficRules')}>
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 text-xs text-muted-foreground">
        {filtered ? (
          <span role="status">
            {reviewing && (
              <>
                {tx('firewall', 'zone.title.wan')} →{' '}
                {tx('firewall', mode === 'devices' ? 'answer.devices.title' : 'rules.chain.router')} ·{' '}
              </>
            )}
            {tx('firewall', 'rules.chain.size', { count: groups.reduce((n, g) => n + g.visible.length, 0) })}
            {term !== '' && <> · {tx('firewall', 'rules.clearToReorder')}</>}
          </span>
        ) : reordering ? (
          <span role="status" className="font-medium text-foreground">
            {tx('firewall', 'rules.autosave')}
          </span>
        ) : (
          <span>{tx('firewall', 'answer.rules.order')}</span>
        )}
        {hasStandard && !filtered && (
          <span className="inline-flex items-center gap-2">
            <Switch id={id} checked={show} onCheckedChange={setShow} />
            <label htmlFor={id}>{tx('firewall', 'rules.showOpenWrt')}</label>
          </span>
        )}
      </div>
      {groups.map((chain) => (
        <ChainList key={chain.key} chain={chain} ctx={ctx} />
      ))}
      {groups.length === 0 && (
        <p className="rounded-xl border border-dashed p-5 text-center text-sm text-muted-foreground">
          {filtered ? tx('firewall', 'rules.noMatches') : tx('firewall', 'rules-table.empty')}
        </p>
      )}
    </section>
  );
}
