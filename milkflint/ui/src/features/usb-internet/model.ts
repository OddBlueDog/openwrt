// A connection over the USB port: the form for a modem or a tethered phone,
// the netifd interface it saves (qmi, mbim or dhcp, which LuCI shows too)
// and the words for what's plugged in.
import { z } from 'zod';
import { tx } from '@/i18n/core';
import type { Values } from '@/lib/api/owned';
import { bool, type Section, str } from '@/lib/api/uci';
import type { UsbStatus } from './api';

/** Set on an interface made for the USB port; the router reads it (netifd.rs). */
export const MARK = 'mf_usb';
const MODEM_DEVICE = '/dev/cdc-wdm0';
const PHONE_DEVICE = 'usb0';
/** A modem's network device, as Linux's qmi_wwan and cdc_mbim name the first. */
const MODEM_NET_DEVICE = 'wwan0';

export const usbFields = z.object({
  /** what the interface is for: the saved one, else what's plugged in; '' while neither */
  usbKind: z.enum(['', 'qmi', 'mbim', 'phone']),
  usbDevice: z.string(),
  apn: z.string(),
  apnUser: z.string(),
  apnPassword: z.string(),
  apnAuth: z.string(),
  /** typed to set it: never read back, never written to the router's config */
  pin: z.string(),
  ipType: z.enum(['ipv4v6', 'ipv4', 'ipv6']),
  roaming: z.boolean(),
});

export type UsbForm = z.output<typeof usbFields>;
export type UsbKind = UsbForm['usbKind'];

export const isModem = (kind: UsbKind): boolean => kind === 'qmi' || kind === 'mbim';

/** The network device `f`'s connection comes in on. */
export const netDevice = (f: UsbForm): string =>
  isModem(f.usbKind) ? MODEM_NET_DEVICE : f.usbDevice === '' ? PHONE_DEVICE : f.usbDevice;

export function kindOf(status: UsbStatus | null | undefined): UsbKind {
  if (status === null || status === undefined || status.kind === 'none') return '';
  return status.kind === 'iphone' ? 'phone' : status.kind;
}

/** Whether `s` is an interface for something on the USB port: the pages' own, or a modem's made in LuCI. */
export function isUsbInterface(s: Section | undefined): boolean {
  const proto = str(s, 'proto');
  return proto === 'qmi' || proto === 'mbim' || (proto === 'dhcp' && bool(s, MARK));
}

/** The form for `iface` (which may not be for USB yet) and what's on the port. */
export function usbForm(iface: Section | undefined, status: UsbStatus | null): UsbForm {
  const saved = isUsbInterface(iface) ? iface : undefined;
  const proto = str(saved, 'proto');
  const kind: UsbKind = proto === 'qmi' || proto === 'mbim' ? proto : proto === 'dhcp' ? 'phone' : kindOf(status);
  const pdp = str(saved, 'pdptype');
  return {
    usbKind: kind,
    usbDevice: str(saved, 'device') ?? status?.device ?? '',
    apn: str(saved, 'apn') ?? '',
    apnUser: str(saved, 'username') ?? '',
    apnPassword: str(saved, 'password') ?? '',
    apnAuth: str(saved, 'auth') ?? 'pap',
    pin: '',
    // qmi calls IPv4 alone "ip", mbim "ipv4"
    ipType: pdp === 'ip' || pdp === 'ipv4' ? 'ipv4' : pdp === 'ipv6' ? 'ipv6' : 'ipv4v6',
    roaming: bool(saved, 'allow_roaming'),
  };
}

/** What's wrong with the form, by field. */
export function usbErrors(f: UsbForm): Partial<Record<keyof UsbForm, string>> {
  const e: Partial<Record<keyof UsbForm, string>> = {};
  if (f.usbKind === '') e.usbKind = tx('usb-internet', 'validate.nothing');
  if (!isModem(f.usbKind)) return e;
  if (f.apn === '') e.apn = tx('usb-internet', 'validate.apn');
  // the router's commands take these as separate words
  else if (/\s/.test(f.apn)) e.apn = tx('usb-internet', 'validate.apnSpaces');
  if (f.pin !== '' && !/^\d{4,8}$/.test(f.pin)) e.pin = tx('usb-internet', 'validate.pin');
  return e;
}

const MODEM_OPTIONS = ['apn', 'auth', 'username', 'password', 'pdptype', 'allow_roaming'] as const;

