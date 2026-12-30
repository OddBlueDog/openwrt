import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useCallback, useMemo, useState } from 'react';
import { Button } from '@/components/ui/button';
import { type Column, DataTable } from '@/components/data-table';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { formatNumber, formatPercent } from '@/lib/format';
import { cn } from '@/lib/utils';
import type { ReportRun } from './analysis';
import type { RunMember, Schedule } from './api';
import { type DirectionResult, type Loss, type PairResult, pairResults } from './pairs';
import { candidateText, type LinkDiag, noPathCauses, pathNotes, pathText, type Side } from './rtc-diag';
import { Dir } from '@/components/dir';
import type { RunData } from './run-data';
import { distinctNames } from './summary';
import { parseAgent } from './ua';

const ms = (v: number | undefined): string => (v === undefined ? '—' : formatNumber(v, v < 10 ? 1 : 0));

function lossText(l: Loss | undefined): string {
  if (l === undefined) return '?';
  return l.lost === 0 ? '0 %' : formatPercent(l.lost / l.sent);
}

function side(m: RunMember | undefined, id: string, diag: LinkDiag | undefined): Side {
  const agent = parseAgent(m?.ua ?? '', false);
  return {
    name: m?.name ?? id,
    wifi: m?.link === undefined || m.link === null ? undefined : m.link.kind === 'wifi',
    browser: agent.browser ?? '',
    os: agent.os ?? '',
    diag,
  };
}

function Cell({ d, pair, onWhy }: { d: DirectionResult; pair: PairResult; onWhy: (pair: PairResult) => void }): ReactElement {
  if (!pair.probe.opened && !pair.bulk.opened) {
    return (
      <span className="flex flex-col items-start gap-1">
        <span className="inline-flex items-center gap-1.5 font-medium text-warning">
          <TriangleAlertIcon className="size-3.5" /> {tx('test-bench', 'pair.cell.noPath')}
        </span>
        <Button
          type="button"
          variant="link"
          size="sm"
          className="h-auto p-0 text-xs"
          onClick={() => {
            onWhy(pair);
          }}
        >
          {tx('test-bench', 'pair.whatHappened')}
        </Button>
      </span>
    );
  }
  if (d.phases === 0) return <span className="text-xs text-muted-foreground">{tx('test-bench', 'pair.notSent')}</span>;
  const tp = d.throughput;
  return (
    <span className="flex flex-col gap-0.5">
      <span className="text-base font-semibold tracking-tight tabular">
        {tp === undefined ? (pair.bulk.opened ? '0' : '—') : formatNumber(tp.mbit, tp.mbit < 10 ? 1 : 0)}{' '}
        <span className="text-xs font-normal text-muted-foreground">Mbit/s</span>
      </span>
      {d.rtt.sent > 0 && (
        <span className="text-xs text-muted-foreground tabular">
          <T ns="test-bench" k="pairMatrix.rTTMs" values={{ value: ms(d.rtt.median), value2: ms(d.rtt.p95) }} />
        </span>
      )}
      {(d.loss !== undefined || d.lossBack !== undefined) && (
        <span
          className={cn(
            'text-xs tabular',
            (d.loss?.lost ?? 0) + (d.lossBack?.lost ?? 0) > 0 ? 'text-warning' : 'text-muted-foreground',
          )}
        >
          <T ns="test-bench" k="pairMatrix.lostThereBack" values={{ value: lossText(d.loss), value2: lossText(d.lossBack) }} />
        </span>
      )}
      {!pair.bulk.opened && <span className="text-xs text-warning">{tx('test-bench', 'pair.bulkClosed')}</span>}
    </span>
  );
}

function candidatesText(r: Record<string, number>): string {
  const entries = Object.entries(r);
  if (entries.length === 0) return tx('test-bench', 'check.drops.value.none');
  return entries.map(([k, n]) => `${candidateText(k)}${n > 1 ? ` ×${String(n)}` : ''}`).join(', ');
}

