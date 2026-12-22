import { use } from 'react';
import { type ReactElement, useRef, useState } from 'react';
import { Sparkline } from '@/components/charts/sparkline';
import { Button } from '@/components/ui/button';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import type { PriorityData } from './model';
import { classNames, directions } from '../sqm/priority-classes';
import { Compare } from './priority-compare';
import type { SavedRun } from './priority-comparison';
import { restoration } from './priority-diagnostics';
import { duration, performanceText, queueLabel } from '../sqm/priority-figures';
import { markingLabel, priorityMap, wifiPriority } from './priority-match';
import type { PriorityRule } from './priority-presets';
import type { PriorityReadings } from './priority-readings';
import { evidence, matchFinding, observe, queueFinding, report, startWatch, type Watch } from './priority-watch';
import { MapContext } from './priority-map-context';

export interface Selection {
  index: number;
  rule: PriorityRule;
  version: number;
  covered: boolean;
  trigger: HTMLButtonElement;
}

function CopySummary({ text }: { text: string }): ReactElement {
  const area = useRef<HTMLTextAreaElement>(null);
  const [status, setStatus] = useState('');
  // Keep the user's selection and the text they reviewed across polls.
  const [preview, freeze] = useState<string>();
  async function copy() {
    try {
      await navigator.clipboard.writeText(preview ?? text);
      setStatus('Summary copied.');
    } catch {
      area.current?.focus();
      area.current?.select();
      setStatus('Select and copy the summary manually.');
    }
  }
  return (
    <details
      onToggle={(event) => {
        freeze(event.currentTarget.open ? text : undefined);
        setStatus('');
      }}
    >
      <summary className="cursor-pointer font-medium">Preview summary</summary>
      <p className="my-2 text-xs text-muted-foreground">
        Names, addresses and connection details are excluded. Reopen to refresh this local snapshot.
      </p>
      <textarea
        ref={area}
        readOnly
        aria-label="Summary preview"
        value={preview ?? text}
        className="h-52 w-full resize-y rounded-lg border bg-card p-2 text-xs tabular"
      />
      <Button
        type="button"
        variant="outline"
        size="sm"
        onClick={() => {
          void copy();
        }}
      >
        Copy summary
      </Button>
      <span role="status" className="ml-2 text-xs">
        {status}
      </span>
    </details>
  );
}

