import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { ChevronDownIcon, RotateCcwIcon, SlidersHorizontalIcon } from 'lucide-react';
import { type ReactElement, useId, useState } from 'react';
import { NumberInput } from '@/components/number-input';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Label } from '@/components/ui/label';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { cn } from '@/lib/utils';
import {
  type Check,
  defaultThresholds,
  type Status,
  THRESHOLDS,
  type ThresholdDef,
  type ThresholdKey,
  thresholdKeys,
  type Thresholds,
} from './checks';
import { Arrowed } from '@/components/dir';
import { saveThresholds, useThresholds } from './thresholds';

// ---- The panel ----

function ThresholdRow({ k, t }: { k: ThresholdKey; t: Thresholds }): ReactElement {
  const d: ThresholdDef = THRESHOLDS[k];
  const level = t[k];
  const word = d.better === 'lower' ? tx('test-bench', 'verdict.upTo') : tx('test-bench', 'verdict.atLeast');
  const set = (part: 'pass' | 'warn', v: number): void => {
    saveThresholds({ ...t, [k]: { ...level, [part]: v } });
  };
  const wrongWay = level.warn !== null && (d.better === 'lower' ? level.warn < level.pass : level.warn > level.pass);
  return (
    <div className="flex flex-col gap-2 border-b py-3 last:border-b-0">
      <span className="text-sm font-medium">{d.label}</span>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-sm">
        <span className="flex items-center gap-2">
          <Label htmlFor={`th-${k}-pass`} className="font-normal text-muted-foreground">
            <T ns="test-bench" k="verdict.pass" values={{ word }} />
          </Label>
          <NumberInput
            id={`th-${k}-pass`}
            value={level.pass}
            step={d.step}
            className="h-8 w-24 tabular"
            onChange={(v) => {
              set('pass', v);
            }}
          />
          <span className="text-xs text-muted-foreground">{d.unit}</span>
        </span>
        {level.warn !== null && (
          <span className="flex items-center gap-2">
            <Label htmlFor={`th-${k}-warn`} className="font-normal text-muted-foreground">
              <T ns="test-bench" k="verdict.warn" values={{ word }} />
            </Label>
            <NumberInput
              id={`th-${k}-warn`}
              value={level.warn}
              step={d.step}
              className="h-8 w-24 tabular"
              onChange={(v) => {
                set('warn', v);
              }}
            />
            <span className="text-xs text-muted-foreground">{d.unit}</span>
          </span>
        )}
      </div>
      {d.warn === undefined && <span className="text-xs text-muted-foreground">{tx('test-bench', 'verdict.onlyNoted')}</span>}
      {wrongWay && <span className="text-xs text-warning">{tx('test-bench', 'verdict.wrongWay')}</span>}
    </div>
  );
}

export function ThresholdsSheet({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }): ReactElement {
  const t = useThresholds();
  const changed = thresholdKeys.some(
    (k) => t[k].pass !== defaultThresholds()[k].pass || t[k].warn !== defaultThresholds()[k].warn,
  );
  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent>
        <div className="flex flex-col gap-1 border-b px-5 py-4 pr-12">
          <SheetTitle>{tx('test-bench', 'thresholds.title')}</SheetTitle>
          <SheetDescription>{tx('test-bench', 'thresholds.description')}</SheetDescription>
        </div>
        <div className="flex-1 overflow-y-auto px-5">
          {thresholdKeys.map((k) => (
            <ThresholdRow key={k} k={k} t={t} />
          ))}
        </div>
        <div className="flex justify-end border-t px-5 py-3">
          <Button
            type="button"
            variant="outline"
            disabled={!changed}
            onClick={() => {
              saveThresholds(undefined);
            }}
          >
            <RotateCcwIcon /> {tx('test-bench', 'thresholds.reset')}
          </Button>
        </div>
      </SheetContent>
    </Sheet>
  );
}

// ---- The verdicts ----

/** A check's outcome in the interface's status words: a badge with a dot, never colour alone. */
const statusLook: Record<
  Status,
  { text: string; variant: 'success' | 'warning' | 'destructive' | 'info' | 'outline'; tone: string }
