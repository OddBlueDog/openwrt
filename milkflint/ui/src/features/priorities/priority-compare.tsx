import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { type ReactElement, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { delayMs } from '../sqm/cake';
import type { PriorityData } from './model';
import { sideLabel, type ClassIndex, classNames, directions } from '../sqm/priority-classes';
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
      <summary className="cursor-pointer font-medium">{tx('priorities', 'priorityCompare.compareTwoRuns')}</summary>
      <div className="mt-2 grid gap-2 text-xs">
        <p>{tx('priorities', 'priorityCompare.changeOnlyTheRulesPriorityRepeatThe')}</p>
        <label htmlFor="watch-note">
          {tx('priorities', 'priorityCompare.workloadNotesForThisTab')}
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
          <T ns="priorities" k="priorityCompare.current" values={{ value: classNames[tin], settings }} />
        </p>
        {saved && (
          <>
            <p>
              <T
                ns="priorities"
                k="priorityCompare.retained"
                values={{ value: classNames[saved.tin], settings: saved.settings, note: saved.note }}
              />
            </p>
            {saved.evidence === evidence ? (
              <p>{tx('priorities', 'priorityCompare.startAnotherWatchToCompareItWith')}</p>
            ) : (
              directions.map((side) => {
                const a = saved.evidence[side],
                  b = evidence[side];
                const waits = comparableWaits(saved, current, side);
                const describe = (q: typeof a) =>
                  q
                    ? [
                        duration(q.seconds),
                        q.mode ?? tx('priorities', 'priorityCompare.unknown'),
                        rateText(q.limit),
                        tx('priorities', 'priorityCompare.queues', { count: q.queues }),
                        q.use === undefined ? '—' : utilisation(q.use),
                      ].join(' · ')
                    : tx('priorities', 'priorityActivity.unavailable');
                return (
                  <div key={side}>
                    <strong>{sideLabel(side)}</strong>
                    <p>
                      <T ns="priorities" k="priorityCompare.retained2" values={{ value: describe(a) }} />
                    </p>
                    <p>
                      <T ns="priorities" k="priorityCompare.current2" values={{ value: describe(b) }} />
                    </p>
                    <p>
                      {waits !== undefined
                        ? tx('priorities', 'priorityCompare.highestBusyAverage') +
                          delayMs(waits[0]) +
                          tx('priorities', 'priorityCompare.then') +
                          delayMs(waits[1])
                        : tx('priorities', 'priorityCompare.coverageOrConditionsDifferNoDelayComparison')}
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
            {saved ? tx('priorities', 'priorityCompare.replaceRetainedRun') : tx('priorities', 'priorityCompare.retainInThisTab')}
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
              {tx('priorities', 'priorityCompare.forgetRun')}
            </Button>
          )}
        </div>
      </div>
    </details>
  );
}
