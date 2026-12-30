import { tx } from '@/i18n/core';
// A subnet made in LuCI on a device of its own (not one of the LAN bridge's
// VLANs): shown as it is, as these pages don't write it. LuCI keeps it.
import { ExternalLinkIcon, WifiIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { InfoRow } from '@/components/card-heading';
import { EditorDialog } from '@/components/editor-sheet';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import type { LuciSubnet } from './model';
import { networkText, poolLabel, portsText } from './subnets';

/** LuCI's Interfaces page, where it's edited. */
export const LUCI_INTERFACES = '/cgi-bin/luci/admin/network/network';

export function LuciSheet({ subnet, onClose }: { subnet: LuciSubnet; onClose: () => void }): ReactElement {
  const labels = subnet.ports.map((p) => (/^lan\d+$/.test(p) ? `LAN ${p.slice(3)}` : p));
  return (
    <EditorDialog
      size="md"
      title={subnet.name}
      description={tx('vlans', 'luciSheet.setUpInLuCISoItsShown')}
      onClose={onClose}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'close')}
          </Button>
          <Button asChild>
            <a href={LUCI_INTERFACES}>
              {tx('vlans', 'luciSheet.openInLuCI')} <ExternalLinkIcon />
            </a>
          </Button>
        </>
      }
    >
      <div className="px-6 py-5">
        <div className="border-t">
          <InfoRow label={tx('vlans', 'luciSheet.interface')}>
            <span className="font-mono text-xs">{subnet.name}</span>
          </InfoRow>
          <InfoRow label={tx('vlans', 'luciSheet.device')}>
            <span className="font-mono text-xs">{subnet.device}</span>
          </InfoRow>
          <InfoRow label={tx('vlans', 'luciSheet.addresses')}>
            <span className="font-mono text-xs">{networkText(subnet.ipaddr, subnet.prefix)}</span>
          </InfoRow>
          <InfoRow label={tx('vlans', 'luciSheet.routerAddress')}>
            <span className="font-mono text-xs">{subnet.ipaddr}</span>
          </InfoRow>
          <InfoRow label={tx('vlans', 'luciSheet.handsOut')}>
            {subnet.pool === undefined ? tx('vlans', 'luciSheet.noAddressesDHCPOff') : poolLabel(subnet.pool)}
          </InfoRow>
          <InfoRow label={tx('vlans', 'luciSheet.ports')}>
            {labels.length === 0 ? tx('vlans', 'luciSheet.none') : portsText(labels)}
          </InfoRow>
          <InfoRow label={tx('menu', 'group.wifi')}>
            {subnet.ssids.length === 0 ? (
              tx('vlans', 'luciSheet.none')
            ) : (
              <span className="inline-flex flex-wrap justify-end gap-1.5">
                {subnet.ssids.map((s) => (
                  <Badge key={s} variant="secondary">
                    <WifiIcon className="size-3" aria-hidden="true" />
                    {s}
                  </Badge>
                ))}
              </span>
            )}
          </InfoRow>
        </div>
      </div>
    </EditorDialog>
  );
}