> = {
  pass: {
    get text(): string {
      return tx('test-bench', 'verdict.status.pass');
    },
    variant: 'success',
    tone: 'text-success',
  },
  warn: {
    get text(): string {
      return tx('test-bench', 'verdict.status.warn');
    },
    variant: 'warning',
    tone: 'text-warning',
  },
  fail: {
    get text(): string {
      return tx('test-bench', 'verdict.status.fail');
    },
    variant: 'destructive',
    tone: 'text-destructive',
  },
  info: {
    get text(): string {
      return tx('test-bench', 'verdict.status.info');
    },
    variant: 'info',
    tone: 'text-info',
  },
  skip: {
    get text(): string {
      return tx('test-bench', 'verdict.status.skip');
    },
    variant: 'outline',
    tone: 'text-muted-foreground',
  },
};

export function StatusBadge({ status, children }: { status: Status; children?: string }): ReactElement {
  const look = statusLook[status];
  return <Badge variant={look.variant}>{children ?? look.text}</Badge>;
}

const counted: Record<Status, (n: number) => string> = {
  fail: (count) => tx('test-bench', 'verdict.countFailed', { count }),
  warn: (count) => tx('test-bench', 'verdict.countWarnings', { count }),
  pass: (count) => tx('test-bench', 'verdict.countPassed', { count }),
  info: (count) => tx('test-bench', 'verdict.countNotes', { count }),
  skip: (count) => `${String(count)} ${tx('test-bench', 'verdict.notMeasured')}`,
};

function CheckRow({ c }: { c: Check }): ReactElement {
  const look = statusLook[c.status];
  const [open, setOpen] = useState(false);
  const more = c.notes.length > 0 || c.status !== 'skip';
  const panel = useId();
  return (
    <li className="flex flex-col gap-1 py-3">
      <div className="flex items-start justify-between gap-3">
        <span className="text-sm font-medium">{c.title}</span>
        <StatusBadge status={c.status} />
      </div>
      <div className="flex flex-col gap-1 sm:flex-row sm:items-baseline sm:justify-between sm:gap-6">
        <span className="text-xs text-muted-foreground">
          {c.detail}
          {more && (
            <>
              {' '}
              <button
                type="button"
                aria-expanded={open}
                aria-controls={panel}
                onClick={() => {
                  setOpen((o) => !o);
                }}
                className="inline-flex cursor-pointer items-center gap-0.5 rounded-sm font-medium link"
              >
                {tx('test-bench', 'verdict.why')}
                <ChevronDownIcon className={cn('size-3 transition-transform duration-fast', open && 'rotate-180')} />
              </button>
            </>
          )}
        </span>
        {c.value !== undefined && (
          <span
            className={cn(
              'text-sm font-medium tabular sm:max-w-[45%] sm:shrink-0 sm:text-right',
              c.status === 'skip' ? 'text-muted-foreground' : look.tone,
            )}
          >
            <Arrowed text={c.value} />
          </span>
        )}
      </div>
      {more && (
        <div id={panel} hidden={!open} className="mt-1 max-w-prose rounded-md bg-muted px-3 py-2 text-xs text-foreground">
          {c.notes.length > 0 && (
            <ul className="mb-1.5 flex list-disc flex-col gap-0.5 pl-4">
              {c.notes.map((n) => (
                <li key={n}>{n}</li>
              ))}
            </ul>
          )}
          <p className="text-muted-foreground">{c.why}</p>
        </div>
      )}
    </li>
  );
}

/** Every check in the report's order, how many came out each way, and the thresholds behind them. */
export function Verdict({ checks }: { checks: readonly Check[] }): ReactElement {
  const [open, setOpen] = useState(false);
  const heading = useId();
  const counts = (['fail', 'warn', 'pass', 'info', 'skip'] as const)
    .map((s) => ({ s, n: checks.filter((c) => c.status === s).length }))
    .filter((x) => x.n > 0);
  return (
    <section className="flex flex-col gap-3" aria-labelledby={heading}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <h3 id={heading} className="mr-1 text-sm font-semibold">
            {tx('test-bench', 'verdict.checks')}
          </h3>
          {counts.map(({ s, n }) => (
            <StatusBadge key={s} status={s}>
              {counted[s](n)}
            </StatusBadge>
          ))}
        </div>
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() => {
            setOpen(true);
          }}
        >
          <SlidersHorizontalIcon /> {tx('test-bench', 'thresholds.title')}
        </Button>
      </div>
      <ul className="divide-y border-y">
        {checks.map((c) => (
          <CheckRow key={c.id} c={c} />
        ))}
      </ul>
      <ThresholdsSheet open={open} onOpenChange={setOpen} />
    </section>
  );
}
