import { tx } from '@/i18n/core';
// What every Subnets & VLANs sheet has: the footer's status (why a save
// failed, or what's left to fix), its Cancel and Save, and what saving does
// to devices. A save that could lose this page (the main network off every
// port, the router off its own VLAN) asks first; it's still allowed.
import { CircleAlertIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useState } from 'react';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import type { VlanSheet } from './use-vlan-sheet';

export function SheetStatus({
  sheet,
  children,
}: {
  sheet: Pick<VlanSheet, 'failed' | 'firstError'>;
  children?: ReactNode;
}): ReactElement {
  return (
    <>
      {children}
      {sheet.failed !== undefined && <p className="text-xs font-medium text-destructive">{sheet.failed}</p>}
      {sheet.failed === undefined && sheet.firstError !== undefined && (
        <p className="text-xs text-muted-foreground">{sheet.firstError}</p>
      )}
    </>
  );
}

/** "You may lose this page": what could, and Save anyway. */
export function LockoutDialog({
  lockouts,
  open,
  onCancel,
  onConfirm,
}: {
  lockouts: readonly string[];
  open: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}): ReactElement {
  return (
    <Dialog
      open={open}
      onOpenChange={(o) => {
        if (!o) onCancel();
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{tx('vlans', 'sheetParts.youMayLoseThisPage')}</DialogTitle>
          <DialogDescription>{tx('vlans', 'sheetParts.thisIsAllowedAndSometimesWhatYou')}</DialogDescription>
        </DialogHeader>
        <ul className="flex list-disc flex-col gap-1.5 pl-5 text-sm">
          {lockouts.map((l) => (
            <li key={l}>{l}</li>
          ))}
        </ul>
        <DialogFooter>
          <Button variant="ghost" onClick={onCancel}>
            {tx('common', 'cancel')}
          </Button>
          <Button variant="destructive" onClick={onConfirm}>
            {tx('vlans', 'sheetParts.saveAnyway')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function SheetActions({ sheet, save, onClose }: { sheet: VlanSheet; save: string; onClose: () => void }): ReactElement {
  const [asking, setAsking] = useState(false);
  return (
    <>
      <Button variant="ghost" onClick={onClose}>
        {tx('common', 'cancel')}
      </Button>
      <Button
        disabled={sheet.firstError !== undefined || sheet.submitting || sheet.changes.length === 0}
        onClick={() => {
          if (sheet.lockouts.length > 0) setAsking(true);
          else sheet.save();
        }}
      >
        {save}
      </Button>
      <LockoutDialog
        lockouts={sheet.lockouts}
        open={asking}
        onCancel={() => {
          setAsking(false);
        }}
        onConfirm={() => {
          setAsking(false);
          sheet.save();
        }}
      />
    </>
  );
}

/** What saving does to devices, and what it could lose: the page first, then devices left without an address or the router. */
export function SaveNote({
  warnings,
  lockouts = [],
  title = tx('vlans', 'sheetParts.whenYouSave'),
}: {
  warnings: readonly string[];
  lockouts?: readonly string[];
  /** what the warnings come under */
  title?: string;
}): ReactElement | null {
  if (warnings.length === 0 && lockouts.length === 0) return null;
  return (
    <div className="flex flex-col gap-4">
      {lockouts.length > 0 && (
        <Note tone="destructive" icon={<CircleAlertIcon />} title={tx('vlans', 'sheetParts.youMayLoseThisPage')}>
          <ul className="flex list-disc flex-col gap-1 pl-4">
            {lockouts.map((l) => (
              <li key={l}>{l}</li>
            ))}
          </ul>
        </Note>
      )}
      {warnings.length > 0 && (
        <Note tone="warning" icon={<TriangleAlertIcon />} title={title}>
          <ul className="flex list-disc flex-col gap-1 pl-4">
            {warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        </Note>
      )}
    </div>
  );
}
