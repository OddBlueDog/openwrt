// The save bar with a review of the draft: what's wrong and where, what
// changes, and the UCI changes a save makes. Smart Queue's and Traffic
// priorities' pages use it.
import { evaluate } from '@tanstack/react-form';
import { type ReactElement, type ReactNode, useMemo, useState } from 'react';
import { FormSaveBar } from '@/components/form';
import { Button } from '@/components/ui/button';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import type { Change } from '@/lib/api/uci';
import type { SettingsForm } from '@/lib/form/use-settings-form';

function describe(value: unknown): string {
  return Array.isArray(value)
    ? String(value.length) + ' items'
    : typeof value === 'boolean'
      ? value
        ? 'On'
        : 'Off'
      : typeof value === 'string' && value !== ''
        ? value
        : '—';
}

interface Props<T extends object, E extends keyof T & string> {
  settings: SettingsForm<T>;
  values: T;
  saved: T;
  /** what each field is called */
  labels: Record<keyof T & string, string>;
  errors: Partial<Record<E, string>>;
  busy: boolean;
  /** what stops a save besides the fields' errors */
  problem: string | undefined;
  /** the draft can't be saved as it is: `issues` says why */
  blocked?: boolean;
  issues?: (close: () => void) => ReactNode;
  /** what else a save does */
  effects?: ReactNode;
  changes: () => Change[];
  reveal: (field: E) => void;
  discard: () => void;
}

export function ReviewSave<T extends object, E extends keyof T & string>({
  settings,
  values,
  saved,
  labels,
  errors,
  busy,
  problem,
  blocked = false,
  issues,
  effects,
  changes,
  reveal,
  discard,
}: Props<T, E>): ReactElement | null {
  const [review, open] = useState(false);
  const [showChanges, setShowChanges] = useState(false);
  const edited = useMemo(
    () => (Object.keys(labels) as (keyof T & string)[]).filter((key) => !evaluate(values[key], saved[key])),
    [labels, values, saved],
  );
  const fields = Object.keys(errors) as E[];
  const invalid = fields.length > 0 || problem !== undefined || blocked;
  const action = invalid ? 'Review issues' : 'Review changes';
  const planned = review && showChanges && !invalid ? changes() : [];
  const closeReview = () => {
    setShowChanges(false);
    open(false);
  };
  if (!settings.dirty && !busy) return null;
  return (
    <>
      <FormSaveBar
        settings={{ ...settings, invalid, discard }}
        busy={busy}
        extra={
          <Button
            type="button"
            size="sm"
            variant="outline"
            className="max-sm:-mx-1 max-sm:px-1.5 max-sm:text-xs"
            aria-label={action}
            disabled={busy}
            onClick={() => {
              open(true);
            }}
          >
            <span className="sm:hidden">{invalid ? 'Issues' : 'Review'}</span>
            <span className="hidden sm:inline">{action}</span>
          </Button>
        }
      />
      {review && (
        <Sheet
          open
          onOpenChange={(next) => {
            if (!next) closeReview();
            else open(true);
          }}
        >
          <SheetContent>
            <div className="grid min-w-0 auto-rows-max grid-cols-1 gap-4 overflow-y-auto p-5 text-sm wrap-anywhere">
              <SheetTitle>{action}</SheetTitle>
              <SheetDescription>Your draft stays here until you save or discard it.</SheetDescription>
              {problem !== undefined && <p className="text-destructive">{problem}</p>}
              {issues?.(closeReview)}
              {fields.map((field) => (
                <section key={field}>
                  <h3 className="font-medium">{labels[field]}</h3>
                  <p>{errors[field]}</p>
                  <Button
                    variant="link"
                    className="min-h-10"
                    type="button"
                    onClick={() => {
                      closeReview();
                      reveal(field);
                    }}
                  >
                    Review {labels[field].toLowerCase()}
                  </Button>
                </section>
              ))}
              <h3 className="font-semibold">After saving</h3>
              <ul className="divide-y">
                {edited.map((key) => (
                  <li key={key} className="flex flex-wrap justify-between gap-x-2 py-2">
                    <span>{labels[key]}</span>
                    <span className="text-muted-foreground">
                      {describe(saved[key])} → {describe(values[key])}
                      {Array.isArray(values[key]) ? ' · edited' : ''}
                    </span>
                  </li>
                ))}
              </ul>
              {effects}
              {!invalid && (
                <details
                  open={showChanges}
                  onToggle={(e) => {
                    setShowChanges(e.currentTarget.open);
                  }}
                >
                  <summary className="cursor-pointer py-2 font-medium">UCI changes in apply order</summary>
                  {showChanges && (
                    <ol className="grid gap-3">
                      {planned.map((change, i) => (
                        <li key={i}>
                          <pre className="font-mono text-xs whitespace-pre-wrap">{JSON.stringify(change, null, 2)}</pre>
                        </li>
                      ))}
                    </ol>
                  )}
                </details>
              )}
              <Button type="button" variant="outline" onClick={closeReview}>
                Back to draft
              </Button>
            </div>
          </SheetContent>
        </Sheet>
      )}
    </>
  );
}
