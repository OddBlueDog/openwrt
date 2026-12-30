import { tx } from '@/i18n/core';
// What's on its way: a file from this device, a release from GitHub, the
// router's look at the image, and the chosen packages with how each got on.
import { LoaderCircleIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Progress } from '@/components/ui/progress';
import { formatBytes } from '@/lib/format';
import { reasonText, type Transfer } from './model';
import { type Progressing, Said, StateIcon } from './parts';

/** A name, how far it has got, and the bar. */
function Bar({ name, right, value, label }: { name: string; right: string; value: number; label: string }): ReactElement {
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-0.5 text-sm">
        <span className="min-w-0 font-medium break-all">{name}</span>
        <span className="text-muted-foreground tabular">{right}</span>
      </div>
      <Progress value={value} aria-label={label} />
    </div>
  );
}

const share = (part: number, whole: number): number => (whole === 0 ? 0 : (part / whole) * 100);

export function Uploading({ name, progress }: { name: string; progress: number }): ReactElement {
  return (
    <Bar
      name={name}
      right={`${String(Math.round(progress * 100))}%`}
      value={progress * 100}
      label={tx('upgrade', 'uploadProgress')}
    />
  );
}

export function FetchingRelease({ transfer }: { transfer: Transfer | null }): ReactElement {
  const { version, received, total } = transfer ?? { version: null, received: 0, total: 0 };
  return (
    <Bar
      name={version === null ? tx('upgrade', 'transfer.starting') : `MilkFlint ${version}`}
      right={tx('upgrade', 'transfer.byteCount', { received: formatBytes(received), total: formatBytes(total) })}
      value={share(received, total)}
      label={tx('upgrade', 'transfer.downloadProgress')}
    />
  );
}

/** The router's look at the image: two things, one after the other. */
export function Checking({ looked }: { looked: boolean }): ReactElement {
  const rows: { what: string; state: Progressing }[] = [
    { what: tx('upgrade', 'transfer.doesItFitThisRouterAndWhats'), state: looked ? 'done' : 'working' },
    { what: tx('upgrade', 'transfer.whichOfYourPackagesCanComeAlong'), state: looked ? 'working' : 'waiting' },
  ];
  return (
    <ul className="flex flex-col gap-2.5 text-sm">
      {rows.map((r) => (
        <li key={r.what} className="flex items-start gap-2.5">
          <StateIcon state={r.state} />
          <span className={r.state === 'waiting' ? 'text-muted-foreground' : 'font-medium'}>{r.what}</span>
        </li>
      ))}
    </ul>
  );
}

const loads: Record<Transfer['packages'][number]['state'], Progressing> = {
  waiting: 'waiting',
  loading: 'working',
  done: 'done',
  failed: 'failed',
};

/** The chosen packages, and why one didn't arrive. */
export function Loads({ transfer, kernel }: { transfer: Transfer; kernel: string | null | undefined }): ReactElement {
  return (
    <ul className="flex flex-col divide-y border-t text-sm">
      {transfer.packages.map((p) => (
        <li key={p.name} className="flex items-start gap-2.5 py-2.5 last:pb-0">
          <StateIcon
            state={loads[p.state]}
            words={{ working: tx('upgrade', 'transfer.downloading'), done: tx('upgrade', 'transfer.downloadedAndChecked') }}
          />
          <div className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className="font-medium break-all">{p.name}</span>
            {p.state === 'failed' && (
              <>
                <span className="text-muted-foreground">{reasonText(p.reason, kernel)}</span>
                <Said>{p.detail}</Said>
              </>
            )}
          </div>
        </li>
      ))}
    </ul>
  );
}

export function Downloading({ transfer, kernel }: { transfer: Transfer; kernel: string | null | undefined }): ReactElement {
  const done = transfer.packages.filter((p) => p.state === 'done').length;
  return (
    <div className="flex flex-col gap-4">
      <Bar
        name={tx('upgrade', 'transfer.packageCount', { done, count: transfer.packages.length })}
        right={tx('upgrade', 'transfer.byteCount', {
          received: formatBytes(transfer.received),
          total: formatBytes(transfer.total),
        })}
        value={share(transfer.received, transfer.total)}
        label={tx('upgrade', 'transfer.downloadProgress')}
      />
      <Loads transfer={transfer} kernel={kernel} />
    </div>
  );
}

/** A spinner before a button's words while it works. */
export function Spinner(): ReactElement {
  return <LoaderCircleIcon className="animate-spin" />;
}
