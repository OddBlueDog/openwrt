import { tx } from '@/i18n/core';
import { useMacVendor } from '@/lib/mac-vendor';
import { T } from '@/i18n/react';
// A device's side sheet (./device-panel.tsx opens it): how it's connected now and its
// addresses (IPv4, IPv6, MAC and DHCPv6 DUID, each with a copy button), its
// name and fixed addresses (a DHCP host section each, one on each network
// the router hands addresses out on: ./fixed-addresses.tsx), its speed
// limit (router mode: ./limits.ts), its Device control state (paused, off
// until…) with the way there, and its data usage over the last 24 hours
// (router mode). An offline one can be removed from the list.
import { Trash2Icon } from 'lucide-react';
import { evaluate } from '@tanstack/react-form';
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
import { firstSeenText, lastSeenDay } from '@/lib/api/seen';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { pageLink } from '@/lib/router';
import { SwitchRow } from '../firewall/parts';
import { DeviceUsage } from '../data-statistics/device-usage';
import { PriorityShortcut } from '../priority-shortcut';
import { GoLink } from '@/components/page-kit';
import type { ClientsData, Device, LimitsData } from './api';
import { ConnectionCheck } from './connection-check';
import { MoveReservation } from './move-reservation';
import { FixedAddresses } from './fixed-addresses';
import { hwOffloadOffChanges, limitChanges, limitSection, mbitText, subnetLimitOf } from './limits';
import { connectionText, deviceFormSchema, deviceLabel, removable, sharedPortText } from './model';
import { type AddressLine, addressLines, editChanges, firstLine, givenName } from './reservations';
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
  const [originalHosts] = useState(device.hosts);
  const [opened] = useState(() => {
    const lines = addressLines(device.hosts, data.networks);
    return { name: device.name ?? '', reserve: lines.length > 0, lines: lines.length > 0 ? lines : [firstLine(device, data)] };
  });
  // A refresh can bring in an edit from LuCI or another tab. Applying
  // the old set of lines to the new sections would erase that edit.
  const changed = !evaluate(originalHosts, device.hosts);
  // its speed limit as the router has it (read once, and again after a save: what's typed stays)
  const [moving, setMoving] = useState<AddressLine>();
  const vendor = useMacVendor(device.mac);
  const { behind } = device;
  const repeater = behind?.name ?? behind?.mac;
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
      if (changed) return;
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
  const valid = !changed && Object.keys(errors).length === 0;
  const subnet = limits === undefined || limits === null ? undefined : subnetLimitOf(device.ip, limits);
  // when the router first saw it, read once the sheet opens
  const seen = useQuery(clientsQueries.seen()).data;
  const firstSeen = seen === undefined ? undefined : firstSeenText(seen, device.mac);
  const lastSeen = seen === undefined || device.online ? undefined : lastSeenDay(seen, device.mac);
  // its Device control state, read once the sheet opens (router mode only)
  const control = useQuery({ ...clientsQueries.control(device.mac), enabled: links }).data ?? undefined;

  return (
    <EditorSheet
      title={deviceLabel(device.name)}
      description={
        onRemove
          ? links
            ? tx('clients', 'deviceSheet.howItsConnectedWhatItHasUsed')
            : tx('clients', 'deviceSheet.howItsConnectedItsNameAndIts')
          : tx('clients', 'deviceSheet.editTheReservedAddressesOrTurnOff')
      }
      onClose={onClose}
      status={
        onRemove &&
        !changed &&
        removable(device) && (
          <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onRemove}>
            <Trash2Icon /> {tx('clients', 'move.removeDevice')}
          </Button>
        )
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={!valid} onClick={settings.save}>
            {tx('common', 'saveApply')}
          </Button>
        </>
      }
    >
      <section aria-labelledby="dev-now" className="px-6 pt-4 pb-2">
        <h3 id="dev-now" className="sr-only">
          {tx('clients', 'sheet.now')}
        </h3>
        <InfoRow label={tx('clients', 'table.connection')}>{connectionText(device)}</InfoRow>
        <AddressRow
          label="IPv4"
          values={device.ip === undefined ? [] : [device.ip]}
          copyLabel={tx('clients', 'copyLabel.Ipv4Address')}
          empty={tx('clients', 'sheet.address.none')}
        />
        <AddressRow
          label="IPv6"
          values={device.ipv6}
          copyLabel={tx('clients', 'addresses.iPv6Address')}
          empty={tx('clients', 'empty.NoneSeen')}
        />
        <AddressRow label="MAC" values={[device.mac]} copyLabel={tx('clients', 'reservationActions.mACAddress')} />
        <ConnectionCheck key={device.ip} device={device} />
        {vendor !== undefined && <InfoRow label={tx('diagnostics', 'neighboursPanel.vendor')}>{vendor}</InfoRow>}
        <AddressRow label={'DUID'} values={device.duids} copyLabel="DUID" empty={tx('clients', 'empty.NoDhcpv6Lease')} />
        {device.wifi !== undefined && (
          <>
            <InfoRow label={tx('clients', 'table.signal')}>
              <SignalReading dbm={device.wifi.signal} snr={device.wifi.snr} empty="—" className="justify-end" />
            </InfoRow>
            <InfoRow label={tx('clients', 'table.linkSpeed')}>
              {device.wifi.rate === undefined ? '—' : formatBitrate(device.wifi.rate)}
            </InfoRow>
            <InfoRow label={tx('clients', 'sheet.connectedFor')}>
              {device.wifi.connected === undefined ? '—' : formatDuration(device.wifi.connected)}
            </InfoRow>
          </>
        )}
        {device.wired !== undefined && (
          <>
            <InfoRow label={tx('clients', 'table.linkSpeed')}>{formatBitrate(device.wired.speed * 1e6)}</InfoRow>
            {device.wired.shared && <p className="pb-2 text-sm text-muted-foreground">{sharedPortText()}</p>}
          </>
        )}
        {repeater !== undefined && (
          <p className="py-2 text-sm wrap-anywhere text-muted-foreground">
            {tx('clients', 'connection.throughNote', { name: repeater })}
          </p>
        )}
        {device.leaseExpires !== undefined && device.leaseExpires > 0 && (
          <InfoRow label={tx('clients', 'sheet.lease')}>
            <T ns="clients" k="deviceSheet.left" values={{ value: formatDuration(device.leaseExpires) }} />
          </InfoRow>
        )}
        {/* nothing is live for an offline device; in access point mode a wired device's bridged traffic isn't counted;
            that of one behind a repeater is counted as the repeater's */}
        {device.online && device.behind === undefined && (links || device.wifi !== undefined) && (
          <DeviceLive mac={device.mac} link={device.wifi !== undefined ? 'wifi' : 'wired'} />
        )}
        {lastSeen !== undefined && <InfoRow label={tx('clients', 'connection.lastSeen')}>{lastSeen}</InfoRow>}
        {firstSeen !== undefined && <p className="py-2 text-sm text-muted-foreground">{firstSeen}</p>}
      </section>
      {links && <DeviceUsage mac={device.mac} />}
      <div className="flex flex-col gap-5 border-t px-6 py-5">
        <form.Field name="name">
          {(field) => (
            <TextField
              field={field}
              id="dev-name"
              label={tx('clients', 'sheet.name.label')}
              layout="stacked"
              hint={tx('clients', 'sheet.name.hint')}
              placeholder={tx('clients', 'sheet.name.placeholder')}
              autoComplete="off"
              spellCheck={false}
            />
          )}
        </form.Field>
        {data.lanDhcp === false && (
          <p className="text-sm text-muted-foreground">{tx('clients', 'deviceSheet.localDHCPIsOffOnTheMain')}</p>
        )}
        <SwitchRow
          id="dev-reserve"
          checked={values.reserve}
          onChange={(v) => {
            form.setFieldValue('reserve', v);
          }}
          title={tx('clients', 'sheet.reserve.title')}
          hint={
            data.networks.length > 1
              ? tx('clients', 'deviceSheet.handyForPortForwardsAndPrintersOne')
              : tx('clients', 'sheet.reserve.hint')
          }
          why={
            <T
              ns="clients"
              k="sheet.reservation.help"
              values={{
                file: <code className="font-mono">{'/etc/config/dhcp'}</code>,
                option: <code className="font-mono">{'ip'}</code>,
              }}
            />
          }
        />
        {changed && (
          <p role="alert" className="text-sm text-destructive">
            {tx('clients', 'reservationActions.addressesChangedWhileYouWereEditingReview')}
          </p>
        )}
        {values.reserve && (
          <FixedAddresses
            form={form}
            lines={values.lines}
            device={device}
            data={data}
            onMove={settings.dirty || changed ? undefined : setMoving}
          />
        )}
        {opened.reserve && !values.reserve && <p className="text-sm text-muted-foreground">{tx('clients', 'move.release')}</p>}
        {moving !== undefined && (
          <MoveReservation
            device={device}
            data={data}
            line={moving}
            onClose={() => {
              setMoving(undefined);
            }}
            onSave={onSave}
          />
        )}
        {!onRemove ? null : !links ? (
          <p className="text-sm text-muted-foreground">{tx('clients', 'deviceSheet.speedLimitsWorkInRouterModeAs')}</p>
        ) : limits === null ? (
          <p className="text-sm text-muted-foreground">{tx('clients', 'deviceSheet.itsSpeedLimitCouldntBeReadReload')}</p>
        ) : limits === undefined || wed?.known !== true ? (
          // a limit saved before WED is known couldn't turn it off
          <p className="text-sm text-muted-foreground">{tx('clients', 'deviceSheet.readingItsSpeedLimit')}</p>
        ) : (
          <DeviceSpeedLimit
            section={limit?.section ?? limitSection(device.mac)}
            down={values.downMbit}
            up={values.upMbit}
            error={errors['downMbit'] ?? errors['upMbit']}
            changed={values.downMbit !== saved.downMbit || values.upMbit !== saved.upMbit}
            subnet={subnet}
            behind={repeater}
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
            {tx('clients', 'sheet.more.title')}
          </h3>
          <div className="flex flex-col gap-1">
            <PriorityShortcut
              dirty={settings.dirty}
              label={tx('clients', 'deviceSheet.prioritiseTraffic')}
              entry={{
                kind: 'device',
                name: device.name,
                mac: device.mac,
                confirmedMac:
                  device.behind === undefined &&
                  (device.now !== undefined || device.leases.length > 0 || device.wifi !== undefined),
                // Tracked connections can outlast a neighbour's reachable
                // state. The finder cross-checks these with the frame MAC.
                ips: [...(device.now === undefined ? [] : [device.now]), ...device.ipv6],
                fixed: device.fixed,
                behind: behind === undefined ? undefined : { mac: behind.mac, name: behind.name ?? behind.mac },
              }}
            />
            <p className="text-xs text-muted-foreground">{tx('clients', 'deviceSheet.findThisDevicesConnectionsOrChooseAn')}</p>
          </div>
          <div className="flex flex-col gap-1">
            <GoLink to={pageLink('device-control', device.mac)}>
              {control === undefined ? tx('clients', 'sheet.more.control.link') : tx('clients', 'sheet.more.control.linkSet')}
            </GoLink>
            <p className="text-xs text-muted-foreground" aria-live="polite">
              {control === undefined
                ? tx('clients', 'sheet.more.control.none')
                : `${control.who === undefined ? '' : `${control.who} · `}${control.text}${control.next === undefined ? '' : `. ${control.next}`}.`}
            </p>
            {repeater !== undefined && (
              <p className="text-xs text-muted-foreground">{tx('clients', 'deviceSheet.controlBehind', { name: repeater })}</p>
            )}
          </div>
        </section>
      )}
    </EditorSheet>
  );
}
