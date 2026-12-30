// What's on the USB port now: a modem's network, signal and SIM, or how to
// get a phone sharing.
import { InfoIcon, LockIcon, SignalIcon, UsbIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { tx } from '@/i18n/core';
import { formatNumber } from '@/lib/format';
import type { ModemStatus, UsbStatus } from './api';
import { isModem, kindName, kindOf, networkLine, simProblem, strength, strengthName, type UsbKind } from './model';
import type { ConnectModem } from './queries';

function Signal({ modem }: { modem: ModemStatus }): ReactElement | null {
  const figures = [
    ['RSRP', modem.rsrp, 'dBm'],
    ['RSRQ', modem.rsrq, 'dB'],
    ['SINR', modem.sinr, 'dB'],
  ] as const;
  const line = figures
    .flatMap(([name, value, unit]) => (value === null ? [] : [`${name} ${formatNumber(value)} ${unit}`]))
    .join(' · ');
  if (line === '') return null;
  return (
    <p className="tabular">
      {modem.rsrp !== null && <span className="font-medium text-foreground">{strengthName(strength(modem.rsrp))} · </span>}
      {line}
    </p>
  );
}

function Modem({ status, modem, connect }: { status: UsbStatus; modem: ModemStatus; connect: ConnectModem }): ReactElement {
  const problem = simProblem(modem);
  return (
    <>
      <Note
        tone="info"
        icon={<SignalIcon />}
        title={networkLine(modem) ?? (status.name === '' ? kindName(status.kind) : status.name)}
      >
        {modem.busy ? <p>{tx('usb-internet', 'panel.busy')}</p> : <Signal modem={modem} />}
      </Note>
      {problem !== undefined && (
        <Note tone="warning" icon={<LockIcon />} title={problem.text}>
          {modem.tries !== null && <p>{tx('usb-internet', 'sim.tries', { count: modem.tries })}</p>}
          {problem.ask && (
            <Button
              type="button"
              size="sm"
              variant="outline"
              className="mt-1 self-start"
              disabled={connect.isPending}
              onClick={() => {
                connect.mutate({ confirm: true });
              }}
            >
              {tx('usb-internet', 'sim.tryAnyway')}
            </Button>
          )}
        </Note>
      )}
      {modem.pin === 'luci' && (
        <Note tone="warning" icon={<LockIcon />}>
          {tx('usb-internet', 'sim.luci')}
        </Note>
      )}
      {status.shared && (
        <Note tone="info" icon={<InfoIcon />}>
          {tx('usb-internet', 'panel.hub')}
        </Note>
      )}
    </>
  );
}

/** How to get a phone sharing, and to do it by itself: an iPhone's part alone when that's what is plugged in. */
function PhoneHelp({ iphone }: { iphone: boolean }): ReactElement {
  return (
    <Note tone="info" icon={<InfoIcon />}>
      {!iphone && <p>{tx('usb-internet', 'phone.android')}</p>}
      <p>{tx('usb-internet', 'phone.iphone')}</p>
      <p className="mt-2">{tx('usb-internet', 'phone.again')}</p>
      {!iphone && <p>{tx('usb-internet', 'phone.android.again')}</p>}
      <p>{tx('usb-internet', 'phone.iphone.again')}</p>
    </Note>
  );
}

export function UsbPanel({
  status,
  kind,
  connect,
  onUse,
}: {
  status: UsbStatus | null | undefined;
  /** what's being set up, for the help while nothing of it is plugged in */
  kind: UsbKind;
  /** the page's, so what became of its save shows here too */
  connect: ConnectModem;
  /** set the connection up for what's plugged in now, which is another kind of thing */
  onUse?: (kind: UsbKind, device: string) => void;
}): ReactElement | null {
  if (status === undefined || status === null) return null;
  const plugged = kindOf(status);
  return (
    <div className="flex flex-col gap-3 py-3">
      {status.modem !== null ? (
        <Modem status={status} modem={status.modem} connect={connect} />
      ) : (
        <Note tone={plugged === '' ? 'warning' : 'info'} icon={<UsbIcon />} title={kindName(status.kind)}>
          {status.name !== '' && status.name !== kindName(status.kind) && <p>{status.name}</p>}
        </Note>
      )}
      {connect.error !== null && (
        <p role="alert" className="text-sm text-destructive">
          {tx('usb-internet', 'panel.notConnected', { reason: connect.error.message })}
        </p>
      )}
      {onUse !== undefined && plugged !== '' && kind !== '' && plugged !== kind && (
        <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
          <span>{tx('usb-internet', 'panel.changed', { kind: kindName(status.kind) })}</span>
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={() => {
              onUse(plugged, status.device);
            }}
          >
            {tx('usb-internet', 'panel.use')}
          </Button>
        </div>
      )}
      {!isModem(plugged === '' ? kind : plugged) && <PhoneHelp iphone={status.kind === 'iphone'} />}
    </div>
  );
}
