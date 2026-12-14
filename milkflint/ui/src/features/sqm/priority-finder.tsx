import { focusManager, useQueryClient } from '@tanstack/react-query';
import { ArrowLeftIcon, ChevronRightIcon, CircleCheckIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react';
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
import type { SqmData, SqmForm } from './model';
import {
  type ServiceGroup,
  type Snapshot,
  type Source,
  comparable,
  indexDevices,
  presetIndex,
  projectSnapshot,
  proposal,
  serviceGroups,
  sourceOf,
  sourcesIn,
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
  | Exclude<PriorityEntry, { kind: 'wifi' }>
  | { kind: 'find'; initial?: Promise<Initial>; guide?: Entry | undefined }
  | { kind: 'resume'; review: Review };
interface FinderProps {
  start: FinderStart;
  releaseInitial: () => void;
  data: SqmData;
  values: SqmForm;
  devices: PriorityDevice[];
  loading: boolean;
  saving: boolean;
  close: () => void;
  add: (rules: PriorityRule[], position?: number) => void;
  setup: (review?: Review) => void;
  manual: (device: string) => void;
  earlier: (index: number) => void;
}

function SourceLine({ source }: { source: Source }): ReactElement {
  return (
    <div className="grid gap-1">
      <h3 className="font-semibold">{source.label}</h3>
      <p className="font-mono text-xs text-muted-foreground">{[...new Set([...source.ips, source.key])].join(' · ')}</p>
      {source.n !== undefined && (
        <p className="text-xs tabular">
          {source.n} tracked · {formatBytes(source.sent ?? 0)} sent · {formatBytes(source.received ?? 0)} received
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
          {group.change !== undefined && <strong className="text-xs text-primary">{group.change}</strong>}
          <h4 className="font-semibold">{name}</h4>
          <p className="text-xs text-muted-foreground tabular">
            {c.l3 === 'ipv4' ? 'IPv4' : 'IPv6'} · {formatBytes(group.sent)} sent · {formatBytes(group.received)} received
          </p>
          {covered !== undefined && (
            <p className="flex flex-wrap items-center gap-x-1.5 text-xs">
              <CircleCheckIcon aria-hidden className="size-3.5 shrink-0 text-success" />
              <span>
                Rule #{covered.index + 1}
                {(covered.rule.name ?? '').trim() !== '' ? ' · ' + (covered.rule.name ?? '').trim() : ''} already sets this to{' '}
                <strong className="font-medium">
                  {covered.rule.priority.charAt(0).toUpperCase() + covered.rule.priority.slice(1)}
                </strong>
                .
              </span>
              <Button
                type="button"
                variant="link"
                className="min-h-8 text-xs"
                onClick={() => {
                  view(covered.index);
                }}
              >
                View rule #{covered.index + 1}
              </Button>
            </p>
          )}
          {c.rport === 443 && problem === undefined && (
            <p className="text-xs">
              Shared port · often {c.l4 === 'udp' ? 'QUIC' : 'encrypted web traffic'}. The app can’t be confirmed.
            </p>
          )}
          {clues.length > 1 && <p className="text-xs">Several presets share this port. Check the app before choosing one.</p>}
          {clues.slice(0, 3).map(({ preset: item, reason }) => (
            <div key={(descriptionFor(item) ? 'built-in-' : 'personal-') + item.name} className="text-xs">
              <p>
                {item.name}
                {descriptionFor(item) ? '' : ' (personal)'} · {reason}.
                {clues.length === 1 && ' Other apps can use the same ports.'}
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
                  Review {item.name} preset
                </Button>
              )}
            </div>
          ))}
        </div>
        {problem !== undefined ? (
          <details className="text-xs">
            <summary className="cursor-pointer py-2 font-medium">Why unavailable?</summary>
            {problem}
          </details>
        ) : (
          <Button
            type="button"
            variant="outline"
            className="min-h-11"
            id={id}
            aria-label={'Create rule for ' + source.label + ' · ' + name}
            onClick={() => {
              create(c);
            }}
          >
            Create rule
          </Button>
        )}
      </div>
      <details className="text-xs">
        <summary className="cursor-pointer py-1 hover:text-primary">
          {group.rows.length} {group.rows.length === 1 ? 'connection' : 'connections'} · Client ports and status
        </summary>
        {group.rows.map((row, i) => (
          <div key={i} className="grid gap-1 border-t py-2">
            <span>
              {protocolText(row)} · {row.owner} · client port {row.lport ?? '—'} · {row.offloaded ? 'Offloaded' : 'Not offloaded'}
            </span>
            <span>
              {formatBytes(row.out_bytes)} sent · {formatBytes(row.in_bytes)} received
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
                Review this connection
              </Button>
            )}
          </div>
        ))}
      </details>
    </li>
  );
}

