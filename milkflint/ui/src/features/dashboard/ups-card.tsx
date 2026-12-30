// The UPS on Home: its battery and what the router runs from. One column:
// the figure and its state; two: a bar, and what's plugged into it. Its
// panel opens from here.
import type { ReactElement } from 'react';
import { Progress } from '@/components/ui/progress';
import { formatPercent } from '@/lib/format';
import type { UpsStatus } from '../ups/api';
import { timeLeft, upsFigures, upsState } from '../ups/model';
import { UpsButton } from '../ups/ups-button';
import { Figure, StateBadge, Widget } from './widget';

const barTone = { success: 'bg-success', warning: 'bg-warning', destructive: 'bg-destructive' } as const;

export function UpsCard({ status }: { status: UpsStatus }): ReactElement {
  const state = upsState(status);
  const left = timeLeft(status);
  // the rest is in the panel; time left is beside the state already while it counts
  const figures = upsFigures(status).filter((f) => f.id === 'load' || (f.id === 'runtime' && left === undefined));
  return (
    <Widget aside={<UpsButton status={status} />}>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 px-5">
        {status.charge !== null && (
          <span className="text-xl font-semibold tracking-tight tabular">{formatPercent(status.charge / 100)}</span>
        )}
        <StateBadge tone={state.tone}>{state.label}</StateBadge>
        {left !== undefined && <span className="text-sm text-muted-foreground tabular">{left}</span>}
      </div>
      {status.charge !== null && (
        <div data-fit className="px-5">
          <Progress value={status.charge} aria-hidden="true" indicatorClassName={barTone[state.tone]} />
        </div>
      )}
      {figures.length > 0 && (
        <dl className="mt-auto flex flex-wrap gap-x-6 gap-y-2 px-5">
          {figures.map((f) => (
            <Figure key={f.id} label={f.label} value={f.value} fit={1} />
          ))}
        </dl>
      )}
    </Widget>
  );
}
