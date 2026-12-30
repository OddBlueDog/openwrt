// A time limit as it stands, with its actions: time used and left, more of
// it, the count started again, and for a limit counted by sessions, one
// started or stopped. On the group's card and on Home.
import type { ReactElement } from 'react';
import { Button } from '@/components/ui/button';
import { Progress } from '@/components/ui/progress';
import { tx } from '@/i18n/core';
import { addTime, resetTime, setSession } from './api';
import { limitPercent, type LimitStatus, limitText } from './limits-model';
import type { Clock } from './model';

const MORE_MIN = 15;
const SESSION_MIN = 30;

export function LimitLine({
  target,
  name,
  limit,
  clock,
  busy,
  onRun,
}: {
  target: string;
  name: string;
  limit: LimitStatus;
  clock: Clock;
  busy: boolean;
  /** runs an action on the router; `done` says what came of it */
  onRun: (done: string, run: () => Promise<void>) => void;
}): ReactElement {
  const action = (label: string, done: string, run: () => Promise<void>): ReactElement => (
    <Button
      variant="outline"
      size="sm"
      className="h-9"
      disabled={busy}
      aria-label={tx('device-control', 'card.actionNamed', { action: label, name })}
      onClick={() => {
        onRun(done, run);
      }}
    >
      {label}
    </Button>
  );
  return (
    <div className="grid gap-1.5">
      <p className="text-sm tabular">{limitText(limit, clock)}</p>
      <Progress value={limitPercent(limit)} aria-label={tx('device-control', 'limit.action.progress', { name })} />
      <div className="flex flex-wrap gap-2">
        {limit.sessions &&
          (limit.session === 0
            ? limit.left > 0 &&
              action(tx('device-control', 'limit.action.start'), tx('device-control', 'limit.done.start', { name }), () =>
                setSession(target, SESSION_MIN),
              )
            : action(tx('device-control', 'limit.action.stop'), tx('device-control', 'limit.done.stop', { name }), () =>
                setSession(target, 0),
              ))}
        {action(tx('device-control', 'limit.action.more'), tx('device-control', 'limit.done.more', { name }), () =>
          addTime(target, MORE_MIN),
        )}
        {action(tx('device-control', 'limit.action.reset'), tx('device-control', 'limit.done.reset', { name }), () =>
          resetTime(target),
        )}
      </div>
    </div>
  );
}
