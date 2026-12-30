// mwan3 needs the name on which netifd actually installs the address.
import { bool, type Section, str } from '@/lib/api/uci';
import { isModem, MARK, type UsbForm } from '../usb-internet/model';

/** Whether an edit would change the modem link Multi-WAN monitors. */
export function connectionKind(f: Pick<UsbForm, 'usbKind' | 'ipType'>): 'plain' | 'ipv4' | 'ipv6' {
  return isModem(f.usbKind) ? (f.ipType === 'ipv6' ? 'ipv6' : 'ipv4') : 'plain';
}

/** Keep dual-stack modems on IPv4 as before. With DHCP off the address is on the parent itself. */
export function modemLink(s: Section): { name: string; family: 'ipv4' | 'ipv6' } | undefined {
  const proto = str(s, 'proto');
  if (!bool(s, MARK) || (proto !== 'qmi' && proto !== 'mbim')) return undefined;
  const v6 = str(s, 'pdptype') === 'ipv6';
  // Without explicit DHCPv6, monitor the parent. mwan3 also checks for
  // a dynamic _6 when resolving a parent's IPv6 address.
  const dynamic = v6 ? bool(s, 'dhcpv6') : bool(s, 'dhcp', true);
  return { name: s['.name'] + (dynamic ? (v6 ? '_6' : '_4') : ''), family: v6 ? 'ipv6' : 'ipv4' };
}

/** Every name the interface `name`'s link can have. */
export const linkNames = (name: string): string[] => [name, `${name}_4`, `${name}_6`];

/** Whether `link` is the main connection's. */
export const isMainLink = (link: string): boolean => linkNames('wan').includes(link);

/** The main connection's link while Multi-WAN is on and has it; '' otherwise. */
export function mainLink(mwan3: readonly Section[]): string {
  if (
    !bool(
      mwan3.find((s) => s['.name'] === 'globals'),
      'enabled',
    )
  )
    return '';
  return mwan3.find((s) => s['.type'] === 'interface' && bool(s, 'mf_managed') && isMainLink(s['.name']))?.['.name'] ?? '';
}
