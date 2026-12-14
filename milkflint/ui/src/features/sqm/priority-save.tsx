import { evaluate } from '@tanstack/react-form';
import { type ReactElement, useMemo, useState } from 'react';
import { FormSaveBar } from '@/components/form';
import { Button } from '@/components/ui/button';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import type { SettingsForm } from '@/lib/form/use-settings-form';
import type { Change } from '@/lib/api/uci';
import type { SqmErrors, SqmForm } from './model';
import { omittedFields } from './priority-context';
import { prioritiesField } from './priorities';

const labels: Record<keyof SqmForm, string> = {
  automatic: 'Automatic priorities',
  custom: 'Custom rules',
  rules: 'Priority rules',
  presets: 'Application presets',
  p2p: 'P2P transfers',
  downloads: 'Large downloads',
  p2pPeers: 'Peers in a swarm',
  p2pMinMbit: 'Minimum swarm speed',
  trustDevices: 'Device trust',
  trustExceptions: 'Trust exceptions',
  watchPriority: 'Priority alerts',
  repair: 'Repair queue settings',
  enabled: 'Smart Queue',
  section: 'Queue section',
  device: 'Internet device',
  downloadMbit: 'Download limit',
  uploadMbit: 'Upload limit',
  prioritise: 'Queue mode',
  link: 'Connection type',
  latency: 'Latency target',
  uploadMemory: 'Upload memory',
  ackFilter: 'ACK filter',
  perDevice: 'Fair share per device',
  multiQueue: 'Multi-queue',
  restoreDscp: 'Reply restoration',
  offloadOff: 'Turn off hardware offloading',
  rttTrack: 'Round-trip measurement',
  rwndClamp: 'Download allowance',
};
function describe(value: SqmForm[keyof SqmForm]): string {
  return Array.isArray(value)
    ? String(value.length) + ' items'
    : typeof value === 'boolean'
      ? value
        ? 'On'
        : 'Off'
      : (value ?? '—');
}

interface Props {
  settings: SettingsForm<SqmForm>;
  values: SqmForm;
  saved: SqmForm;
  errors: SqmErrors;
  busy: boolean;
  problem: string | undefined;
  changes: () => Change[];
  reveal: (field: keyof SqmErrors) => void;
  discard: () => void;
  wed: boolean;
}

export function PrioritySave({
  settings,
  values,
  saved,
  errors,
  busy,
  problem,
  changes,
  reveal,
  discard,
  wed,
}: Props): ReactElement | null {
  const [review, open] = useState(false);
  const [showChanges, setShowChanges] = useState(false);
  const { form } = settings;
  const omitted = useMemo(() => omittedFields(values, saved), [values, saved]);
  const edited = useMemo(
    () => (Object.keys(labels) as (keyof SqmForm)[]).filter((key) => !evaluate(values[key], saved[key])),
    [values, saved],
  );
  const fields = Object.keys(errors) as (keyof SqmErrors)[];
  const tabs = [false, true].flatMap((priority) => {
    const count = fields.filter((key) => prioritiesField(key) === priority).length;
    return count > 0 || edited.some((key) => prioritiesField(key) === priority)
      ? [(priority ? 'Traffic priorities' : 'Your line') + (count > 0 ? ' (' + String(count) + ')' : '')]
      : [];
  });
  const invalid = fields.length > 0 || problem !== undefined || omitted.length > 0;
  const bothOff = !values.custom && !values.automatic;
  const managed = !bothOff && (!(saved.custom || saved.automatic) || values.repair);
  const leaving = bothOff && (saved.custom || saved.automatic);
  const automatic = omitted.some((key) => ['p2p', 'downloads', 'p2pMinMbit', 'p2pPeers'].includes(key));
  const action = invalid ? 'Review issues' : 'Review changes';
  const planned = useMemo(
    () => (review && showChanges && !invalid ? changes() : []),
    // Recompute only when the review diff is expanded and draft/saved/WED inputs change.
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `changes` closes over `data`/`wed` and runs on `values`
    [review, showChanges, invalid, values, saved, wed],
  );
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
          <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 max-sm:-mx-1">
            <span className="hidden text-xs text-muted-foreground sm:inline">{tabs.join(' · ')}</span>
            <Button
              type="button"
              size="sm"
              variant="outline"
              className="max-sm:px-1.5 max-sm:text-xs"
              aria-label={action}
              disabled={busy}
              onClick={() => {
                open(true);
              }}
            >
              <span className="sm:hidden">{invalid ? 'Issues' : 'Review'}</span>
              <span className="hidden sm:inline">{action}</span>
            </Button>
          </div>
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
              <SheetDescription>
                One save applies both Smart Queue tabs. Your draft stays here until you save or discard it.
              </SheetDescription>
              {problem !== undefined && <p className="text-destructive">{problem}</p>}
              {omitted.length > 0 && (
                <section className="grid gap-2">
                  <h3 className="font-semibold">Pausing would leave these edits unsaved</h3>
                  <p>
                    {omitted.map((k) => labels[k]).join(', ')}. Keep editing turns the relevant switch back on in this draft.
                    Discarding only these edits keeps the saved settings for later.
                  </p>
                  <div className="flex flex-wrap gap-2">
                    <Button
                      type="button"
                      variant="outline"
                      onClick={() => {
                        if (automatic) form.setFieldValue('automatic', true);
                        if (bothOff && (!automatic || omitted.some((k) => k === 'rules' || k === 'presets')))
                          form.setFieldValue('custom', true);
                        open(false);
                        setShowChanges(false);
                      }}
                    >
                      Keep editing
                    </Button>
                    <Button
                      type="button"
                      variant="outline"
                      className="h-auto min-h-9 max-w-full whitespace-normal"
                      onClick={() => {
                        for (const key of omitted) form.setFieldValue(key, saved[key]);
                        closeReview();
                      }}
                    >
                      Discard these edits and pause
                    </Button>
                  </div>
                </section>
              )}
              {fields.map((field) => (
                <section key={field}>
                  <h3 className="font-medium">
                    {prioritiesField(field) ? 'Traffic priorities' : 'Your line'} · {labels[field]}
                  </h3>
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
              {managed && (
                <p>
                  Installs CAKE Diffserv4 on upload and download, enables download wash and restores marks on replies. Later LuCI
                  changes can affect these settings.
                </p>
              )}
              {leaving && (
                <p>
                  Pauses classification and restores the queue settings still managed by traffic priorities. Saved rules and
                  presets stay available.
                </p>
              )}
              {wed && (
                <p>
                  Turning off WED also restores previously enabled queues and remembered firewall offload settings. Device limits
                  apply again. Restart the router for the Wi-Fi driver change.
                </p>
              )}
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
