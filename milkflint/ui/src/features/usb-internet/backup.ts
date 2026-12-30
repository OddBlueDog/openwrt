// A modem or tethered phone as a second connection beside the WAN port: the
// interface wan_usb, in wan's firewall zone, which Multi-WAN then offers as
// a link.
import { sectionChanges } from '@/lib/api/owned';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { connectionKind, linkNames } from '../multi-wan/link-name';
import type { UsbConfig } from './api';
import { MARK, type UsbForm, usbForm, usbValues } from './model';

export const BACKUP = 'wan_usb';
/** Its link's names in Multi-WAN: a phone's, and a modem's (../multi-wan/link-name.ts). */
export const BACKUP_LINKS: readonly string[] = linkNames(BACKUP);
/** Behind wan's route while there's no Multi-WAN to choose between them. */
const METRIC = '20';

export const backupOf = (c: UsbConfig): Section | undefined => c.network.find((s) => s['.name'] === BACKUP);

// A section named wan_usb can predate this page. Never take it over.
export function canManageBackup(c: UsbConfig): boolean {
  const section = backupOf(c);
  return section === undefined || (section['.type'] === 'interface' && bool(section, MARK));
}

export function changesLink(f: UsbForm, c: UsbConfig): boolean {
  return connectionKind(f) !== connectionKind(usbForm(backupOf(c), null));
}

export function backupChanges(f: UsbForm, c: UsbConfig): Change[] {
  const section = backupOf(c);
  if (!canManageBackup(c) || c.zone === undefined) return [];
  const values = { ...usbValues(f), metric: section === undefined ? METRIC : str(section, 'metric') };
  const changes = sectionChanges({ config: 'network', type: 'interface', name: BACKUP, values }, section);
  const zone = c.zone;
  if (!list(zone, 'network').includes(BACKUP))
    changes.push({
      op: 'set',
      config: 'firewall',
      section: zone['.name'],
      values: { network: [...list(zone, 'network'), BACKUP] },
    });
  return changes;
}

export function removeChanges(c: UsbConfig): Change[] {
  if (!canManageBackup(c) || !backupOf(c)) return [];
  const changes: Change[] = [{ op: 'delete', config: 'network', section: BACKUP }];
  const zone = c.zone;
  if (zone !== undefined && list(zone, 'network').includes(BACKUP))
    changes.push({
      op: 'set',
      config: 'firewall',
      section: zone['.name'],
      values: { network: list(zone, 'network').filter((n) => n !== BACKUP) },
    });
  return changes;
}
