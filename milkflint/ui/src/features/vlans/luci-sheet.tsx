// A subnet made in LuCI on a device of its own (not one of the LAN bridge's
// VLANs): shown as it is, as these pages don't write it. LuCI keeps it.
import { ExternalLinkIcon, WifiIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { InfoRow } from '@/components/card-heading';
import { EditorSheet } from '@/components/editor-sheet';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import type { LuciSubnet } from './model';
import { networkText, poolLabel, portsText } from './subnets';

/** LuCI's Interfaces page, where it's edited. */
export const LUCI_INTERFACES = '/cgi-bin/luci/admin/network/network';

export function LuciSheet({ subnet, onClose }: { subnet: LuciSubnet; onClose: () => void }): ReactElement {
  const labels = subnet.ports.map((p) => (/^lan\d+$/.test(p) ? `LAN ${p.slice(3)}` : p));
  return (
    <EditorSheet
      title={subnet.name}
      description="Set up in LuCI, so it’s shown here as it is: LuCI changes it."
      onClose={onClose}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Close
          </Button>
          <Button asChild>
            <a href={LUCI_INTERFACES}>
              Open in LuCI <ExternalLinkIcon />
            </a>
          </Button>
        </>
      }
    >
      <div className="px-6 py-5">
        <div className="border-t">
          <InfoRow label="Interface">
            <span className="font-mono text-xs">{subnet.name}</span>
          </InfoRow>
          <InfoRow label="Device">
            <span className="font-mono text-xs">{subnet.device}</span>
          </InfoRow>
          <InfoRow label="Addresses">
            <span className="font-mono text-xs">{networkText(subnet.ipaddr, subnet.prefix)}</span>
          </InfoRow>
          <InfoRow label="Router address">
            <span className="font-mono text-xs">{subnet.ipaddr}</span>
          </InfoRow>
          <InfoRow label="Hands out">{subnet.pool === undefined ? 'No addresses (DHCP off)' : poolLabel(subnet.pool)}</InfoRow>
          <InfoRow label="Ports">{labels.length === 0 ? 'None' : portsText(labels)}</InfoRow>
          <InfoRow label="Wi-Fi">
            {subnet.ssids.length === 0 ? (
              'None'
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
    </EditorSheet>
  );
}
