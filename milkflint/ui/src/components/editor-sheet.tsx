// An editor over the page: a heading, the form scrolling under it, and a
// footer with the status on the left (a Delete button, what's left to fix)
// and the actions on the right. A list's row opens one as a side sheet; an
// editor that needs the width (the router's ports side by side) is a large
// dialog in the middle of the page.
import { type ReactElement, type ReactNode, useId } from 'react';
import { Dialog, DialogContent } from '@/components/ui/dialog';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { cn } from '@/lib/utils';

interface EditorProps {
  title: string;
  description: ReactNode;
  children: ReactNode;
  /** the footer's left: a Delete button, what's left to fix */
  status?: ReactNode;
  actions: ReactNode;
  onClose: () => void;
}

/** The heading, the body that scrolls, and the footer that stays in reach. */
function EditorParts({
  id,
  title,
  description,
  children,
  status,
  actions,
}: Omit<EditorProps, 'onClose'> & { id: string }): ReactElement {
  return (
    <>
      <div className="border-b px-6 py-4">
        <SheetTitle>{title}</SheetTitle>
        <SheetDescription id={id} className="mt-0.5 pr-6">
          {description}
        </SheetDescription>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">{children}</div>
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2 border-t px-6 py-3">
        <div className="flex min-w-0 items-center gap-3">{status}</div>
        <div className="ml-auto flex gap-2">{actions}</div>
      </div>
    </>
  );
}

/** Focuses the editor itself as it opens, not its first control. */
function focusItself(e: Event): void {
  e.preventDefault();
  if (e.currentTarget instanceof HTMLElement) e.currentTarget.focus();
}

/** An editor in a side sheet. */
export function EditorSheet({
  onClose,
  focusSheet = false,
  ...parts
}: EditorProps & {
  /**
   * Opens with the sheet itself focused rather than its first field, which
   * Radix would select (one key press would replace a saved name). Tab
   * still goes into the form.
   */
  focusSheet?: boolean;
}): ReactElement {
  const id = useId();
  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <SheetContent aria-describedby={id} {...(focusSheet && { onOpenAutoFocus: focusItself })}>
        <EditorParts id={id} {...parts} />
      </SheetContent>
    </Sheet>
  );
}

/**
 * An editor in a large dialog: the whole screen on a phone. It hangs from
 * near the top, so a part that opens inside grows it downwards and nothing
 * already on screen moves. It opens with itself focused, as its first
 * control may be a port that one key press would change.
 */
export function EditorDialog({
  onClose,
  size = 'lg',
  edited = false,
  ...parts
}: EditorProps & {
  /** lg: room for two columns; md: one column of rows */
  size?: 'md' | 'lg';
  /** there are edits to lose: pressing beside the dialog doesn't close it */
  edited?: boolean;
}): ReactElement {
  const id = useId();
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent
        aria-describedby={id}
        onOpenAutoFocus={focusItself}
        onInteractOutside={(e) => {
          if (edited) e.preventDefault();
        }}
        className={cn(
          'top-0 flex h-dvh max-w-none translate-y-0 flex-col gap-0 overflow-hidden rounded-none border-0 p-0 outline-none',
          'sm:top-[5dvh] sm:h-auto sm:max-h-[90dvh] sm:rounded-xl sm:border',
          size === 'lg' ? 'sm:max-w-[min(66rem,calc(100%-2rem))]' : 'sm:max-w-[min(46rem,calc(100%-2rem))]',
        )}
      >
        <EditorParts id={id} {...parts} />
      </DialogContent>
    </Dialog>
  );
}
