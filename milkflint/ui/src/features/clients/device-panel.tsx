// A device's panel, the same wherever a device is opened (its row on All
// devices, Home's traffic map): its side sheet with the settings it needs,
// what a save does, and the "are you sure" before it's removed.
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, useState } from 'react';
import { useRouterMode } from '@/lib/router-mode';
import { ConfirmDialog } from '../firewall/parts';
import { useWed } from '../tuning/use-wed';
import type { ClientsData, Device } from './api';
import { DeviceSheet } from './device-sheet';
import { deviceLabel, forgetChanges, forgetWhat } from './model';
import { clientsQueries } from './queries';
import type { DeviceEdits } from './use-device-edits';

export function DevicePanel({
  device,
  data,
  edits,
  onClose,
}: {
  device: Device;
  data: ClientsData;
  /** the page's: its status outlives the panel, which a save closes */
  edits: DeviceEdits;
  onClose: () => void;
}): ReactElement {
  const mode = useRouterMode();
  // the speed limits: read once, and again after a save
  const limitsQuery = useQuery(clientsQueries.limits());
  const limits = limitsQuery.data ?? (limitsQuery.isError ? null : undefined);
  const wed = useWed();
  const [removing, setRemoving] = useState(false);
  const limit = limits?.limits.get(device.mac);
  const what = forgetWhat(device, limit !== undefined);
  return (
    <>
      <DeviceSheet
        device={device}
        data={data}
        links={mode !== 'ap'}
        limits={limits}
        wed={{ on: wed.on, known: wed.known, offChanges: () => wed.offChanges() }}
        onClose={onClose}
        onSave={(changes) => {
          onClose();
          edits.save(changes);
        }}
        onRemove={() => {
          setRemoving(true);
        }}
      />
      {removing && (
        <ConfirmDialog
          title={`Remove ${deviceLabel(device.name)}?`}
          action="Remove"
          onClose={() => {
            setRemoving(false);
          }}
          onConfirm={() => {
            onClose();
            edits.remove([device.mac], forgetChanges(device.mac, device.hosts, limit?.section), deviceLabel(device.name));
          }}
        >
          <p>
            The router forgets its address lease{what === undefined ? '' : ` and ${what}`}. If it comes back, it shows up again
            {what === undefined ? '' : ' as a new device'}.
          </p>
        </ConfirmDialog>
      )}
    </>
  );
}