/**
 * The options `f` puts on an interface, over whatever `before` had; undefined
 * values are unset. A typed PIN replaces one set in LuCI, which netifd would
 * send itself.
 */
export function usbValues(f: UsbForm): Values {
  const modem = isModem(f.usbKind);
  const signIn = modem && f.apnUser !== '';
  const values: Values = {
    proto: f.usbKind === 'phone' ? 'dhcp' : f.usbKind,
    device: f.usbDevice !== '' ? f.usbDevice : modem ? MODEM_DEVICE : PHONE_DEVICE,
    [MARK]: '1',
    apn: modem ? f.apn : undefined,
    auth: signIn ? f.apnAuth : undefined,
    username: signIn ? f.apnUser : undefined,
    password: signIn ? f.apnPassword : undefined,
    pdptype: modem ? (f.ipType === 'ipv4' && f.usbKind === 'qmi' ? 'ip' : f.ipType) : undefined,
    allow_roaming: modem && f.roaming ? '1' : undefined,
  };
  if (!modem || f.pin !== '') values['pincode'] = undefined;
  return values;
}

/** What a USB connection leaves on an interface, unset when it goes back to a cable. */
export const USB_ONLY: readonly string[] = [
  MARK,
  'mf_port',
  'mf_ipv6',
  'pincode',
  ...MODEM_OPTIONS.filter((o) => o !== 'username' && o !== 'password'),
];

/** The kind of thing on the port, in words. */
export function kindName(kind: UsbStatus['kind']): string {
  switch (kind) {
    case 'qmi':
    case 'mbim':
      return tx('usb-internet', 'kind.modem');
    case 'phone':
      return tx('usb-internet', 'kind.phone');
    case 'iphone':
      return tx('usb-internet', 'kind.iphone');
    case 'none':
      return tx('usb-internet', 'kind.none');
  }
}

export type Strength = 'good' | 'fair' | 'weak';

/** How strong a signal is, from its reference power (dBm), by the usual 4G and 5G thresholds. */
export function strength(rsrp: number): Strength {
  return rsrp >= -90 ? 'good' : rsrp >= -105 ? 'fair' : 'weak';
}

export const strengthName = (s: Strength): string =>
  s === 'good'
    ? tx('usb-internet', 'signal.good')
    : s === 'fair'
      ? tx('usb-internet', 'signal.fair')
      : tx('usb-internet', 'signal.weak');

/** "EE · 4G band 3", as far as the modem says. */
export function networkLine(m: NonNullable<UsbStatus['modem']>): string | undefined {
  const network =
    m.network === null
      ? undefined
      : m.band === null
        ? m.network
        : tx('usb-internet', 'signal.band', { network: m.network, band: m.band });
  const parts = [m.carrier, network, m.roaming === true ? tx('usb-internet', 'signal.roaming') : undefined];
  const line = parts.filter((p) => p !== null && p !== undefined).join(' · ');
  return line === '' ? undefined : line;
}

/** Why the SIM isn't connecting, when it's the SIM; `ask`: the user may let the last try be used. */
export function simProblem(m: NonNullable<UsbStatus['modem']>): { text: string; ask: boolean } | undefined {
  const say = (text: string, ask = false) => ({ text, ask });
  if (m.sim === 'missing') return say(tx('usb-internet', 'sim.missing'));
  if (m.sim === 'puk') return say(tx('usb-internet', 'sim.puk'));
  if (m.sim !== 'pin') return undefined;
  if (m.pin === 'refused') return say(tx('usb-internet', 'sim.refused'));
  if (m.pin === 'lasttry') return say(tx('usb-internet', 'sim.lastTry'), true);
  if (m.pin === 'unset') return say(tx('usb-internet', 'sim.locked'));
  return undefined;
}

/** `saved` with what's plugged in, while nothing is saved for the USB port yet. */
export function withPlugged<T extends UsbForm>(saved: T, status: UsbStatus | null | undefined): T {
  const kind = kindOf(status);
  return saved.usbKind !== '' || kind === '' ? saved : { ...saved, usbKind: kind, usbDevice: status?.device ?? '' };
}

/** The form alone, as Multi-WAN's sheet checks it. */
export const usbFormSchema = usbFields.superRefine((f, ctx) => {
  for (const [path, message] of Object.entries(usbErrors(f))) ctx.addIssue({ code: 'custom', path: [path], message });
});
