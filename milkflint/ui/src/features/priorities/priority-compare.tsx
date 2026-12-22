import { type ReactElement, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { delayMs } from '../sqm/cake';
import type { PriorityData } from './model';
import { type ClassIndex, classNames, directions } from '../sqm/priority-classes';
import { duration, rateText, utilisation } from '../sqm/priority-figures';
import type { Evidence } from './priority-watch';

import { comparisonSettings, comparableWaits, type SavedRun } from './priority-comparison';

export function Compare({
  data,
  tin,
  evidence,
  saved,
  keep,
}: {
  data: PriorityData;
  tin: ClassIndex;
  evidence: Evidence;
  saved: SavedRun | undefined;
  keep: (run: SavedRun | undefined) => void;
}): ReactElement {
  const [note, edit] = useState('');
  const settings = comparisonSettings(data);
  const current = { tin, evidence, note, settings };
  return (
    <details>
      <summary className="cursor-pointer font-medium">Compare two runs</summary>
      <div className="mt-2 grid gap-2 text-xs">
        <p>Change only the rule’s priority. Repeat the same task on the same device with a fresh connection after each save.</p>
        <label htmlFor="watch-note">
          Workload notes for this tab
          <Input
            id="watch-note"
            value={note}
            maxLength={160}
            onChange={(e) => {
              edit(e.target.value);
            }}
          />
        </label>
        <p>
          Current · {classNames[tin]} · {settings}
        </p>
        {saved && (
          <>
            <p>
              Retained · {classNames[saved.tin]} · {saved.settings} · {saved.note}
            </p>
            {saved.evidence === evidence ? (
              <p>Start another watch to compare it with this run.</p>
            ) : (
              directions.map((side) => {
                const a = saved.evidence[side],
                  b = evidence[side];
                const waits = comparableWaits(saved, current, side);
                const describe = (q: typeof a) =>
                  q
                    ? [
                        duration(q.seconds),
                        q.mode ?? 'Unknown',
                        rateText(q.limit),
                        String(q.queues) + ' queues',
                        q.use === undefined ? '—' : utilisation(q.use),
                      ].join(' · ')
                    : 'Unavailable';
                return (
                  <div key={side}>
                    <strong>{side}</strong>
                    <p>Retained · {describe(a)}</p>
                    <p>Current · {describe(b)}</p>
                    <p>
                      {waits !== undefined
                        ? 'Highest busy average · ' + delayMs(waits[0]) + ' then ' + delayMs(waits[1])
                        : 'Coverage or conditions differ. No delay comparison.'}
                    </p>
                  </div>
                );
              })
            )}
          </>
        )}
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => {
              keep(current);
            }}
          >
            {saved ? 'Replace retained run' : 'Retain in this tab'}
          </Button>
          {saved && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() => {
                keep(undefined);
              }}
            >
              Forget run
            </Button>
          )}
        </div>
      </div>
    </details>
  );
}
