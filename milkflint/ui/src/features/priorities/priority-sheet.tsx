import { tx } from '@/i18n/core';
import { type ReactElement, type ReactNode, useRef } from 'react';
import { Button } from '@/components/ui/button';
import { Sheet, SheetContent } from '@/components/ui/sheet';

// Several shortcuts can lead to the same sheet. Return to the one that
// opened it, and avoid raising the phone keyboard just to read the guide.
export function PrioritySheet({
  children,
  close,
  draft = false,
}: {
  children: ReactNode;
  close: () => void;
  draft?: boolean;
}): ReactElement {
  const trigger = useRef<HTMLElement | null>(null);
  return (
    <Sheet
      open
      onOpenChange={(on) => {
        if (!on) close();
      }}
    >
      <SheetContent
        onOpenAutoFocus={(event) => {
          trigger.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
          if (!draft && event.target instanceof HTMLElement) {
            event.preventDefault();
            event.target.focus();
          }
        }}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          if (trigger.current?.isConnected === true && document.activeElement === document.body)
            trigger.current.focus({ preventScroll: true });
        }}
      >
        <div className="grid min-w-0 auto-rows-max grid-cols-1 gap-5 overflow-y-auto p-5 text-sm wrap-anywhere">{children}</div>
        {draft && (
          <div className="mt-auto flex justify-end border-t p-4">
            <Button type="button" onClick={close}>
              {tx('priorities', 'prioritySheet.done')}
            </Button>
          </div>
        )}
      </SheetContent>
    </Sheet>
  );
}
