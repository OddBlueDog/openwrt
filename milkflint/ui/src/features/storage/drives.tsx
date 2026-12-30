import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The drives plugged in, live: each one's name, format, size and how full it
// is, whether it's read-only and why, and Safely remove (unmounted and
// powered down, then it can be unplugged). A drive in a format the router
// can't read says so, and that a computer can format it as exFAT. The page
// never formats or erases a drive.
import { CircleCheckIcon, HardDriveIcon, TriangleAlertIcon, UsbIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Progress } from '@/components/ui/progress';
import { formatBytes } from '@/lib/format';
import { type Drive, formatName } from './model';
import { useEjectDrive } from './queries';

function why(d: Drive): string | undefined {
  switch (d.reason) {
    case 'windows':
      return tx('storage', 'drives.readOnlyWindowsDidntFinishWithIt');
    case 'errors':
      return tx('storage', 'drives.readOnlyTheRouterFoundErrorsOn');
    case 'unknown':
      return tx('storage', 'drives.theRouterCantReadThisFormatIt');
    case null:
      return d.readonly ? tx('storage', 'drives.readOnlySentence') : undefined;
  }
}

function DriveRow({ drive, busy, onEject }: { drive: Drive; busy: boolean; onEject: () => void }): ReactElement {
  const { used, free } = drive;
  const total = used !== null && free !== null ? used + free : null;
  const note = why(drive);
  return (
    <li className="flex flex-col gap-3 py-4 first:pt-0 last:pb-0 sm:flex-row sm:items-start sm:justify-between">
      <div className="flex min-w-0 flex-1 flex-col gap-1.5">
        <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
          <HardDriveIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
          <span className="min-w-0 truncate font-medium">{drive.name}</span>
          <span className="text-sm text-muted-foreground">
            {formatName(drive.fs)} · {formatBytes(drive.size)}
          </span>
          {drive.readonly && <Badge variant="warning">{tx('storage', 'drives.readOnly')}</Badge>}
          {drive.reason === 'unknown' && <Badge variant="secondary">{tx('storage', 'drives.notReadable')}</Badge>}
        </div>
        {total !== null && used !== null && free !== null && (
          <div className="flex max-w-md flex-col gap-1">
            <Progress
              value={total === 0 ? 0 : (used / total) * 100}
              aria-label={tx('storage', 'drives.spaceUsed', { name: drive.name })}
            />
            <span className="text-xs text-muted-foreground tabular">
              <T ns="storage" k="drives.usedFree" values={{ value: formatBytes(used), value2: formatBytes(free) }} />
            </span>
          </div>
        )}
        {note !== undefined && (
          <Note tone={drive.reason === null ? 'info' : 'warning'} icon={<TriangleAlertIcon />} className="pt-0.5">
            {note}
          </Note>
        )}
      </div>
      <div className="flex shrink-0 gap-2">
        <Button variant="outline" size="sm" disabled={busy} onClick={onEject}>
          {tx('storage', 'drives.safelyRemove')}
        </Button>
      </div>
    </li>
  );
}

export function Drives({ drives, loading }: { drives: readonly Drive[] | undefined; loading: boolean }): ReactElement {
  const eject = useEjectDrive();
  const [removed, setRemoved] = useState<string>();
  const busy = eject.isPending;
  const error = eject.error;
  return (
    <Card>
      <CardHeading
        title={tx('storage', 'drives.drives')}
        description={tx('storage', 'drives.pluggedIntoTheRoutersUSBPortEach')}
      />
      <CardContent className="flex flex-col gap-3">
        {removed !== undefined && (
          <Note tone="success" icon={<CircleCheckIcon />}>
            <T ns="storage" k="drives.youCanUnplugNow" values={{ removed }} />
          </Note>
        )}
        {error !== null && (
          <Note tone="destructive" icon={<TriangleAlertIcon />}>
            {error.message}
          </Note>
        )}
        {drives === undefined ? (
          <p className="text-sm text-muted-foreground">
            {loading ? tx('storage', 'drives.askingTheRouter') : tx('storage', 'drives.couldntAskTheRouter')}
          </p>
        ) : drives.length === 0 ? (
          <div className="flex flex-col items-center gap-2 py-6 text-center">
            <UsbIcon className="size-6 text-muted-foreground" aria-hidden="true" />
            <p className="text-sm text-muted-foreground">{tx('storage', 'drives.plugAUSBDriveIntoTheRouters')}</p>
          </div>
        ) : (
          <ul className="flex flex-col divide-y">
            {drives.map((d) => (
              <DriveRow
                key={d.device}
                drive={d}
                busy={busy}
                onEject={() => {
                  setRemoved(undefined);
                  eject.mutate(d.disk, {
                    onSuccess: () => {
                      setRemoved(d.name);
                    },
                  });
                }}
              />
            ))}
          </ul>
        )}
      </CardContent>
    </Card>
  );
}