const stamp = (at: number) => new Date(at).toLocaleTimeString();
const limit = 20;
function More({ total, shown, more }: { total: number; shown: number; more: () => void }): ReactElement | null {
  return total > shown ? (
    <Button variant="outline" type="button" onClick={more}>
      Show more · {shown} of {total}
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
  setup,
  manual,
  earlier,
}: FinderProps): ReactElement {
  const client = useQueryClient();
  const cooldown = usePriorityCooldown();
  const context = data.priorityContext;
  const index = useMemo(() => indexDevices(devices, context), [devices, context]);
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
      const source = sourceOf(start.connection.owner, index);
      pick(source);
      edit({ source, proposed: proposal(start.connection, start.at, source) });
    } else if (start.kind === 'device') {
      const key = deviceKey(start.mac);
      const known = index.known.get(key);
      // Use all frame-confirmed, usable addresses currently indexed for this MAC.
      const ips = known?.ips ?? [];
      pick({ key, label: known?.label ?? start.name ?? 'Unknown device', ips });
    } else if (start.kind === 'resume') {
      pick(start.review.source);
      edit(start.review);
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
    () => list.filter((s) => matchesWords([s.label, s.key, ...s.ips].join(' ').toLowerCase(), words)),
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
    step !== 'devices' &&
    !(review && (start.kind === 'connection' || start.kind === 'resume')) &&
    !(step === 'connections' && start.kind === 'device');
  const available = (device?.ips.length ?? 0) > 0 && !moved;
  const confirmed = available || (start.kind === 'device' && start.confirmedMac === true && isMac(start.mac) && !moved);
  const searched = !!snapshot?.args.search;
  const initialTitle = review || start.kind === 'connection' ? 'Create rule' : presets ? 'Application presets' : 'Find traffic';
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
              Back
            </Button>
          )}
          <SheetTitle ref={title} tabIndex={-1}>
            {initialTitle}
          </SheetTitle>
          <SheetDescription>
            {review
              ? 'Review the exact match before adding it to Smart Queue.'
              : presets
                ? 'Choose a preset for ' + (device?.label ?? 'this device') + '.'
                : guide
                  ? 'Find the connection for ' + guide.name + '.'
                  : 'Start the game or call on your device, then look for it here.'}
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
            <p role="status">Checking the device…</p>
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
              setup={(proposal) => {
                handoff(() => {
                  setup(proposal);
                });
              }}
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
                    {device
                      ? snapshot
                        ? 'Compare two complete readings with the same filters, then review a connection.'
                        : 'Read connections first, then compare while the app is in use.'
                      : 'Pick a device to check its connections.'}{' '}
                    A connection alone can’t confirm the app.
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
                    Clear guide
                  </Button>
                </section>
              )}
              {selected && <SourceLine source={selected} />}
              {error !== '' && (
                <p role="alert" className="text-destructive">
                  Could not read connections. {error}
                </p>
              )}
              {snapshot && (!device || !scoped || ownScope) && (
                <div className="grid gap-1 text-xs">
                  <p role="status" className="font-medium">
                    Snapshot · taken at {stamp(snapshot.at)} {searched ? '· router search' : scoped ? '· one device' : ''}
                  </p>
                  {snapshot.cut > 0 && (
                    <p>
                      Showing {snapshot.rows.length} of {snapshot.rows.length + snapshot.cut} matches in this reading.
                    </p>
                  )}
                  {snapshot.partial && (
                    <p className="text-warning">Table partially read. Missing traffic may be outside this sample.</p>
                  )}
                  {snapshot.limited && <p>Owner summary limited to 256 addresses. Enter a device IP to look it up directly.</p>}
                  {baseline && (
                    <p>
                      Earlier snapshot · {stamp(baseline.at)}.{' '}
                      {canCompare
                        ? 'Changes are clues only. A connection may have reused the same ports.'
                        : 'Coverage differs or is incomplete. Only the current sample is shown.'}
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
                    {pending ? 'Reading…' : device && (!snapshot || (scoped && !ownScope)) ? 'Read connections' : 'Refresh'}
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
                    Use preset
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
                    Add rule manually
                  </Button>
                )}
                {Number.isFinite(cooldown) && cooldown > 0 && (
                  <span className="text-xs text-muted-foreground">Read again in {cooldown} s</span>
                )}
              </div>
              {!device ? (
                <>
                  <Input
                    type="search"
                    aria-label="Search devices"
                    value={query}
                    onChange={(e) => {
                      search(e.target.value);
                      show(limit);
                    }}
                    placeholder="Search name, IP or MAC"
                  />
                  {visibleDevices.length === 0 && !pending && (
                    <p>No matching devices in this reading. Try another address or read again.</p>
                  )}
                  {snapshot?.limited === true && usableOwner(query.trim(), context) && visibleDevices.length === 0 && (
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        select(sourceOf(query.trim(), index), false, '');
                      }}
                    >
                      Look up this address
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
                            aria-label={'View connections for ' + source.label + ' ' + source.key}
                            onClick={() => {
                              select(source, false, 'owner-' + String(i));
                            }}
                          >
                            View connections <ChevronRightIcon />
                          </Button>
                          <Button
                            type="button"
                            variant="link"
                            id={'device-preset-' + String(i)}
                            aria-label={'Use preset for ' + source.label + ' ' + source.key}
                            onClick={() => {
                              select(source, true, 'device-preset-' + String(i));
                            }}
                          >
                            Use preset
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
                      Other known devices
                    </Button>
                  )}
                </>
              ) : (
                <>
                  {moved && <p role="alert">The address owner changed. Go back and select the device again.</p>}
                  {skipped && (
                    <Note tone="warning" icon={<TriangleAlertIcon />} title="A routing policy skips this device">
                      A VPN or routing policy picks this device’s route, and priority rules leave such a device alone, even for
                      sites that go direct. A rule made here won’t match while the policy names it.
                    </Note>
                  )}
                  {device.ips.length === 0 && (
                    <p>No confirmed addresses for this device. Check its address before writing a manual rule.</p>
                  )}
                  {available && scoped && !ownScope && (
                    <p>
                      The previous reading only included connections for another device. Read connections for this device to
                      compare its traffic.
                    </p>
                  )}
                  {available && snapshot && (!scoped || ownScope) && (
                    <>
                      {missing > 0 && (
                        <p>
                          {missing} tracked {missing === 1 ? 'connection is' : 'connections are'} outside this sample.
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
                          Read more for this device
                        </Button>
                      )}
                      {snapshot.partial || snapshot.cut > 0 ? (
                        <p className="text-xs text-muted-foreground">
                          {snapshot.partial
                            ? 'Comparisons need a complete table reading. Try again when fewer connections are open.'
                            : scoped
                              ? 'To compare traffic, search this device on the router for a smaller set of connections.'
                              : 'Choose Read more for this device to get a smaller sample for comparison.'}
                        </p>
                      ) : comparing ? (
                        <div className="grid justify-items-start gap-2">
                          <p>
                            Start or resume the app now. Compare against the {stamp(snapshot.at)} snapshot using the same filters.
                          </p>
                          <Button
                            disabled={!canRead}
                            type="button"
                            onClick={() => {
                              void read(snapshot.args, true);
                            }}
                          >
                            Compare now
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
                          Compare after starting the app
                        </Button>
                      )}
                      {canCompare && (
                        <Segmented
                          label="Snapshot changes"
                          value={changed ? 'changed' : 'all'}
                          options={[
                            { value: 'all', label: 'All' },
                            { value: 'changed', label: 'New or more data' },
                          ]}
                          onChange={(v) => {
                            filterChanged(v === 'changed');
                            show(limit);
                          }}
                        />
                      )}
                      <Input
                        type="search"
                        aria-label="Search this sample"
                        placeholder="Search this sample by address or port"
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
                          Search this device on the router
                        </Button>
                      )}
                      {matches.length === 0 && (
                        <p>
                          {selectedRows.length > 0
                            ? 'No matching connections in this sample.'
                            : 'No connections returned for this device.'}{' '}
                          Try a fresh snapshot or use a preset.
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
                <summary className="cursor-pointer py-2 font-medium">What can I prioritise?</summary>
                <p>
                  Choose outgoing TCP or UDP from a local device. Router traffic, inbound forwards, local destinations and
                  addresses without a usable owner are excluded. Marks and application names are unavailable.
                </p>
                <p>
                  A snapshot costs router time and runs only when requested. The busiest rows can omit quiet connections. Empty or
                  zero-byte readings can reflect missing accounting. All discovery stays on this router and browser.
                </p>
              </details>
            </>
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
});

export default PriorityFinder;
