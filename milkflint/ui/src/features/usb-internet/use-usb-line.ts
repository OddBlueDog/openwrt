// Home's few words on a connection over USB: the modem's network and signal
// while it's the internet connection, or that traffic is on the backup.
import { tx } from '@/i18n/core';
import type { NetworkInterface } from '@/lib/api/network';
import { useLive } from '@/lib/query/use-live';
import { BACKUP_LINKS } from './backup';
import { networkLine, strength, strengthName } from './model';
import { usbQueries } from './queries';

/** Signal moves slowly enough for a glance. */
const SIGNAL_MS = 30_000;

/** Undefined when nothing over USB is carrying or serving as the connection. */
export function useUsbLine(wan: NetworkInterface | undefined, backup: NetworkInterface | undefined): string | undefined {
  const modemIsWan = wan?.proto === 'qmi' || wan?.proto === 'mbim';
  const carrying = useLive({ ...usbQueries.carrying(), enabled: backup !== undefined }).data;
  // sharing the load with another link isn't being on the backup
  const onBackup = carrying !== undefined && carrying.length > 0 && carrying.every((name) => BACKUP_LINKS.includes(name));
  const status = useLive({ ...usbQueries.status(SIGNAL_MS), enabled: modemIsWan || onBackup }).data;
  if (!modemIsWan && !onBackup) return undefined;
  const modem = status?.modem;
  const signal = modem?.rsrp === null || modem?.rsrp === undefined ? undefined : strengthName(strength(modem.rsrp));
  const parts = [
    onBackup ? tx('usb-internet', 'home.onBackup') : undefined,
    modem === null || modem === undefined ? undefined : networkLine(modem),
    signal,
  ].filter((p) => p !== undefined);
  return parts.length === 0 ? undefined : parts.join(' · ');
}
