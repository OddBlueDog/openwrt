import { tx } from '@/i18n/core';
// A device's panel on a page that doesn't read the devices itself (Home's
// traffic map): they're read while it's open, and how a save went stays on
// the page after it. Loaded when the first device is opened.
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { EditorSheet } from '@/components/editor-sheet';
import { LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { DevicePanel } from './device-panel';
import { deviceLabel } from './model';
import { clientsQueries } from './queries';
import { type DeviceEdits, useDeviceEdits } from './use-device-edits';

export interface Opened {
  mac: string;
  name: string | undefined;
}

export function DeviceOpener({ opened, onClose }: { opened: Opened | undefined; onClose: () => void }): ReactElement {
  const edits = useDeviceEdits();
  return (
    <>
      <ApplyStatus state={edits.status} />
      {/* pressed while a save is on its way: it opens on what that save leaves */}
      {opened !== undefined && !edits.busy && <OpenDevice key={opened.mac} opened={opened} edits={edits} onClose={onClose} />}
    </>
  );
}

function OpenDevice({
  opened,
  edits,
  onClose,
}: {
  opened: Opened;
  edits: DeviceEdits;
  onClose: () => void;
}): ReactElement | null {
  // The form keeps what it opens with, so that has to be what the router has now: a list read before
  // this opened may be from before a save, and saving it again would undo that one.
  const [since] = useState(() => Date.now());
  const { data, dataUpdatedAt, error, isFetchedAfterMount, refetch } = useQuery({
    ...clientsQueries.devices(),
    refetchOnMount: 'always',
  });
  const now = dataUpdatedAt >= since ? data : undefined;
  const mac = opened.mac.toLowerCase();
  const device = now?.devices.find((d) => d.mac === mac);
  if (device !== undefined && now !== undefined)
    return <DevicePanel device={device} data={now} edits={edits} onClose={onClose} />;
  // the router answers in a moment
  if (!isFetchedAfterMount) return null;
  return (
    <EditorSheet
      title={deviceLabel(opened.name)}
      description={tx('clients', 'deviceOpener.howItsConnectedAndItsSettings')}
      onClose={onClose}
      actions={
        <Button variant="ghost" onClick={onClose}>
          {tx('common', 'close')}
        </Button>
      }
    >
      <div className="px-6 py-5 text-sm">
        {now === undefined ? (
          <LoadError error={error} retry={() => void refetch()} />
        ) : (
          <p className="text-muted-foreground">{tx('clients', 'deviceOpener.theRouterDoesntListThisDeviceAny')}</p>
        )}
      </div>
    </EditorSheet>
  );
}
