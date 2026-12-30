import { tx } from '@/i18n/core';
import { ChevronRightIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { Button } from '@/components/ui/button';
import { ConfirmDialog } from './firewall/parts';
import { type PriorityEntry, useOpenPriorities } from './priority-entry';

/** Going to another feature unmounts the current form. Get a deliberate
 * choice before discarding edits, including edits in a hidden tab. */
export function LeaveForPriorities({ onClose, onConfirm }: { onClose: () => void; onConfirm: () => void }): ReactElement {
  return (
    <ConfirmDialog
      title={tx('api', 'priorityShortcut.discardYourChanges')}
      action={tx('components', 'action.DiscardAndContinue')}
      onClose={onClose}
      onConfirm={onConfirm}
    >
      <p>{tx('api', 'priorityShortcut.openingTrafficPrioritiesWillDiscardUnsavedChanges')}</p>
    </ConfirmDialog>
  );
}

export function PriorityShortcut({ entry, dirty, label }: { entry: PriorityEntry; dirty: boolean; label: string }): ReactElement {
  const open = useOpenPriorities();
  const [leaving, setLeaving] = useState(false);
  return (
    <>
      <Button
        className="h-auto w-fit justify-start gap-0.5 text-left whitespace-normal"
        variant="link"
        type="button"
        onClick={() => {
          if (dirty) setLeaving(true);
          else open(entry);
        }}
      >
        {label}
        <ChevronRightIcon aria-hidden />
      </Button>
      {leaving && (
        <LeaveForPriorities
          onClose={() => {
            setLeaving(false);
          }}
          onConfirm={() => {
            open(entry);
          }}
        />
      )}
    </>
  );
}
