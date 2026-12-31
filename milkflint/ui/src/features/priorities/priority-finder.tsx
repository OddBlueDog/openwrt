import { formatLocale } from '@/i18n/intl';
import { priorityLabel } from './priority-labels';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { focusManager, useQueryClient } from '@tanstack/react-query';
import { ArrowLeftIcon, ChevronRightIcon, CircleCheckIcon, InfoIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react';
import { memo, type ReactElement, useEffect, useMemo, useRef, useState } from 'react';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { formatBytes } from '@/lib/format';
import { isMac } from '@/lib/schemas';
import { errorMessage } from '@/lib/utils';
import { connSearchText, matchesWords, protocolText, searchTerms, searchWords } from '../lan/connections';
import type { Conn, Connections } from '../lan/connections-api';
import { type ConnectionsArgs, readPrioritySnapshot, usePriorityCooldown } from '../lan/queries';
import type { PriorityEntry } from '../priority-entry';
import type { PriorityData, PriorityForm } from './model';
import {
  type Apart,
  type ServiceGroup,
  type Snapshot,
  type Source,
  byAddress,
  comparable,
  indexDevices,
  presetIndex,
  projectSnapshot,
  proposal,
  serviceGroups,
  setApart,
  sourceLabel,
  sourceOf,
  sourcesIn,
  stillIts,
} from './priority-candidates';
import { type PriorityDevice, deviceKey } from './priority-devices';
import { routeSkip } from './priority-context';
import { connectionProblem, usableOwner } from './priority-eligibility';
import { coveringRule } from './priority-reasons';
import type { AppPreset, PriorityRule } from './priority-presets';
import { descriptionFor, type Entry, initialMenu } from './preset-catalogue';
import { PresetMenu, Accuracy } from './preset-menu';
import { RuleReview, type Review } from './priority-rule-review';

type Initial = { data: Connections; at: number } | { error: string };
export type FinderStart =
  Exclude<PriorityEntry, { kind: 'wifi' }> | { kind: 'find'; initial?: Promise<Initial>; guide?: Entry | undefined };
interface FinderProps {
  start: FinderStart;
  releaseInitial: () => void;
  data: PriorityData;
  values: PriorityForm;
  devices: PriorityDevice[];
  loading: boolean;
  saving: boolean;
  close: () => void;
  add: (rules: PriorityRule[], position?: number) => void;
  manual: (device: string) => void;
  earlier: (index: number) => void;
}

function SourceLine({ source }: { source: Source }): ReactElement {
  return (
    <div className="grid gap-1">
      <h3 className="font-semibold">{sourceLabel(source)}</h3>
      <p className="font-mono text-xs text-muted-foreground">{[...new Set([...source.ips, source.key])].join(' · ')}</p>
      {source.n !== undefined && (
        <p className="text-xs tabular">
          <T
            ns="priorities"
            k="priorityFinder.trackedSentReceived"
            values={{ n: source.n, value: formatBytes(source.sent ?? 0), value2: formatBytes(source.received ?? 0) }}
          />
        </p>
      )}
    </div>
  );
}

function Group({
  id,
  group,
  problem,
  source,
  clues,
  covered,
  create,
  preset,
  view,
}: {
  id: string;
  group: ServiceGroup;
  problem: string | undefined;
  source: Source;
  clues: ReturnType<ReturnType<typeof presetIndex>>;
  /** the saved rule that already takes this traffic */
  covered: ReturnType<typeof coveringRule>;
  create: (c: Conn) => void;
  preset: (item: AppPreset) => void;
  view: (index: number) => void;
}): ReactElement {
  const c = group.sample;
  const name = c.l4.toUpperCase() + ' · ' + String(c.rport ?? '—') + ' · ' + c.remote;
  return (
    <li className="grid min-w-0 gap-2 py-4">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="grid min-w-0 flex-1 basis-52 gap-1">
          {group.change !== undefined && (
            <strong className="text-xs text-primary">
              {group.change === 'More data seen'
                ? tx('priorities', 'priorityCandidates.moreDataSeen')
                : tx('priorities', 'priorityCandidates.firstSeenInThisSnapshot')}
            </strong>
          )}
          <h4 className="font-semibold">{name}</h4>
          <p className="text-xs text-muted-foreground tabular">
            <T
              ns="priorities"
              k="priorityFinder.sentReceived"
              values={{
                value: c.l3 === 'ipv4' ? 'IPv4' : 'IPv6',
                value2: formatBytes(group.sent),
                value3: formatBytes(group.received),
              }}
            />
          </p>
          {covered !== undefined && (
            <p className="flex flex-wrap items-center gap-x-1.5 text-xs">
              <CircleCheckIcon aria-hidden className="size-3.5 shrink-0 text-success" />
              <span>
                {tx('priorities', 'priorityFinder.rule')}
                {covered.index + 1}
                {(covered.rule.name ?? '').trim() !== '' ? ' · ' + (covered.rule.name ?? '').trim() : ''}{' '}
                {tx('priorities', 'priorityFinder.alreadySetsThisTo')}{' '}
                <strong className="font-medium">{priorityLabel(covered.rule.priority)}</strong>.
              </span>
              <Button
                type="button"
                variant="link"
                className="min-h-8 text-xs"
                onClick={() => {
                  view(covered.index);
                }}
              >
                {tx('priorities', 'priorityFinder.viewRule')}
                {covered.index + 1}
              </Button>
            </p>
          )}
          {c.rport === 443 && problem === undefined && (
            <p className="text-xs">
              <T
                ns="priorities"
                k="priorityFinder.sharedPortOftenTheAppCantBe"
                values={{ value: c.l4 === 'udp' ? 'QUIC' : tx('priorities', 'priorityFinder.encryptedWebTraffic') }}
              />
            </p>
          )}
          {clues.length > 1 && (
            <p className="text-xs">{tx('priorities', 'priorityFinder.severalPresetsShareThisPortCheckThe')}</p>
          )}
          {clues.slice(0, 3).map(({ preset: item, reason }) => (
            <div key={(descriptionFor(item) ? 'built-in-' : 'personal-') + item.name} className="text-xs">
              <p>
                {descriptionFor(item)?.name ?? item.name}
                {descriptionFor(item) ? '' : tx('priorities', 'priorityFinder.personal')} ·{' '}
                {reason === 'Remote port only'
                  ? tx('priorities', 'priorityFinder.remotePortOnly')
                  : tx('priorities', 'priorityFinder.matchesService')}
                .{clues.length === 1 && tx('priorities', 'priorityFinder.otherAppsCanUseTheSamePorts')}
              </p>
              {reason !== 'Remote port only' && (
                <Button
                  type="button"
                  variant="link"
                  className="min-h-8 max-w-full text-left text-xs whitespace-normal"
                  onClick={() => {
                    preset(item);
                  }}
                >
                  <T ns="priorities" k="priorityFinder.reviewPreset" values={{ name: descriptionFor(item)?.name ?? item.name }} />
                </Button>
              )}
            </div>
          ))}
        </div>
        {problem !== undefined ? (
          <details className="text-xs">
            <summary className="cursor-pointer py-2 font-medium">{tx('priorities', 'priorityFinder.whyUnavailable')}</summary>
            {problem}
          </details>
        ) : (
          <Button
            type="button"
            variant="outline"
            className="min-h-11"
            id={id}
            aria-label={tx('priorities', 'priorityFinder.createRuleFor') + sourceLabel(source) + ' · ' + name}
            onClick={() => {
              create(c);
            }}
          >
            {tx('priorities', 'priorityFinder.createRule')}
          </Button>
        )}
      </div>
      <details className="text-xs">
        <summary className="cursor-pointer py-1 hover:text-primary">
          <T
            ns="priorities"
            k="priorityFinder.clientPortsAndStatus"
            values={{
              length: group.rows.length,
              value:
                group.rows.length === 1
                  ? tx('priorities', 'priorityActivity.connection')
                  : tx('priorities', 'priorityActivity.connections'),
            }}
          />
        </summary>
        {group.rows.map((row, i) => (
          <div key={i} className="grid gap-1 border-t py-2">
            <span>
              {protocolText(row)} · {row.owner} {tx('priorities', 'priorityFinder.clientPort')} {row.lport ?? '—'} ·{' '}
              {row.offloaded ? tx('priorities', 'priorityFinder.offloaded') : tx('priorities', 'priorityFinder.notOffloaded')}
            </span>
            <span>
              <T
                ns="priorities"
                k="priorityFinder.sentReceived2"
                values={{ value: formatBytes(row.out_bytes), value2: formatBytes(row.in_bytes) }}
              />
            </span>
            {group.rows.length > 1 && problem === undefined && (
              <Button
                variant="link"
                className="justify-self-start text-xs"
                type="button"
                onClick={() => {
                  create(row);
                }}
              >
                {tx('priorities', 'priorityFinder.reviewThisConnection')}
              </Button>
            )}
          </div>
        ))}
      </details>
    </li>
  );
}

/** Why no rule can go by the MAC of what's behind a repeater, and its addresses, one of which can be picked instead. */
function BehindRepeater({
  name,
  offered,
  chosen,
  fixed,
  use,
}: {
  name: string;
  offered: Apart[];
  chosen: string;
  /** those that stay the device's */
  fixed: string[];
  use: (address: Apart) => void;
}): ReactElement {
  const kept = offered.find((a) => fixed.includes(a.source.key))?.source.key;
  return (
    <Note tone="info" icon={<InfoIcon />} title={tx('priorities', 'priorityFinder.behind', { name })}>
      <div className="grid justify-items-start gap-2">
        <p>{tx('priorities', 'priorityFinder.behindWhy', { name })}</p>
        {offered.length === 0 ? (
          <p>{tx('priorities', 'priorityFinder.noConfirmedAddressesForThisDeviceCheck')}</p>
        ) : (
          <p>
            {tx('priorities', 'priorityFinder.behindAddress')}{' '}
            {kept === undefined
              ? tx('priorities', 'priorityFinder.behindReserve')
              : tx('priorities', 'priorityFinder.behindFixed', { ip: kept })}
          </p>
        )}
        {offered
          .filter((a) => a.source.key !== chosen)
          .map((a) => (
            <Button
              key={a.source.key}
              type="button"
              size="sm"
              variant="outline"
              onClick={() => {
                use(a);
              }}
            >
              {tx('priorities', 'priorityFinder.useAddress', { ip: a.source.key })}
            </Button>
          ))}
      </div>
    </Note>
  );
}

const stamp = (at: number) => new Date(at).toLocaleTimeString(formatLocale());
const limit = 20;
function More({ total, shown, more }: { total: number; shown: number; more: () => void }): ReactElement | null {
  return total > shown ? (
    <Button variant="outline" type="button" onClick={more}>
      <T ns="priorities" k="priorityFinder.showMoreOf" values={{ shown, total }} />
    </Button>
  ) : null;
}

const PriorityFinder = memo(function PriorityFinder({
  start,
  releaseInitial,
  data,
  values,
  devices,
  loading,
  saving,
  close,
  add,
  manual,
  earlier,
}: FinderProps): ReactElement {
  const client = useQueryClient();
  const cooldown = usePriorityCooldown();
  const { context } = data;
  const frames = useMemo(() => indexDevices(devices, context), [devices, context]);
  // what's behind a repeater, once picked by its address
  const [apart, takeApart] = useState<Apart>();
  const index = useMemo(() => setApart(frames, apart), [frames, apart]);
  const initial = start.kind === 'find' ? start.initial : undefined;
  const request = useRef(0);
  // a read asked for here is on its way (the first one comes with the sheet, and isn't counted)
  const reading = useRef(false);
  const [rawInitial, setRawInitial] = useState<{ data: Connections; at: number }>();
  const [snapshot, store] = useState<Snapshot>();
  const [baseline, keep] = useState<Snapshot>();
  const [comparing, compare] = useState(false);
  const [changed, filterChanged] = useState(false);
  const [error, fail] = useState('');
  const [pending, busy] = useState(!!initial);
  const [device, pick] = useState<Source>();
  const [presets, choosePreset] = useState(false);
  const [review, edit] = useState<Review>();
  const [arrived, arrive] = useState(false);
  const [query, search] = useState('');
  const [filter, filterRows] = useState('');
  const [shown, show] = useState(limit);
  const [other, showOther] = useState(false);
  const [menu, changeMenu] = useState(initialMenu);
  const [guide, setGuide] = useState<Entry | undefined>(start.kind === 'find' ? start.guide : undefined);
  const trail = useRef<{ step: string; id: string; shown: number }[]>([]);
  const [target, focus] = useState<string>();
  const body = useRef<HTMLDivElement>(null);
  const title = useRef<HTMLHeadingElement>(null);
  const [trigger] = useState(() => document.activeElement);
  const deferred = useRef(false);
  const shortcut = start.kind === 'device' || start.kind === 'connection';
  // Resolve the handed-off IP with the frame-aware evidence already read by
  // this tab. A display name from Connections is not a source identifier.
  if (!arrived && (!shortcut || !loading)) {
    arrive(true);
    if (start.kind === 'connection') {
      // by the repeater's MAC the rule would take everything behind it
      const { owner } = start.connection;
      const { mac, leasedTo } = index.names.get(deviceKey(owner)) ?? {};
      const alone =
        mac === undefined || leasedTo === undefined ? undefined : byAddress(owner, leasedTo.name, [mac, leasedTo.mac]);
      takeApart(alone);
      const source = alone?.source ?? sourceOf(owner, index);
      pick(source);
      edit({ source, proposed: proposal(start.connection, start.at, source) });
    } else if (start.kind === 'device') {
      const key = deviceKey(start.mac);
      // One behind a repeater waits for an address to be picked: its own MAC
      // is on none of its frames, whatever an older reading still says.
      const known = start.behind === undefined ? index.known.get(key) : undefined;
      // Use all frame-confirmed, usable addresses currently indexed for this MAC.
      const ips = known?.ips ?? [];
      pick({ key, label: known?.label ?? start.name ?? 'Unknown device', ips });
    }
  }
  // Wait for the initial device-name fetch before freezing snapshot identities
  // so multi-address IPv6 folding and later snapshot comparisons stay consistent.
  if (rawInitial && (!loading || devices.length > 0)) {
    setRawInitial(undefined);
    store(projectSnapshot(rawInitial.data, { rows: 100 }, rawInitial.at, index, context));
    busy(false);
  }

  useEffect(() => {
    let active = true;
    if (initial)
      void initial.then((result) => {
        if (!active) return;
        if ('error' in result) {
          fail(result.error);
          busy(false);
        } else if (focusManager.isFocused()) {
          setRawInitial(result);
        } else {
          busy(false);
        }
        releaseInitial();
      });
    return () => {
      active = false;
    };
  }, [initial, releaseInitial]);
  useEffect(() => {
    const cancel = () => {
      request.current++;
    };
    const stop = focusManager.subscribe((visible) => {
      if (!visible) {
        request.current++;
        setRawInitial(undefined);
        busy(false);
        releaseInitial();
        store(undefined);
        keep(undefined);
        compare(false);
        filterChanged(false);
      }
    });
    return () => {
      cancel();
      stop();
    };
  }, [releaseInitial]);

  const step = review ? 'review' : presets ? 'presets' : device ? 'connections' : 'devices';
  useEffect(() => {
    if (!arrived) return;
    if (body.current) body.current.scrollTop = 0;
    const destination =
      target === undefined || target === '' ? undefined : body.current?.querySelector<HTMLElement>('#' + CSS.escape(target));
    if (destination) destination.focus();
    else title.current?.focus();
  }, [step, target, arrived]);

  const list = useMemo(() => sourcesIn(snapshot, index), [snapshot, index]);
  const grouped = useMemo(() => (snapshot ? serviceGroups(snapshot, baseline) : []), [snapshot, baseline]);
  const clues = useMemo(() => presetIndex(values.presets), [values.presets]);
  const words = useMemo(() => searchWords(query), [query]);
  const choices = useMemo(
    () => list.filter((s) => matchesWords([sourceLabel(s), s.key, ...s.ips].join(' ').toLowerCase(), words)),
    [list, words],
  );
  const visibleDevices = useMemo(
    () => choices.filter((s) => (s.n ?? 0) > 0 || other || words.length > 0 || !snapshot),
    [choices, other, words, snapshot],
  );
  const matches = useMemo(() => {
    if (!device) return [];
    const terms = searchWords(filter);
    return grouped.filter(
      (group) =>
        device.ips.includes(deviceKey(group.sample.owner)) &&
        (!changed || group.change !== undefined) &&
        group.rows.some((row) => matchesWords(connSearchText(row, index.names.get(deviceKey(row.owner))), terms)),
    );
  }, [device, filter, grouped, changed, index]);
  const visibleMatches = useMemo(
    () =>
      matches.slice(0, shown).map((group) => {
        const problem = connectionProblem(group.sample, context);
        return {
          group,
          problem,
          clues: problem !== undefined ? [] : clues(group.sample),
          covered: problem !== undefined ? undefined : coveringRule(group.sample, values.rules, index, context),
        };
      }),
    [matches, shown, context, clues, values.rules, index],
  );
  const selected = device ? (list.find((s) => s.key === device.key) ?? device) : undefined;
  const selectedRows = useMemo(
    () => snapshot?.rows.filter((c) => device?.ips.includes(deviceKey(c.owner)) === true) ?? [],
    [snapshot, device],
  );
  const missing = (selected?.n ?? 0) - selectedRows.length;
  const scoped = !!snapshot?.args.addrs;
  const ownScope = scoped && snapshot.args.addrs?.some((ip) => device?.ips.includes(ip) === true) === true;
  const proposedConnection = review?.proposed?.connection;
  const reviewRows = useMemo(
    () => (scoped && !ownScope ? undefined : snapshot?.rows) ?? (proposedConnection ? [proposedConnection] : []),
    [scoped, ownScope, snapshot, proposedConnection],
  );
  const moved = device?.ips.some((ip) => sourceOf(ip, index).key !== device.key) === true;
  const skipped =
    device?.ips.some((ip) => routeSkip(ip, isMac(device.key) ? device.key : index.names.get(ip)?.mac, context) === 'skipped') ===
    true;
  const canRead = !pending && cooldown === 0;
  const canCompare = snapshot !== undefined && comparable(baseline, snapshot);
  const progress = () => {
    show((n) => n + limit);
  };
  const scopedArgs = (text = ''): ConnectionsArgs => {
    const args: ConnectionsArgs = { rows: 200, addrs: device?.ips.slice(0, 64) ?? [] };
    if (text.trim() !== '') args.search = searchTerms(searchWords(text), snapshot?.devices ?? [], index.names);
    return args;
  };
  const read = async (args: ConnectionsArgs, comparing = false) => {
    if (!canRead || !focusManager.isFocused() || args.addrs?.length === 0) return;
    const id = ++request.current;
    reading.current = true;
    fail('');
    busy(true);
    try {
      const reply = await readPrioritySnapshot(client, args);
      if (id !== request.current || !focusManager.isFocused()) return;
      const next = projectSnapshot(reply, args, Date.now(), index, context);
      const before = comparing ? snapshot : undefined;
      keep(before);
      store(next);
      compare(false);
      filterChanged(false);
      show(limit);
      if (!comparing) filterRows('');
    } catch (error) {
      if (id === request.current) fail(errorMessage(error));
    } finally {
      if (id === request.current) {
        reading.current = false;
        busy(false);
      }
    }
  };
  const back = () => {
    const previous = trail.current.pop();
    edit(undefined);
    choosePreset(previous?.step === 'presets');
    if (previous?.step === 'devices') {
      // A scoped read may still finish after Back. Its response must never
      // replace the next device's displayed sample, whichever way the sheet
      // was opened. The sheet's own first read is still awaited.
      request.current++;
      if (reading.current) {
        reading.current = false;
        busy(false);
      }
      pick(undefined);
      filterRows('');
      filterChanged(false);
      compare(false);
    }
    show(previous?.shown ?? limit);
    focus(previous?.id);
  };
  const stepInto = (id = document.activeElement?.id ?? '') => {
    trail.current.push({ step, id, shown });
    focus(undefined);
  };
  const select = (s: Source, asPreset: boolean, id: string) => {
    stepInto(id);
    pick(s);
    choosePreset(asPreset);
    show(limit);
  };
  const choose = (item: AppPreset) => {
    stepInto();
    if (device) edit({ source: device, preset: item });
  };
  const explicit = (c: Conn) => {
    stepInto();
    if (device && snapshot) {
      request.current++;
      busy(false);
      const source = { key: device.key, label: device.label, ips: device.ips };
      const proposed = proposal(c, snapshot.at, source);
      if (guide) proposed.name = guide.name;
      edit({ source, proposed });
    }
  };
  const handoff = (perform: () => void) => {
    deferred.current = true;
    perform();
  };
  const showBack =
    step !== 'devices' && !(review && start.kind === 'connection') && !(step === 'connections' && start.kind === 'device');
  const { behind } = start.kind === 'device' ? start : {};
  const offered =
    start.kind !== 'device' || behind === undefined
      ? []
      : start.ips
          .filter((ip) => usableOwner(ip, context))
          .map((ip) => byAddress(ip, start.name, [start.mac, behind.mac]))
          .filter((a) => stillIts(a, frames));
  const available = (device?.ips.length ?? 0) > 0 && !moved;
  const confirmed = available || (start.kind === 'device' && start.confirmedMac === true && isMac(start.mac) && !moved);
  const searched = !!snapshot?.args.search;
  const initialTitle =
    review || start.kind === 'connection'
      ? tx('priorities', 'priorityFinder.createRule')
      : presets
        ? tx('priorities', 'page.applicationPresets')
        : tx('priorities', 'presetMenu.findTraffic');
  return (
    <Sheet
      open
      onOpenChange={(on) => {
        if (!on) close();
      }}
    >
      <SheetContent
        onCloseAutoFocus={(e) => {
          e.preventDefault();
          if (!deferred.current) {
            const target =
              trigger instanceof HTMLElement && trigger !== document.body && trigger.isConnected
                ? trigger
                : document.getElementById('priority-find');
            if (!target?.closest('[hidden]')) target?.focus();
          }
        }}
      >
        <header className="grid shrink-0 gap-1 border-b px-5 py-4">
          {showBack && (
            <Button type="button" variant="link" className="min-h-8 justify-self-start" onClick={back}>
              <ArrowLeftIcon />
              {tx('priorities', 'presetDialog.back')}
            </Button>
          )}
          <SheetTitle ref={title} tabIndex={-1}>
            {initialTitle}
          </SheetTitle>
          <SheetDescription>
            {review
              ? tx('priorities', 'priorityFinder.reviewTheExactMatchBeforeAddingIt')
              : presets
                ? tx('priorities', 'priorityFinder.chooseAPresetFor') +
                  (device ? sourceLabel(device) : tx('priorities', 'priorityFinder.thisDevice')) +
                  '.'
                : guide
                  ? tx('priorities', 'priorityFinder.findTheConnectionFor') + guide.name + '.'
                  : tx('priorities', 'priorityFinder.startTheGameOrCallOnYour')}
          </SheetDescription>
        </header>
        <div
          ref={body}
          className={
            presets && !review
              ? 'flex min-h-0 min-w-0 flex-1 flex-col gap-3 overflow-y-auto p-4 text-sm wrap-anywhere'
              : 'grid min-h-0 min-w-0 auto-rows-max grid-cols-1 gap-4 overflow-y-auto p-5 text-sm wrap-anywhere'
          }
        >
          {!arrived ? (
            <p role="status">{tx('priorities', 'priorityFinder.checkingTheDevice')}</p>
          ) : review ? (
            <RuleReview
              review={review}
              clues={clues}
              values={values}
              data={data}
              index={index}
              rows={reviewRows}
              loading={loading}
              saving={saving}
              update={edit}
              add={(rules, position) => {
                handoff(() => {
                  add(rules, position);
                });
              }}
              earlier={(i) => {
                handoff(() => {
                  earlier(i);
                });
              }}
            />
          ) : presets && device ? (
            <>
              <Accuracy />
              <PresetMenu
                presets={values.presets}
                state={menu}
                change={changeMenu}
                choose={choose}
                guide={(entry) => {
                  setGuide(entry);
                  if (trail.current.at(-1)?.step === 'connections') back();
                  else choosePreset(false);
                }}
              />
            </>
          ) : (
            <>
              {guide && (
                <section className="grid gap-1 rounded-lg bg-muted p-3 text-xs">
                  <h3 className="font-semibold">{guide.name}</h3>
                  <p>{guide.hint}</p>
                  <p>
                    <T
                      ns="priorities"
                      k="priorityFinder.aConnectionAloneCantConfirmTheApp"
                      values={{
                        value: device
                          ? snapshot
                            ? tx('priorities', 'priorityFinder.compareTwoCompleteReadingsWithTheSame')
                            : tx('priorities', 'priorityFinder.readConnectionsFirstThenCompareWhileThe')
                          : tx('priorities', 'priorityFinder.pickADeviceToCheckItsConnections'),
                      }}
                    />
                  </p>
                  <Button
                    type="button"
                    size="sm"
                    variant="link"
                    className="justify-self-start px-0 text-xs"
                    onClick={() => {
                      setGuide(undefined);
                    }}
                  >
                    {tx('priorities', 'priorityFinder.clearGuide')}
                  </Button>
                </section>
              )}
              {selected && <SourceLine source={selected} />}
              {error !== '' && (
                <p role="alert" className="text-destructive">
                  <T ns="priorities" k="priorityFinder.couldNotReadConnections" values={{ error }} />
                </p>
              )}
              {snapshot && (!device || !scoped || ownScope) && (
                <div className="grid gap-1 text-xs">
                  <p role="status" className="font-medium">
                    <T
                      ns="priorities"
                      k="priorityFinder.snapshotTakenAt"
                      values={{
                        value: stamp(snapshot.at),
                        value2: searched
                          ? tx('priorities', 'priorityFinder.routerSearch')
                          : scoped
                            ? tx('priorities', 'priorityFinder.oneDevice')
                            : '',
                      }}
                    />
                  </p>
                  {snapshot.cut > 0 && (
                    <p>
                      {tx('priorities', 'priorityFinder.showing')} {snapshot.rows.length} {tx('priorities', 'priorityFinder.of')}{' '}
                      {snapshot.rows.length + snapshot.cut} {tx('priorities', 'priorityFinder.matchesInThisReading')}
                    </p>
                  )}
                  {snapshot.partial && (
                    <p className="text-warning">{tx('priorities', 'priorityFinder.tablePartiallyReadMissingTrafficMayBe')}</p>
                  )}
                  {snapshot.limited && <p>{tx('priorities', 'priorityFinder.ownerSummaryLimitedTo256AddressesEnter')}</p>}
                  {baseline && (
                    <p>
                      <T
                        ns="priorities"
                        k="priorityFinder.earlierSnapshot"
                        values={{
                          value: stamp(baseline.at),
                          value2: canCompare
                            ? tx('priorities', 'priorityFinder.changesAreCluesOnlyAConnectionMay')
                            : tx('priorities', 'priorityFinder.coverageDiffersOrIsIncompleteOnlyThe'),
                        }}
                      />
                    </p>
                  )}
                </div>
              )}
              <div className="flex flex-wrap items-center gap-2">
                {(!device || available) && (
                  <Button
                    type="button"
                    variant="outline"
                    disabled={!canRead}
                    onClick={() => {
                      void read(device ? (ownScope ? snapshot.args : scopedArgs()) : { rows: 100 });
                    }}
                  >
                    <RefreshCwIcon />
                    {pending
                      ? tx('priorities', 'priorityFinder.reading')
                      : device && (!snapshot || (scoped && !ownScope))
                        ? tx('priorities', 'priorityFinder.readConnections')
                        : tx('priorities', 'priorityFinder.refresh')}
                  </Button>
                )}
                {device && confirmed && (
                  <Button
                    id="preset-for-client"
                    type="button"
                    variant="outline"
                    onClick={() => {
                      stepInto();
                      choosePreset(true);
                    }}
                  >
                    {tx('priorities', 'priorityFinder.usePreset')}
                  </Button>
                )}
                {device && (
                  <Button
                    type="button"
                    variant="link"
                    onClick={() => {
                      handoff(() => {
                        manual(confirmed ? device.key : '');
                      });
                    }}
                  >
                    {tx('priorities', 'priorityFinder.addRuleManually')}
                  </Button>
                )}
                {Number.isFinite(cooldown) && cooldown > 0 && (
                  <span className="text-xs text-muted-foreground">
                    <T ns="priorities" k="priorityFinder.readAgainInS" values={{ cooldown }} />
                  </span>
                )}
              </div>
              {!device ? (
                <>
                  <Input
                    type="search"
                    aria-label={tx('priorities', 'priorityFinder.searchDevices')}
                    value={query}
                    onChange={(e) => {
                      search(e.target.value);
                      show(limit);
                    }}
                    placeholder={tx('priorities', 'priorityFinder.searchNameIPOrMAC')}
                  />
                  {visibleDevices.length === 0 && !pending && (
                    <p>{tx('priorities', 'priorityFinder.noMatchingDevicesInThisReadingTry')}</p>
                  )}
                  {snapshot?.limited === true && usableOwner(query.trim(), context) && visibleDevices.length === 0 && (
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        select(sourceOf(query.trim(), index), false, '');
                      }}
                    >
                      {tx('priorities', 'priorityFinder.lookUpThisAddress')}
                    </Button>
                  )}
                  <ol className="grid min-w-0 divide-y">
                    {visibleDevices.slice(0, shown).map((source, i) => (
                      <li key={source.key} className="grid min-w-0 gap-2 py-3">
                        <SourceLine source={source} />
                        <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
                          <Button
                            type="button"
                            variant="outline"
                            id={'owner-' + String(i)}
                            aria-label={
                              tx('priorities', 'priorityFinder.viewConnectionsFor') + sourceLabel(source) + ' ' + source.key
                            }
                            onClick={() => {
                              select(source, false, 'owner-' + String(i));
                            }}
                          >
                            {tx('priorities', 'priorityFinder.viewConnections')} <ChevronRightIcon />
                          </Button>
                          <Button
                            type="button"
                            variant="link"
                            id={'device-preset-' + String(i)}
                            aria-label={tx('priorities', 'priorityFinder.usePresetFor') + sourceLabel(source) + ' ' + source.key}
                            onClick={() => {
                              select(source, true, 'device-preset-' + String(i));
                            }}
                          >
                            {tx('priorities', 'priorityFinder.usePreset')}
                          </Button>
                        </div>
                      </li>
                    ))}
                  </ol>
                  <More total={visibleDevices.length} shown={shown} more={progress} />
                  {snapshot && !other && choices.some((s) => (s.n ?? 0) === 0) && (
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        showOther(true);
                        show(Math.max(shown, visibleDevices.length + limit));
                      }}
                    >
                      {tx('priorities', 'priorityFinder.otherKnownDevices')}
                    </Button>
                  )}
                </>
              ) : (
                <>
                  {moved && <p role="alert">{tx('priorities', 'priorityFinder.theAddressOwnerChangedGoBackAnd')}</p>}
                  {skipped && (
                    <Note
                      tone="warning"
                      icon={<TriangleAlertIcon />}
                      title={tx('priorities', 'priorityFinder.aRoutingPolicySkipsThisDevice')}
                    >
                      {tx('priorities', 'priorityFinder.aVPNOrRoutingPolicyPicksThis')}
                    </Note>
                  )}
                  {start.kind === 'device' && behind !== undefined ? (
                    <BehindRepeater
                      name={behind.name}
                      offered={offered}
                      chosen={device.key}
                      fixed={start.fixed ?? []}
                      use={(a) => {
                        takeApart(a);
                        pick(a.source);
                        show(limit);
                        title.current?.focus();
                      }}
                    />
                  ) : (
                    device.ips.length === 0 && <p>{tx('priorities', 'priorityFinder.noConfirmedAddressesForThisDeviceCheck')}</p>
                  )}
                  {available && scoped && !ownScope && (
                    <p>{tx('priorities', 'priorityFinder.thePreviousReadingOnlyIncludedConnectionsFor')}</p>
                  )}
                  {available && snapshot && (!scoped || ownScope) && (
                    <>
                      {missing > 0 && (
                        <p>
                          <T
                            ns="priorities"
                            k="priorityFinder.trackedOutsideThisSample"
                            values={{
                              missing,
                              value:
                                missing === 1
                                  ? tx('priorities', 'priorityFinder.connectionIs')
                                  : tx('priorities', 'priorityFinder.connectionsAre'),
                            }}
                          />
                        </p>
                      )}
                      {((!scoped && (selectedRows.length === 0 || missing > 0 || snapshot.cut > 0)) || searched) && (
                        <Button
                          variant="outline"
                          type="button"
                          disabled={!canRead}
                          onClick={() => {
                            void read(scopedArgs());
                          }}
                        >
                          {tx('priorities', 'priorityFinder.readMoreForThisDevice')}
                        </Button>
                      )}
                      {snapshot.partial || snapshot.cut > 0 ? (
                        <p className="text-xs text-muted-foreground">
                          {snapshot.partial
                            ? tx('priorities', 'priorityFinder.comparisonsNeedACompleteTableReadingTry')
                            : scoped
                              ? tx('priorities', 'priorityFinder.toCompareTrafficSearchThisDeviceOn')
                              : tx('priorities', 'priorityFinder.chooseReadMoreForThisDeviceTo')}
                        </p>
                      ) : comparing ? (
                        <div className="grid justify-items-start gap-2">
                          <p>
                            <T
                              ns="priorities"
                              k="priorityFinder.startOrResumeTheAppNowCompare"
                              values={{ value: stamp(snapshot.at) }}
                            />
                          </p>
                          <Button
                            disabled={!canRead}
                            type="button"
                            onClick={() => {
                              void read(snapshot.args, true);
                            }}
                          >
                            {tx('priorities', 'priorityFinder.compareNow')}
                          </Button>
                        </div>
                      ) : (
                        <Button
                          type="button"
                          variant="link"
                          className="h-auto justify-self-start text-left whitespace-normal"
                          onClick={() => {
                            compare(true);
                          }}
                        >
                          {tx('priorities', 'priorityFinder.compareAfterStartingTheApp')}
                        </Button>
                      )}
                      {canCompare && (
                        <Segmented
                          label={tx('priorities', 'priorityFinder.snapshotChanges')}
                          value={changed ? 'changed' : 'all'}
                          options={[
                            { value: 'all', label: tx('priorities', 'presetMenu.all') },
                            { value: 'changed', label: tx('priorities', 'priorityFinder.newOrMoreData') },
                          ]}
                          onChange={(v) => {
                            filterChanged(v === 'changed');
                            show(limit);
                          }}
                        />
                      )}
                      <Input
                        type="search"
                        aria-label={tx('priorities', 'priorityFinder.searchThisSample')}
                        placeholder={tx('priorities', 'priorityFinder.searchThisSampleByAddressOrPort')}
                        value={filter}
                        onChange={(e) => {
                          filterRows(e.target.value);
                          show(limit);
                        }}
                      />
                      {filter.trim() !== '' && (
                        <Button
                          type="button"
                          variant="link"
                          className="h-auto whitespace-normal"
                          disabled={!canRead}
                          onClick={() => {
                            void read(scopedArgs(filter));
                          }}
                        >
                          {tx('priorities', 'priorityFinder.searchThisDeviceOnTheRouter')}
                        </Button>
                      )}
                      {matches.length === 0 && (
                        <p>
                          <T
                            ns="priorities"
                            k="priorityFinder.tryAFreshSnapshotOrUseA"
                            values={{
                              value:
                                selectedRows.length > 0
                                  ? tx('priorities', 'priorityFinder.noMatchingConnectionsInThisSample')
                                  : tx('priorities', 'priorityFinder.noConnectionsReturnedForThisDevice'),
                            }}
                          />
                        </p>
                      )}
                      <ol className="grid min-w-0 grid-cols-1 divide-y">
                        {visibleMatches.map(({ group, problem, clues: groupClues, covered }, i) => (
                          <Group
                            key={group.id}
                            id={'service-' + String(i)}
                            group={group}
                            problem={problem}
                            source={device}
                            clues={groupClues}
                            covered={covered}
                            create={explicit}
                            preset={choose}
                            view={(n) => {
                              handoff(() => {
                                earlier(n);
                              });
                            }}
                          />
                        ))}
                      </ol>
                      <More total={matches.length} shown={shown} more={progress} />
                    </>
                  )}
                </>
              )}
              <details className="text-xs text-muted-foreground">
                <summary className="cursor-pointer py-2 font-medium">
                  {tx('priorities', 'priorityFinder.whatCanIPrioritise')}
                </summary>
                <p>{tx('priorities', 'priorityFinder.chooseOutgoingTCPOrUDPFromA')}</p>
                <p>{tx('priorities', 'priorityFinder.aSnapshotCostsRouterTimeAndRuns')}</p>
              </details>
            </>
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
});

export default PriorityFinder;
