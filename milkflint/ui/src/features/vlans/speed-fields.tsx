import { tx } from '@/i18n/core';
// A subnet's speed limit: download and upload for all its devices together,
// shared evenly between them, each box empty for no limit that way. It's an
// SQM queue (CAKE) on the subnet's bridge, so it covers its Wi-Fi and ports.
// Hardware offloading (WED) forwards past it, so a limit turns WED off.
import { ArrowDownIcon, ArrowUpIcon, ZapIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { Input } from '@/components/ui/input';
import { speedOk } from '../speed-limit';

/** One way's box: Mbit/s, empty for no limit (a device's sheet on All devices has the same pair). */
export function SpeedInput({
  id,
  label,
  way,
  value,
  invalid,
  onChange,
}: {
  id: string;
  label: string;
  way: 'down' | 'up';
  value: string;
  invalid: boolean;
  onChange: (v: string) => void;
}): ReactElement {
  const Icon = way === 'down' ? ArrowDownIcon : ArrowUpIcon;
  return (
    <div className="flex flex-col gap-1">
      <label htmlFor={id} className="flex items-center gap-1 text-xs text-muted-foreground">
        <Icon className="size-3" aria-hidden />
        {label}
      </label>
      <div className="relative">
        <Input
          id={id}
          inputMode="decimal"
          placeholder={tx('vlans', 'speedFields.noLimit')}
          value={value}
          className="pr-16 tabular"
          aria-invalid={invalid}
          onChange={(e) => {
            onChange(e.target.value.trim());
          }}
        />
        <span className="pointer-events-none absolute inset-y-0 right-3 flex items-center text-xs text-muted-foreground">
          {tx('units', 'label.mbit')}
        </span>
      </div>
    </div>
  );
}

export function SpeedFields({
  at,
  down,
  up,
  error,
  queue,
  wedOn,
  onChange,
}: {
  /** the fields' id prefix */
  at: string;
  down: string;
  up: string;
  error: string | undefined;
  /** its SQM queue's section, for "Why?" */
  queue: string;
  /** hardware offloading (WED) is on: a limit turns it off */
  wedOn: boolean;
  onChange: (next: { downMbit: string; upMbit: string }) => void;
}): ReactElement {
  const limited = down !== '' || up !== '';
  return (
    <>
      <Field
        id={`${at}-down`}
        label={tx('vlans', 'speedFields.speedLimit')}
        error={error}
        {...explain(tx('vlans', 'speedFields.forAllItsDevicesTogetherWiFi'), [`sqm.${queue}.upload`, `sqm.${queue}.download`])}
      >
        <div className="grid grid-cols-2 gap-2">
          <SpeedInput
            id={`${at}-down`}
            label={tx('vlans', 'speedFields.download')}
            way="down"
            value={down}
            invalid={error !== undefined && !speedOk(down)}
            onChange={(downMbit) => {
              onChange({ downMbit, upMbit: up });
            }}
          />
          <SpeedInput
            id={`${at}-up`}
            label={tx('vlans', 'speedFields.upload')}
            way="up"
            value={up}
            invalid={error !== undefined && !speedOk(up)}
            onChange={(upMbit) => {
              onChange({ downMbit: down, upMbit });
            }}
          />
        </div>
      </Field>
      {wedOn && !limited && (
        <div className="py-3.5">
          <Note tone="info" icon={<ZapIcon />} title={tx('vlans', 'speedFields.speedLimitsAreOffWhileHardwareOffloading')}>
            <p>{tx('vlans', 'speedFields.theRoutersChipForwardsEstablishedConnectionsBy')}</p>
          </Note>
        </div>
      )}
      {wedOn && limited && (
        <div className="py-3.5">
          <Note tone="warning" icon={<ZapIcon />} title={tx('vlans', 'speedFields.savingTurnsHardwareOffloadingWEDOff')}>
            <p>{tx('vlans', 'speedFields.aSpeedLimitAndWEDCantBoth')}</p>
          </Note>
        </div>
      )}
    </>
  );
}