function DiagColumn({ s }: { s: Side }): ReactElement {
  const d = s.diag;
  return (
    <div className="flex min-w-0 flex-col gap-1.5 border-t pt-3 text-xs">
      <span className="text-sm font-medium">{s.name}</span>
      {d === undefined ? (
        <span className="text-muted-foreground">{tx('test-bench', 'pair.diag.nothing')}</span>
      ) : (
        <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
          <dt className="text-muted-foreground">{tx('test-bench', 'pair.diag.signalling')}</dt>
          <dd>
            {d.offerer ? tx('test-bench', 'pairMatrix.madeTheOffer') : tx('test-bench', 'pairMatrix.answers')};{' '}
            {d.offerer ? tx('test-bench', 'pairMatrix.offer') : tx('test-bench', 'pairMatrix.answer')}{' '}
            {d.sent ? tx('test-bench', 'pairMatrix.sent') : tx('test-bench', 'pairMatrix.notSent')};{' '}
            {d.offerer ? tx('test-bench', 'pairMatrix.answer') : tx('test-bench', 'pairMatrix.offer')}{' '}
            {d.got ? tx('test-bench', 'pairMatrix.arrived') : tx('test-bench', 'pairMatrix.neverCame')}
          </dd>
          <dt className="text-muted-foreground">{tx('test-bench', 'pair.diag.states')}</dt>
          <dd>
            {tx('test-bench', 'pairMatrix.connection')} {d.pc}
            {tx('test-bench', 'pairMatrix.iCE')} {d.ice}
            {tx('test-bench', 'pairMatrix.gathering')} {d.gathering}
            {d.dtls !== null && tx('test-bench', 'pairMatrix.dTLS', { dtls: d.dtls })}
          </dd>
          <dt className="text-muted-foreground">{tx('test-bench', 'pair.diag.local')}</dt>
          <dd className="break-words">{candidatesText(d.local)}</dd>
          <dt className="text-muted-foreground">{tx('test-bench', 'pair.diag.remote')}</dt>
          <dd className="break-words">{candidatesText(d.remote)}</dd>
          <dt className="text-muted-foreground">{tx('test-bench', 'verdict.checks')}</dt>
          <dd className="tabular">
            {String(d.requestsSent)} {tx('test-bench', 'pairMatrix.sent2')} {String(d.requestsReceived)}{' '}
            {tx('test-bench', 'pairMatrix.received')} {String(d.responsesReceived)} {tx('test-bench', 'pairMatrix.answered')}
            {Object.keys(d.pairs).length > 0 &&
              tx('test-bench', 'pairMatrix.pairs', {
                value: Object.entries(d.pairs)
                  .map(([k, n]) => `${String(n)} ${k}`)
                  .join(', '),
              })}
          </dd>
          {d.error !== null && (
            <>
              <dt className="text-muted-foreground">{tx('test-bench', 'pair.diag.error')}</dt>
              <dd className="break-words text-destructive">{d.error}</dd>
            </>
          )}
        </dl>
      )}
    </div>
  );
}

/** What a pair measured from x to y, whichever way round it was planned. */
function oneWay(pairs: readonly PairResult[], x: string, y: string): { pair: PairResult; d: DirectionResult } | undefined {
  for (const p of pairs) {
    if (p.a === x && p.b === y) return { pair: p, d: p.ab };
    if (p.a === y && p.b === x) return { pair: p, d: p.ba };
  }
  return undefined;
}

function linkKind(m: RunMember | undefined): string {
  const l = m?.link;
  return l === undefined || l === null
    ? ''
    : l.kind === 'wired'
      ? tx('test-bench', 'pair.link.wired')
      : `Wi-Fi${l.band === undefined || l.band === null ? '' : ` ${l.band} GHz`}`;
}

/** A row of the matrix: the device the figures are from. */
interface FromRow {
  id: string;
}

const heading = (title: string, note: string): ReactElement => (
  <span className="flex flex-col">
    <span>{title}</span>
    <span className="text-xs font-normal text-muted-foreground">{note}</span>
  </span>
);
// a matrix: no row stands out on hover, and nothing sorts
const stillRow = (): { className: string } => ({ className: 'hover:bg-transparent' });

