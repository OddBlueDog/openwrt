// The notice a VPN page shows where a VPN is being turned on while others
// run: which, and what running several costs (vpn-running.ts says it).
import { TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Note } from '@/components/note';
import type { TunnelKind } from './vpn-client/sections';
import { othersText, type RunningVpn } from './vpn-running';

/**
 * Shown where a VPN is being turned on while others run (or will, once
 * saved): `others` leaves the one being turned on out. Nothing when there
 * are none.
 */
export function OtherVpnsNote({
  others,
  kind,
  className,
}: {
  others: readonly RunningVpn[];
  kind: TunnelKind;
  className?: string | undefined;
}): ReactElement | null {
  if (others.length === 0) return null;
  return (
    <Note tone="warning" icon={<TriangleAlertIcon />} {...(className === undefined ? {} : { className })}>
      {othersText(others, kind)}
    </Note>
  );
}
