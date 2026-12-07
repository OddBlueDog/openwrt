// Remove a subnet, guest network or not: everything it's made of goes, here
// and in LuCI (its VLAN, address, DHCP, firewall zone and rules, Wi-Fi and
// speed limit), and ports it was the only subnet of go back to the main
// network. Asked first, as it can't be undone, with what it does to devices
// and whether it could lose this page, as a save says them: both Subnets &
// VLANs and Guest Wi-Fi use it.
import type { ReactElement } from 'react';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import type { ExtraId } from '../networks';
import { toForm, type VlanData, withoutNetwork } from './model';
import { pageHost } from '@/lib/router-url';
import { type RiskEnv, saveRisks } from './risks';
import { SaveNote } from './sheet-parts';

export function RemoveDialog({
  data,
  id,
  links,
  onCancel,
  onRemove,
}: {
  data: VlanData;
  /** the subnet being removed; undefined: the dialog is closed */
  id: ExtraId | undefined;
  links?: RiskEnv['links'];
  onCancel: () => void;
  onRemove: () => void;
}): ReactElement {
  const net = data.nets.find((n) => n.id === id);
  const label = net === undefined ? 'this subnet' : net.form.label.trim() === '' ? net.id : net.form.label.trim();
  const saved = toForm(data);
  const risks =
    id === undefined
      ? { lockouts: [], warnings: [] }
      : saveRisks(withoutNetwork(saved, id), saved, data, { here: pageHost(), links });
  return (
    <Dialog
      open={net !== undefined}
      onOpenChange={(o) => {
        if (!o) onCancel();
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Remove {label}?</DialogTitle>
          <DialogDescription>
            Its VLAN, address, DHCP, firewall zone and rules, Wi-Fi and speed limit all go, here and in LuCI. Ports it was the
            only subnet of go back to your main network. To only pause it, turn its Wi-Fi off instead.
          </DialogDescription>
        </DialogHeader>
        <SaveNote title="When it’s removed" warnings={risks.warnings} lockouts={risks.lockouts} />
        <DialogFooter>
          <Button variant="ghost" onClick={onCancel}>
            Cancel
          </Button>
          <Button variant="destructive" onClick={onRemove}>
            Remove
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