/** Device to device: a matrix of what each planned pair measured, from (rows) to (columns), and why a pair found no path. */
export function PairMatrix({
  data,
  run,
  schedule,
  members,
}: {
  data: RunData;
  run: ReportRun;
  schedule: Schedule;
  members: readonly RunMember[];
}): ReactElement | null {
  const end = run.ended?.at ?? run.end;
  const pairs = useMemo(
    () => pairResults(run.t0, end, schedule.phases, data.records),
    [run.t0, end, schedule.phases, data.records],
  );
  const [why, setWhy] = useState<PairResult>();
  const byId = useMemo(() => new Map(members.map((m) => [m.id, m])), [members]);
  const ids = useMemo(() => [...new Set(pairs.flatMap((p) => [p.a, p.b]))], [pairs]);
  const name = useCallback((id: string): string => byId.get(id)?.name ?? id, [byId]);
  const columns = useMemo((): readonly Column<FromRow>[] => {
    const labels = distinctNames(members);
    return [
      {
        label: tx('test-bench', 'pairMatrix.fromRowsToColumns'),
        header: heading(tx('test-bench', 'pair.from'), tx('test-bench', 'pair.to')),
        cell: (r) => name(r.id),
        className: 'w-32 font-medium',
      },
      ...ids.map((y): Column<FromRow> => ({
        label: labels.get(y) ?? y,
        header: heading(name(y), linkKind(byId.get(y))),
        cell: (r) => {
          // the diagonal, a device to itself, muted all over its cell
          if (r.id === y) return <span aria-hidden="true" className="absolute inset-0 bg-muted/30" />;
          const f = oneWay(pairs, r.id, y);
          return f === undefined ? (
            <span className="text-muted-foreground">—</span>
          ) : (
            <Cell d={f.d} pair={f.pair} onWhy={setWhy} />
          );
        },
        className: 'relative align-top',
      })),
    ];
  }, [pairs, members, byId, ids, name]);
  if (pairs.length === 0) return null;
  // a card a device when narrow: each pair it sent to, "Mac → PC" over the figures
  const fromCard = (r: FromRow): ReactElement => (
    <div className="flex flex-col divide-y text-sm">
      {ids.flatMap((y) => {
        const f = r.id === y ? undefined : oneWay(pairs, r.id, y);
        if (f === undefined) return [];
        return [
          <div key={y} className="flex flex-col gap-1.5 px-4 py-3">
            <span className="inline-flex flex-wrap items-center gap-1 font-medium">
              {name(r.id)} <Dir d="to" /> {name(y)}
            </span>
            <Cell d={f.d} pair={f.pair} onWhy={setWhy} />
          </div>,
        ];
      })}
    </div>
  );
  const whyA = why === undefined ? undefined : side(byId.get(why.a), why.a, why.probe.a ?? why.bulk.a);
  const whyB = why === undefined ? undefined : side(byId.get(why.b), why.b, why.probe.b ?? why.bulk.b);
  return (
    <section className="flex flex-col gap-3">
      <h3 className="text-sm font-semibold">{tx('test-bench', 'phase.d2d')}</h3>
      <DataTable
        label={tx('test-bench', 'phase.d2d')}
        columns={columns}
        rows={ids.map((id) => ({ id }))}
        rowKey={(r) => r.id}
        empty={tx('test-bench', 'empty.NoPairsWerePlanned')}
        framed={false}
        rowProps={stillRow}
        card={fromCard}
      />
      <ul className="flex flex-col gap-1.5 text-xs text-muted-foreground">
        {pairs.map((p) => {
          const opened = p.probe.opened || p.bulk.opened;
          const notes = pathNotes(p.probe.path ?? p.bulk.path);
          return (
            <li key={`${p.a}-${p.b}`} className="flex flex-col gap-0.5">
              <span className="tabular">
                <span className="inline-flex items-center gap-1 font-medium text-foreground">
                  {name(p.a)} <Dir d="between" /> {name(p.b)}
                </span>
                {opened ? (
                  <>
                    {(p.probe.path ?? p.bulk.path) !== null && ` · ${pathText(p.probe.path ?? p.bulk.path)}`}
                    {p.probe.ms !== undefined &&
                      tx('test-bench', 'pairMatrix.connectedInS', { value: formatNumber(p.probe.ms / 1000, 1) })}
                    {p.quiet.sent > 0 &&
                      tx('test-bench', 'pairMatrix.rTTAtRestMs', { value: ms(p.quiet.median), value2: ms(p.quiet.p95) })}
                    {(p.loss.ab !== undefined || p.loss.ba !== undefined) &&
                      tx('test-bench', 'pairMatrix.lostOverTheRunFromFrom', {
                        value: lossText(p.loss.ab),
                        value2: name(p.a),
                        value3: lossText(p.loss.ba),
                        value4: name(p.b),
                      })}
                    {(p.probe.dropped || p.bulk.dropped) && (
                      <span className="text-warning"> {tx('test-bench', 'pairMatrix.theConnectionDroppedDuringTheRun')}</span>
                    )}
                  </>
                ) : (
                  tx('test-bench', 'pairMatrix.noDirectPath')
                )}
              </span>
              {notes.map((n) => (
                <span key={n} className="text-warning">
                  {n}
                </span>
              ))}
            </li>
          );
        })}
      </ul>
      <p className="max-w-prose text-xs text-muted-foreground">{tx('test-bench', 'pair.about')}</p>
      <Dialog
        open={why !== undefined}
        onOpenChange={(open) => {
          if (!open) setWhy(undefined);
        }}
      >
        <DialogContent className="sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle>
              {tx('test-bench', 'pairMatrix.noDirectPath2')} {whyA?.name ?? ''} {tx('test-bench', 'dir.between')}{' '}
              {whyB?.name ?? ''}
            </DialogTitle>
            <DialogDescription>{tx('test-bench', 'pair.why.description')}</DialogDescription>
          </DialogHeader>
          {whyA !== undefined && whyB !== undefined && (
            <div className="flex flex-col gap-4">
              <div className="flex flex-col gap-1.5">
                <span className="text-sm font-medium">{tx('test-bench', 'pair.why.reasons')}</span>
                <ul className="flex list-disc flex-col gap-1 pl-5 text-sm">
                  {noPathCauses(whyA, whyB).map((c) => (
                    <li key={c}>{c}</li>
                  ))}
                </ul>
              </div>
              <div className="grid gap-3 sm:grid-cols-2">
                <DiagColumn s={whyA} />
                <DiagColumn s={whyB} />
              </div>
              <p className="text-xs text-muted-foreground">{tx('test-bench', 'pair.why.candidates')}</p>
            </div>
          )}
        </DialogContent>
      </Dialog>
    </section>
  );
}