export function PriorityCheck({
  selected,
  close,
  readings,
  data,
  saved,
  keep,
}: {
  selected: Selection;
  close: () => void;
  readings: PriorityReadings;
  data: PriorityData;
  saved: SavedRun | undefined;
  keep: (run: SavedRun | undefined) => void;
}): ReactElement {
  const { maps, ethernet } = use(MapContext);
  const { index, rule, trigger, covered } = selected;
  const { lan, queues } = readings;
  const key = 'rule_' + String(index);
  const { code, dscp, tin } = priorityMap[rule.priority];
  const name = classNames[tin];
  const [watch, setWatch] = useState<Watch>();
  const liveReply = restoration(data, lan.status, queues.lines.Download?.source);
  const current = watch && observe(watch, readings, index, tin, liveReply);
  if (current !== watch) setWatch(current);
  const running = current?.phase === 'Watching';
  const changed = selected.version !== readings.version || lan.changed || readings.saving;
  const recent = changed ? undefined : lan.history;
  const points = recent?.intervals.map((r) => (r.packets[key] ?? 0) / r.seconds) ?? [];
  const result = current?.result ?? evidence(readings, index, tin);
  const m = result.matches;
  const reply = current?.reply ?? liveReply;
  const progress = Math.min(30, Math.max(m?.seconds ?? 0, result.Download?.seconds ?? 0, result.Upload?.seconds ?? 0));
  const mark =
    rule.preset === true
      ? 'Unmarked on main LAN after trust checks'
      : rule.matchDscp === undefined
        ? 'Any incoming mark'
        : markingLabel(rule.matchDscp);
  const port = rule.ports === '' ? 'any' : rule.ports;
  const partial = current?.phase === 'Interrupted' || current?.phase === 'Cancelled';
  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <SheetContent
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          const target = trigger.disabled
            ? trigger.closest('fieldset')?.querySelector<HTMLElement>('button[aria-expanded]')
            : trigger;
          target?.focus({ preventScroll: true });
        }}
      >
        <div className="grid min-w-0 auto-rows-max grid-cols-1 gap-5 overflow-y-auto p-5 text-sm wrap-anywhere sm:p-6">
          <header>
            <SheetTitle>
              Check rule #{index + 1}
              {rule.name !== undefined && rule.name !== '' ? ' · ' + rule.name : ''}
            </SheetTitle>
            <SheetDescription>
              Start or resume your game or stream. This check uses normal readings and sends no test traffic.
            </SheetDescription>
          </header>
          <section className="grid gap-2">
            <h3 className="font-semibold">Saved rule</h3>
            <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm [&_dt]:text-muted-foreground">
              <dt>Source</dt>
              <dd>
                {rule.device} · {rule.protocol.toUpperCase()} · port {(rule.sourcePorts ?? '') === '' ? 'any' : rule.sourcePorts}
              </dd>
              <dt>Destination</dt>
              <dd>
                {rule.subnet === '' ? 'Any address' : rule.subnet} ·{' '}
                {rule.ports6 !== undefined && rule.ports6 !== '' ? 'IPv4 ' + port + ' · IPv6 ' + rule.ports6 : 'port ' + port}
              </dd>
              <dt>Match</dt>
              <dd>
                {mark} · {rule.preset === true ? 'After explicit rules' : 'Before gaming presets'}
              </dd>
              <dt>Internet</dt>
              <dd>
                {rule.priority} · {code} ({dscp}) → {name}
              </dd>
              <dt>{ethernet ? 'Ethernet' : 'Wi-Fi'}</dt>
              <dd>
                {ethernet
                  ? 'No Wi-Fi category'
                  : wifiPriority(rule.priority, maps) + ((maps?.length ?? 0) > 0 ? ' (expected)' : ' (default map)')}
              </dd>
            </dl>
            {covered && <p className="text-warning">Covered by earlier rules. Check their order first.</p>}
          </section>
          {recent && points.length > 0 && (
            <section>
              <h3 className="font-medium">Outgoing packets/s · last five minutes</h3>
              <Sparkline
                values={points}
                max={Math.max(1, ...points)}
                slots={60}
                step={2}
                label="Recent outgoing rule matches"
                className="h-12 w-full"
              />
            </section>
          )}
          <section className="grid gap-2">
            <div className="flex flex-wrap items-center gap-3">
              {running ? (
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => {
                    setWatch({ ...current, phase: 'Cancelled' });
                  }}
                >
                  Cancel watch
                </Button>
              ) : (
                <Button
                  type="button"
                  disabled={changed || lan.state === 'Paused'}
                  onClick={() => {
                    setWatch(startWatch(Math.max(performance.now(), lan.at ?? 0, queues.at ?? 0), readings.version));
                  }}
                >
                  {current ? 'Start again' : 'Watch for 30 seconds'}
                </Button>
              )}
              <span role="status">
                {current?.phase ?? 'Recent readings'}
                {partial ? ' · Partial result' : ''}
              </span>
            </div>
            {running && <progress aria-label="Observation progress" className="w-full" max={30} value={progress} />}
            {current && (
              <span className="text-xs tabular">
                {current.gaps} gaps ·{' '}
                {result.overlap === undefined ? 'Separate source readings' : duration(result.overlap) + ' in common'}
              </span>
            )}
          </section>
          {changed && (
            <p>Settings or the classifier changed. Close this check and refresh saved settings before starting again.</p>
          )}
          {(!changed || current) && (
            <>
              <section className="grid gap-1 border-t pt-3">
                <h3 className="font-semibold">Rule matches</h3>
                <p className="tabular">{matchFinding(m)}</p>
                {!m && (
                  <p>
                    {lan.state === 'Ready'
                      ? recent?.hits[key] === undefined
                        ? 'Counter unavailable'
                        : 'Waiting for readings'
                      : lan.state}
                  </p>
                )}
                {m?.seen !== undefined && (
                  <p>
                    Last observed{' '}
                    {m.seen === m.end ? 'in the final interval' : duration((m.end - m.seen) / 1000) + ' before the final reading'}
                    .
                  </p>
                )}
                <p className="text-xs text-muted-foreground">
                  Counted before forwarding. One match can set the priority of many replies.
                </p>
              </section>
              <section className="grid gap-2 border-t pt-3">
                <h3 className="font-semibold">Queue activity · {name} · All devices</h3>
                {directions.map((side) => (
                  <div key={side}>
                    <h4 className="font-medium">
                      {side} · WAN {side === 'Upload' ? 'egress' : 'ingress'}
                    </h4>
                    <p className="tabular">
                      {result[side]
                        ? queueFinding(result[side])
                        : changed
                          ? 'No complete readings'
                          : queueLabel(data.sqm, queues, side) + ' · No complete readings'}
                    </p>
                  </div>
                ))}
                <p className="text-xs text-muted-foreground">
                  Reply priorities · {reply}
                  {reply === 'Configured' && ' (runtime unknown)'}. Class totals can’t confirm an individual rule or reply.
                </p>
              </section>
              <section className="grid gap-1 border-t pt-3">
                <h3 className="font-semibold">Performance under load</h3>
                {directions.map((side) => {
                  const stats = result[side]?.busy;
                  return (
                    <p className="tabular" key={side}>
                      {side} ·{' '}
                      {stats
                        ? performanceText(stats) + ' · ' + String(stats.count) + ' readings over ' + duration(stats.duration)
                        : 'Unavailable'}
                    </p>
                  );
                })}
                <p className="text-xs text-muted-foreground">
                  Averages describe local queues shared by all devices. Measure application latency separately.
                </p>
              </section>
              {m?.packets === 0 && !covered && (
                <section className="grid gap-1 border-t pt-3">
                  <h3 className="font-semibold">No matches yet?</h3>
                  <p>
                    Restart the app to make a new connection. Check the device, ports, incoming mark, rule order and VPN policy.
                    {rule.protocol === 'tcp' && ' A TCP rule misses QUIC over UDP.'}
                  </p>
                </section>
              )}
              {current?.phase === 'Complete' && !changed && (
                <Compare saved={saved} keep={keep} data={data} tin={tin} evidence={result} />
              )}
              <CopySummary key={current?.phase ?? 'recent'} text={report(index, rule, result, reply, current, covered)} />
            </>
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
}
