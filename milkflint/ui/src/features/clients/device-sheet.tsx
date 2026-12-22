// A device's side sheet (./device-panel.tsx opens it): how it's connected now and its
// addresses (IPv4, IPv6, MAC and DHCPv6 DUID, each with a copy button), its
// name and fixed addresses (a DHCP host section each, one on each network
// the router hands addresses out on: ./fixed-addresses.tsx), its speed
// limit (router mode: ./limits.ts), its Device control state (paused, off
// until…) with the way there, and its data usage over the last 24 hours
// (router mode). An offline one can be removed from the list.
import { Trash2Icon } from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, useMemo, useState } from 'react';
import { CopyButton } from '@/components/copy-button';
import { DeviceLive } from '@/components/device-live';
import { InfoRow } from '@/components/card-heading';
import { SignalReading } from '@/components/charts/signal-bars';
import { EditorSheet } from '@/components/editor-sheet';
import { Button } from '@/components/ui/button';
import { TextField } from '@/components/form';
import type { Change } from '@/lib/api/uci';
import { formatBitrate, formatDuration } from '@/lib/format';
import { firstSeenText } from '@/lib/api/seen';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { pageLink } from '@/lib/router';
import { SwitchRow } from '../firewall/parts';
import { DeviceUsage } from '../data-statistics/device-usage';
import { PriorityShortcut } from '../priority-shortcut';
import { GoLink } from '@/components/page-kit';
import type { ClientsData, Device, LimitsData } from './api';
import { FixedAddresses } from './fixed-addresses';
import { hwOffloadOffChanges, limitChanges, limitSection, mbitText, subnetLimitOf } from './limits';
import { connectionText, deviceFormSchema, deviceLabel, removable, SHARED_PORT } from './model';
import { addressLines, editChanges, firstLine, givenName } from './reservations';
import { clientsQueries } from './queries';
import { DeviceSpeedLimit } from './speed-limit';

/** A row of addresses, each with its copy button, one under another when there are several; `empty` when there are none. */
function AddressRow({
  label,
  values,
  copyLabel,
  empty = '—',
}: {
  label: string;
  values: readonly string[];
  /** what the copy button copies, e.g. "IPv6 address" */
  copyLabel: string;
  empty?: string;
}): ReactElement {
  return (
    <div className="flex items-baseline justify-between gap-4 border-b py-2.5 text-sm last:border-b-0">
      <span className="shrink-0 text-muted-foreground">{label}</span>
      {values.length === 0 ? (
        <span className="text-muted-foreground">{empty}</span>
      ) : (
        <span className="flex min-w-0 flex-col items-end gap-1">
          {values.map((v) => (
            <span key={v} className="flex max-w-full items-center gap-1.5">
              <span className="min-w-0 text-right font-mono font-medium break-all">{v}</span>
              <CopyButton value={v} label={values.length === 1 ? copyLabel : `${copyLabel} ${v}`} />
            </span>
          ))}
        </span>
      )}
    </div>
  );
}

