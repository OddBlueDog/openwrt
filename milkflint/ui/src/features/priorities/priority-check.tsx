import { priorityLabel, phaseLabel, restorationLabel } from './priority-labels';
import { readStateLabel } from '../sqm/priority-readings';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { use } from 'react';
import { type ReactElement, useRef, useState } from 'react';
import { Sparkline } from '@/components/charts/sparkline';
import { Button } from '@/components/ui/button';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import type { PriorityData } from './model';
import { sideLabel, classNames, directions } from '../sqm/priority-classes';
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
      setStatus(tx('priorities', 'priorityCheck.summaryCopied'));
    } catch {
      area.current?.focus();
      area.current?.select();
      setStatus(tx('priorities', 'priorityCheck.selectAndCopyTheSummaryManually'));
    }
  }
  return (
    <details
      onToggle={(event) => {
        freeze(event.currentTarget.open ? text : undefined);
        setStatus('');
      }}
    >
      <summary className="cursor-pointer font-medium">{tx('priorities', 'priorityCheck.previewSummary')}</summary>
      <p className="my-2 text-xs text-muted-foreground">
        {tx('priorities', 'priorityCheck.namesAddressesAndConnectionDetailsAreExcluded')}
      </p>
      <textarea
        ref={area}
        readOnly
        aria-label={tx('priorities', 'priorityCheck.summaryPreview')}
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
        {tx('priorities', 'priorityCheck.copySummary')}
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
      ? tx('priorities', 'priorityCheck.unmarkedOnMainLANAfterTrustChecks')
      : rule.matchDscp === undefined
        ? tx('priorities', 'priorityCheck.anyIncomingMark')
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
              {tx('priorities', 'priorityCheck.checkRule')}
              {index + 1}
              {rule.name !== undefined && rule.name !== '' ? ' · ' + rule.name : ''}
            </SheetTitle>
            <SheetDescription>{tx('priorities', 'priorityCheck.startOrResumeYourGameOrStream')}</SheetDescription>
          </header>
          <section className="grid gap-2">
            <h3 className="font-semibold">{tx('priorities', 'priorityCheck.savedRule')}</h3>
            <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-2 text-sm [&_dt]:text-muted-foreground">
              <dt>{tx('priorities', 'priorityCheck.source')}</dt>
              <dd>
                <T
                  ns="priorities"
                  k="priorityCheck.port"
                  values={{
                    device: rule.device,
                    value: rule.protocol.toUpperCase(),
                    value2: (rule.sourcePorts ?? '') === '' ? tx('priorities', 'priorityCheck.any') : rule.sourcePorts,
                  }}
                />
              </dd>
              <dt>{tx('priorities', 'priorityCheck.destination')}</dt>
              <dd>
                {rule.subnet === '' ? tx('priorities', 'priorityCheck.anyAddress') : rule.subnet} ·{' '}
                {rule.ports6 !== undefined && rule.ports6 !== ''
                  ? 'IPv4 ' + port + tx('priorities', 'priorityCheck.iPv6') + rule.ports6
                  : tx('priorities', 'priorityCheck.port2') + port}
              </dd>
              <dt>{tx('priorities', 'priorityCheck.match')}</dt>
              <dd>
                {mark} ·{' '}
                {rule.preset === true
                  ? tx('priorities', 'priorityCheck.afterExplicitRules')
                  : tx('priorities', 'priorityCheck.beforeGamingPresets')}
              </dd>
              <dt>{tx('priorities', 'priorityCheck.internet')}</dt>
              <dd>
                {priorityLabel(rule.priority)} · {code} ({dscp}) → {name}
              </dd>
              <dt>{ethernet ? tx('priorities', 'priorityCheck.ethernet') : 'Wi-Fi'}</dt>
              <dd>
                {ethernet
                  ? tx('priorities', 'priorityCheck.noWiFiCategory')
                  : wifiPriority(rule.priority, maps) +
                    ((maps?.length ?? 0) > 0
                      ? tx('priorities', 'priorityCheck.expected')
                      : tx('priorities', 'priorityCheck.defaultMap'))}
              </dd>
            </dl>
            {covered && <p className="text-warning">{tx('priorities', 'priorityCheck.coveredByEarlierRulesCheckTheirOrder')}</p>}
          </section>
          {recent && points.length > 0 && (
            <section>
              <h3 className="font-medium">{tx('priorities', 'priorityCheck.outgoingPacketsSLastFiveMinutes')}</h3>
              <Sparkline
                values={points}
                max={Math.max(1, ...points)}
                slots={60}
                step={2}
                label={tx('priorities', 'priorityCheck.recentOutgoingRuleMatches')}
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
                  {tx('priorities', 'priorityCheck.cancelWatch')}
                </Button>
              ) : (
                <Button
                  type="button"
                  disabled={changed || lan.state === 'Paused'}
                  onClick={() => {
                    setWatch(startWatch(Math.max(performance.now(), lan.at ?? 0, queues.at ?? 0), readings.version));
                  }}
                >
                  {current ? tx('priorities', 'priorityCheck.startAgain') : tx('priorities', 'priorityCheck.watchFor30Seconds')}
                </Button>
              )}
              <span role="status">
                {current ? phaseLabel(current.phase) : tx('priorities', 'priorityCheck.recentReadings')}
                {partial ? tx('priorities', 'priorityCheck.partialResult') : ''}
              </span>
            </div>
            {running && (
              <progress
                aria-label={tx('priorities', 'priorityCheck.observationProgress')}
                className="w-full"
                max={30}
                value={progress}
              />
            )}
            {current && (
              <span className="text-xs tabular">
                <T
                  ns="priorities"
                  k="priorityCheck.gaps"
                  values={{
                    gaps: current.gaps,
                    value:
                      result.overlap === undefined
                        ? tx('priorities', 'priorityCheck.separateSourceReadings')
                        : duration(result.overlap) + tx('priorities', 'priorityCheck.inCommon'),
                  }}
                />
              </span>
            )}
          </section>
          {changed && <p>{tx('priorities', 'priorityCheck.settingsOrTheClassifierChangedCloseThis')}</p>}
          {(!changed || current) && (
            <>
              <section className="grid gap-1 border-t pt-3">
                <h3 className="font-semibold">{tx('priorities', 'priorityCheck.ruleMatches')}</h3>
                <p className="tabular">{matchFinding(m)}</p>
                {!m && (
                  <p>
                    {lan.state === 'Ready'
                      ? recent?.hits[key] === undefined
                        ? tx('priorities', 'priorityCheck.counterUnavailable')
                        : tx('priorities', 'priorityActivity.waitingForReadings')
                      : readStateLabel(lan.state)}
                  </p>
                )}
                {m?.seen !== undefined && (
                  <p>
                    <T
                      ns="priorities"
                      k="priorityCheck.lastObserved"
                      values={{
                        value:
                          m.seen === m.end
                            ? tx('priorities', 'priorityCheck.inTheFinalInterval')
                            : duration((m.end - m.seen) / 1000) + tx('priorities', 'priorityCheck.beforeTheFinalReading'),
                      }}
                    />
                  </p>
                )}
                <p className="text-xs text-muted-foreground">
                  {tx('priorities', 'priorityCheck.countedBeforeForwardingOneMatchCanSet')}
                </p>
              </section>
              <section className="grid gap-2 border-t pt-3">
                <h3 className="font-semibold">
                  <T ns="priorities" k="priorityCheck.queueActivityAllDevices" values={{ name }} />
                </h3>
                {directions.map((side) => (
                  <div key={side}>
                    <h4 className="font-medium">
                      <T
                        ns="priorities"
                        k="priorityCheck.wAN"
                        values={{
                          side: sideLabel(side),
                          value:
                            side === 'Upload'
                              ? tx('priorities', 'priorityCheck.egress')
                              : tx('priorities', 'priorityCheck.ingress'),
                        }}
                      />
                    </h4>
                    <p className="tabular">
                      {result[side]
                        ? queueFinding(result[side])
                        : changed
                          ? tx('priorities', 'priorityCheck.noCompleteReadings')
                          : queueLabel(data.sqm, queues, side) + tx('priorities', 'priorityCheck.noCompleteReadings2')}
                    </p>
                  </div>
                ))}
                <p className="text-xs text-muted-foreground">
                  {tx('priorities', 'priorityCheck.replyPriorities')} {restorationLabel(reply)}
                  {reply === 'Configured' && tx('priorities', 'priorityCheck.runtimeUnknown')}
                  {tx('priorities', 'priorityCheck.classTotalsCantConfirmAnIndividualRule')}
                </p>
              </section>
              <section className="grid gap-1 border-t pt-3">
                <h3 className="font-semibold">{tx('priorities', 'priorityCheck.performanceUnderLoad')}</h3>
                {directions.map((side) => {
                  const stats = result[side]?.busy;
                  return (
                    <p className="tabular" key={side}>
                      {sideLabel(side)} ·{' '}
                      {stats
                        ? performanceText(stats) +
                          ' · ' +
                          String(stats.count) +
                          tx('priorities', 'priorityCheck.readingsOver') +
                          duration(stats.duration)
                        : tx('priorities', 'priorityActivity.unavailable')}
                    </p>
                  );
                })}
                <p className="text-xs text-muted-foreground">
                  {tx('priorities', 'priorityCheck.averagesDescribeLocalQueuesSharedByAll')}
                </p>
              </section>
              {m?.packets === 0 && !covered && (
                <section className="grid gap-1 border-t pt-3">
                  <h3 className="font-semibold">{tx('priorities', 'priorityCheck.noMatchesYet')}</h3>
                  <p>
                    {tx('priorities', 'priorityCheck.restartTheAppToMakeANew')}
                    {rule.protocol === 'tcp' && tx('priorities', 'priorityCheck.aTCPRuleMissesQUICOverUDP')}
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
