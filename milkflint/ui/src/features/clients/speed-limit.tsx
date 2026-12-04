// A device's speed limit in its sheet (./limits.ts): a download and an upload
// box, empty for no limit that way, with what they cover, the limit of the
// subnet the device is on (its own sits inside it), and what a save turns off
// beside it: hardware offloading forwards established connections past
// every queue.
import { ZapIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { speedOk } from '../speed-limit';
import { SpeedInput } from '../vlans/speed-fields';
import { limitText, type SubnetLimit } from './limits';

const WHAT = [
  'For its internet and VPN traffic, Wi-Fi or wired; leave a box empty for no limit that way.',
  'Traffic between it and the router or your other devices, on its own network or another subnet, isn’t limited.',
  'The device gets a queue of its own (CAKE) at the limit each way, which its traffic reaches from every local port and Wi-Fi network, so the limit follows it from one network to another and holds whichever way its traffic leaves: the internet port or a VPN.',
  'It goes by the device’s MAC address: one that changes its address (a private or rotating one) comes back without it.',
].join(' ');

export function DeviceSpeedLimit({
  section,
  down,
  up,
  error,
  changed,
  subnet,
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
        label="Speed limit"
        error={error}
        {...explain(WHAT, [`milkflint.${section}.download`, `milkflint.${section}.upload`])}
      >
        <div className="grid grid-cols-2 gap-2">
          <SpeedInput
            id="dev-limit-down"
            label="Download"
            way="down"
            value={down}
            invalid={error !== undefined && !speedOk(down)}
            onChange={(v) => {
              onChange({ down: v, up });
            }}
          />
          <SpeedInput
            id="dev-limit-up"
            label="Upload"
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
          {subnet.label} has a limit of its own, {limitText(subnet)} for all its devices together: this device’s sits inside it.
        </p>
      )}
      {limited && wedOn && (
        <Note
          tone={changed ? 'warning' : 'info'}
          icon={<ZapIcon />}
          title={changed ? 'Saving turns hardware offloading (WED) off' : 'Off while hardware offloading (WED) is on'}
        >
          <p>
            {changed
              ? 'A speed limit and WED can’t both run: the connections WED forwards in hardware never reach the limit’s queue.'
              : 'The router’s chip forwards established connections by itself, past the limit’s queue, so the limit is kept but not applied. Changing it here turns WED off.'}
          </p>
        </Note>
      )}
      {limited && !wedOn && hwOffload && (
        <Note
          tone="warning"
          icon={<ZapIcon />}
          title={changed ? 'Saving turns hardware flow offloading off' : 'Hardware flow offloading passes this limit by'}
        >
          <p>
            {changed
              ? 'Once a wired connection is offloaded in hardware its packets never reach the limit’s queue. Software offloading stays on: the limit sees what it forwards.'
              : 'Once a wired connection is offloaded in hardware its packets never reach the limit’s queue. Changing the limit here turns hardware offloading off.'}
          </p>
        </Note>
      )}
    </div>
  );
}