export function DeviceSheet({
  device,
  data,
  links = false,
  limits,
  wed,
  onClose,
  onSave,
  onRemove,
}: {
  device: Device;
  data: ClientsData;
  /** the Firewall and Data usage pages are there, and speed limits apply (router mode) */
  links?: boolean;
  /** the devices' speed limits and what their notes need; undefined while they load, null if they couldn't */
  limits?: LimitsData | null | undefined;
  /** hardware offloading with WED: a limit saved turns it off; known once read */
  wed?: { on: boolean; known: boolean; offChanges: () => Change[] };
  onClose: () => void;
  onSave: (changes: Change[]) => void;
  /** remove it from the list (asks first); offered while it's offline */
  onRemove?: () => void;
}): ReactElement {
  // what the sheet opened with: the list refreshing under it doesn't change what's being typed
  // (with no fixed address, a line ready for when the switch goes on: the network it's on, the address it has there)
  const [opened] = useState(() => {
    const lines = addressLines(device.hosts, data.networks);
    return { name: device.name ?? '', reserve: lines.length > 0, lines: lines.length > 0 ? lines : [firstLine(device, data)] };
  });
  // its speed limit as the router has it (read once, and again after a save: what's typed stays)
  const limit = limits?.limits.get(device.mac);
  const saved = useMemo(
    () => ({ ...opened, downMbit: mbitText(limit?.down ?? 0), upMbit: mbitText(limit?.up ?? 0) }),
    [opened, limit?.down, limit?.up],
  );
  const schema = useMemo(() => deviceFormSchema(device, data, saved), [device, data, saved]);
  const settings = useSettingsForm({
    schema,
    saved,
    onSave: (f) => {
      // only a rename is written to its sections: an unchanged name leaves each as it is (one LuCI shared
      // with another MAC keeps that device's name)
      const renamed = f.name !== opened.name || givenName(device.hosts) === undefined;
      const changes = editChanges(device.mac, device.hosts, { ...f, name: renamed ? f.name : undefined });
      if (
        links &&
        wed?.known === true &&
        limits !== undefined &&
        limits !== null &&
        (f.downMbit !== saved.downMbit || f.upMbit !== saved.upMbit)
      ) {
        changes.push(...limitChanges(device.mac, limit, f.downMbit, f.upMbit));
        // hardware offloading forwards past the limit's queue: a limit turns it off (WED as a subnet's limit does)
        if (f.downMbit !== '' || f.upMbit !== '') {
          if (wed.on) changes.unshift(...wed.offChanges());
          if (wed.on || limits.hwOffload) changes.push(...hwOffloadOffChanges(limits.firewall));
        }
      }
      onSave(changes);
    },
  });
  const { form } = settings;
  const values = useFormValues(form);
  const errors = formErrors(schema, values);
  const valid = Object.keys(errors).length === 0;
  const subnet = limits === undefined || limits === null ? undefined : subnetLimitOf(device.ip, limits);
  // when the router first saw it, read once the sheet opens
  const seen = useQuery(clientsQueries.seen()).data;
  const firstSeen = seen === undefined ? undefined : firstSeenText(seen, device.mac);
  // its Device control state, read once the sheet opens (router mode only)
  const control = useQuery({ ...clientsQueries.control(device.mac), enabled: links }).data ?? undefined;

  return (
    <EditorSheet
      title={deviceLabel(device.name)}
      description={
        onRemove
          ? links
            ? 'How it’s connected, what it has used, its name and addresses, and its speed limit.'
            : 'How it’s connected, its name and its addresses.'
          : 'Edit the reserved addresses or turn off the switch to release them.'
      }
      onClose={onClose}
      status={
        onRemove &&
        removable(device) && (
          <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onRemove}>
            <Trash2Icon /> Remove
          </Button>
        )
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button disabled={!valid} onClick={settings.save}>
            Save &amp; apply
          </Button>
        </>
      }
    >
      <section aria-labelledby="dev-now" className="px-6 pt-4 pb-2">
        <h3 id="dev-now" className="sr-only">
          Now
        </h3>
        <InfoRow label="Connection">{connectionText(device)}</InfoRow>
        <AddressRow label="IPv4" values={device.ip === undefined ? [] : [device.ip]} copyLabel="IPv4 address" empty="None yet" />
        <AddressRow label="IPv6" values={device.ipv6} copyLabel="IPv6 address" empty="None seen" />
        <AddressRow label="MAC" values={[device.mac]} copyLabel="MAC address" />
        <AddressRow label="DUID" values={device.duids} copyLabel="DUID" empty="No DHCPv6 lease" />
        {device.wifi !== undefined && (
          <>
            <InfoRow label="Signal">
              <SignalReading dbm={device.wifi.signal} snr={device.wifi.snr} empty="—" className="justify-end" />
            </InfoRow>
            <InfoRow label="Link speed">{device.wifi.rate === undefined ? '—' : formatBitrate(device.wifi.rate)}</InfoRow>
            <InfoRow label="Connected for">
              {device.wifi.connected === undefined ? '—' : formatDuration(device.wifi.connected)}
            </InfoRow>
          </>
        )}
        {device.wired !== undefined && (
          <>
            <InfoRow label="Link speed">{formatBitrate(device.wired.speed * 1e6)}</InfoRow>
            {device.wired.shared && <p className="pb-2 text-sm text-muted-foreground">{SHARED_PORT}</p>}
          </>
        )}
        {device.leaseExpires !== undefined && device.leaseExpires > 0 && (
          <InfoRow label="Address lease">{formatDuration(device.leaseExpires)} left</InfoRow>
        )}
        {/* nothing is live for an offline device; in access point mode a wired device's bridged traffic isn't counted */}
        {device.online && (links || device.wifi !== undefined) && (
          <DeviceLive mac={device.mac} link={device.wifi !== undefined ? 'wifi' : 'wired'} />
        )}
        {firstSeen !== undefined && <p className="py-2 text-sm text-muted-foreground">{firstSeen}</p>}
      </section>
      {links && <DeviceUsage mac={device.mac} />}
      <div className="flex flex-col gap-5 border-t px-6 py-5">
        <form.Field name="name">
          {(field) => (
            <TextField
              field={field}
              id="dev-name"
              label="Name"
              layout="stacked"
              hint="Shown on these pages; your other devices can reach it by this name too."
              placeholder="e.g. living-room-tv"
              autoComplete="off"
              spellCheck={false}
            />
          )}
        </form.Field>
        {data.lanDhcp === false && (
          <p className="text-sm text-muted-foreground">
            Local DHCP is off on the main network. Set reservations on the server that hands out addresses. Saved entries here
            take effect when local DHCP is on.
          </p>
        )}
        <SwitchRow
          id="dev-reserve"
          checked={values.reserve}
          onChange={(v) => {
            form.setFieldValue('reserve', v);
          }}
          title="Always give it the same address"
          hint={
            data.networks.length > 1
              ? 'Handy for port forwards and printers. One address on each network it joins.'
              : 'Handy for port forwards and printers.'
          }
          why={
            <>
              A DHCP reservation: a host section in <code className="font-mono">/etc/config/dhcp</code> with its MAC address and{' '}
              <code className="font-mono">ip</code>, one for each network. The router gives it the address on the network it
              joins. It moves to it when it next renews its address; reconnecting it moves it at once.
            </>
          }
        />
        {values.reserve && <FixedAddresses form={form} lines={values.lines} device={device} data={data} />}
        {!onRemove ? null : !links ? (
          <p className="text-sm text-muted-foreground">
            Speed limits work in router mode. As an access point, the main router does the routing: set them there.
          </p>
        ) : limits === null ? (
          <p className="text-sm text-muted-foreground">Its speed limit couldn’t be read: reload the page to try again.</p>
        ) : limits === undefined || wed?.known !== true ? (
          // a limit saved before WED is known couldn't turn it off
          <p className="text-sm text-muted-foreground">Reading its speed limit…</p>
        ) : (
          <DeviceSpeedLimit
            section={limit?.section ?? limitSection(device.mac)}
            down={values.downMbit}
            up={values.upMbit}
            error={errors['downMbit'] ?? errors['upMbit']}
            changed={values.downMbit !== saved.downMbit || values.upMbit !== saved.upMbit}
            subnet={subnet}
            wedOn={wed.on}
            hwOffload={limits.hwOffload}
            onChange={({ down, up }) => {
              form.setFieldValue('downMbit', down);
              form.setFieldValue('upMbit', up);
            }}
          />
        )}
      </div>
      {links && (
        <section aria-labelledby="dev-more" className="flex flex-col gap-3 border-t px-6 py-5">
          <h3 id="dev-more" className="text-sm font-medium">
            More for this device
          </h3>
          <div className="flex flex-col gap-1">
            <PriorityShortcut
              dirty={settings.dirty}
              label="Prioritise traffic"
              entry={{
                kind: 'device',
                name: device.name,
                mac: device.mac,
                confirmedMac: device.now !== undefined || device.leases.length > 0 || device.wifi !== undefined,
                // Tracked connections can outlast a neighbour's reachable
                // state. The finder cross-checks these with the frame MAC.
                ips: [...(device.now === undefined ? [] : [device.now]), ...device.ipv6],
              }}
            />
            <p className="text-xs text-muted-foreground">
              Find this device’s connections or choose an application preset in Traffic priorities.
            </p>
          </div>
          <div className="flex flex-col gap-1">
            <GoLink to={pageLink('device-control', device.mac)}>
              {control === undefined ? 'When it may use the internet' : 'Device control'}
            </GoLink>
            <p className="text-xs text-muted-foreground" aria-live="polite">
              {control === undefined
                ? 'On Device control: a bedtime, school hours, a pause, or blocked always.'
                : `${control.who === undefined ? '' : `${control.who} · `}${control.text}${control.next === undefined ? '' : `. ${control.next}`}.`}
            </p>
          </div>
        </section>
      )}
    </EditorSheet>
  );
}
