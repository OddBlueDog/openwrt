import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// A device's speed limit in its sheet (./limits.ts): a download and an upload
// box, empty for no limit that way, with what they cover, the limit of the
// subnet the device is on (its own sits inside it), that it doesn't reach a
// device behind a Wi-Fi repeater, and what a save turns off
// beside it: hardware offloading forwards established connections past
// every queue.
import { ZapIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { cn } from '@/lib/utils';
import { speedOk } from '../speed-limit';
import { SpeedInput } from '../vlans/speed-fields';
import { limitText, type SubnetLimit } from './limits';

const speedLimitHelp = (): string =>
  [
    tx('clients', 'speedLimit.forItsInternetAndVPNTrafficWi'),
    tx('clients', 'speedLimit.trafficBetweenItAndTheRouterOr'),
    tx('clients', 'speedLimit.theDeviceGetsAQueueOfIts'),
    tx('clients', 'speedLimit.itGoesByTheDevicesMACAddress'),
  ].join(' ');

export function DeviceSpeedLimit({
  section,
  down,
  up,
  error,
  changed,
  subnet,
  behind,
  wedOn,
  hwOffload,
  onChange,
}: {
  /** its milkflint section's name, for "Why?" */
  section: string;
  down: string;
  up: string;
  error: string | undefined;
  /** either box differs from what the router has */
  changed: boolean;
  /** the subnet it's on, when that has a limit of its own */
  subnet: SubnetLimit | undefined;
  /** the Wi-Fi repeater it's behind, whose MAC its traffic has */
  behind: string | undefined;
  /** hardware offloading with WED is on: a limit saved turns it off */
  wedOn: boolean;
  /** the firewall's hardware flow offloading is on: a limit saved turns it off */
  hwOffload: boolean;
  onChange: (next: { down: string; up: string }) => void;
}): ReactElement {
  const limited = down !== '' || up !== '';
  return (
    <div className="flex flex-col gap-3">
      <Field
        id="dev-limit-down"
        label={tx('clients', 'devicesList.speedLimit')}
        error={error}
        {...explain(speedLimitHelp(), [`milkflint.${section}.download`, `milkflint.${section}.upload`])}
      >
        <div className="grid grid-cols-2 gap-2">
          <SpeedInput
            id="dev-limit-down"
            label={tx('clients', 'speedLimit.download')}
            way="down"
            value={down}
            invalid={error !== undefined && !speedOk(down)}
            onChange={(v) => {
              onChange({ down: v, up });
            }}
          />
          <SpeedInput
            id="dev-limit-up"
            label={tx('clients', 'speedLimit.upload')}
            way="up"
            value={up}
            invalid={error !== undefined && !speedOk(up)}
            onChange={(v) => {
              onChange({ down, up: v });
            }}
          />
        </div>
      </Field>
      {subnet !== undefined && (
        <p className="text-sm text-muted-foreground">
          <T ns="clients" k="speedLimit.hasALimitOfItsOwnFor" values={{ label: subnet.label, value: limitText(subnet) }} />
        </p>
      )}
      {behind !== undefined && (
        <p className={cn('text-sm wrap-anywhere', limited ? 'text-warning' : 'text-muted-foreground')}>
          {tx('clients', 'speedLimit.behind', { name: behind })}
        </p>
      )}
      {limited && wedOn && (
        <Note
          tone={changed ? 'warning' : 'info'}
          icon={<ZapIcon />}
          title={
            changed
              ? tx('clients', 'speedLimit.savingTurnsHardwareOffloadingWEDOff')
              : tx('clients', 'speedLimit.offWhileHardwareOffloadingWEDIsOn')
          }
        >
          <p>
            {changed
              ? tx('clients', 'speedLimit.aSpeedLimitAndWEDCantBoth')
              : tx('clients', 'speedLimit.theRoutersChipForwardsEstablishedConnectionsBy')}
          </p>
        </Note>
      )}
      {limited && !wedOn && hwOffload && (
        <Note
          tone="warning"
          icon={<ZapIcon />}
          title={
            changed
              ? tx('clients', 'speedLimit.savingTurnsHardwareFlowOffloadingOff')
              : tx('clients', 'speedLimit.hardwareFlowOffloadingPassesThisLimitBy')
          }
        >
          <p>
            {changed
              ? tx('clients', 'speedLimit.onceAWiredConnectionIsOffloadedIn')
              : tx('clients', 'speedLimit.onceAWiredConnectionIsOffloadedIn2')}
          </p>
        </Note>
      )}
    </div>
  );
}
