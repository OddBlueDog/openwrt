// A device in Remote access's one list, whichever server it's on, and the
// words both its row and its sheet use.
import { UbusError, UbusStatus } from '@/lib/ubus';
import { errorMessage } from '@/lib/utils';
import type { Kind } from './model';

export type Tone = 'connected' | 'seen' | 'never' | 'paused' | 'off';

export interface DeviceState {
  tone: Tone;
  text: string;
  /** where it connects from, while it's connected */
  from?: string;
}

/** One device in the list, whichever server it's on. */
export interface Row {
  kind: Kind;
  section: string;
  label: string;
  ip: string;
  enabled: boolean;
  state: DeviceState;
  /** what it carried, down and up; undefined when it hasn't connected */
  traffic: { down: number; up: number } | undefined;
}

export const KIND_NAME: Record<Kind, string> = { wireguard: 'WireGuard', openvpn: 'OpenVPN' };

/**
 * The address a device connects from, without its port or OpenVPN's protocol
 * prefix. Both always end in a port: WireGuard's endpoint brackets an IPv6
 * address ([2001:db8::5]:51820), OpenVPN's status doesn't (2001:db8::5:1194).
 */
export function hostOf(real: string): string {
  const s = real.replace(/^(udp|tcp)[46]?(-server|-client)?:/i, '');
  const bracketed = /^\[([^\]]+)\]/.exec(s);
  return (bracketed?.[1] ?? s.replace(/:\d+$/, '')).replace(/^::ffff:/i, '');
}

/** The router couldn't be asked: its OpenVPN part (milkflint.openvpn) isn't on it, or not yet. */
export function ovpnMessage(err: unknown, what: string): string {
  if (
    err instanceof UbusError &&
    (err.code === UbusStatus.notFound || err.code === UbusStatus.methodNotFound || err.code === UbusStatus.permissionDenied)
  )
    return `The router couldn’t ${what}: its OpenVPN part (milkflint.openvpn) didn’t answer. Upgrade MilkFlint to get it.`;
  return errorMessage(err);
}
