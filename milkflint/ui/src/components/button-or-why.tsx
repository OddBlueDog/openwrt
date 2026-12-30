// A button that can't be used for now, and says why: on hover, on focus, and on
// a tap, as a phone has no hover. It's aria-disabled rather than disabled: a
// disabled button gets no pointer events, and so no tooltip.
import { type ComponentProps, type ReactElement, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';

export function ButtonOrWhy({
  why,
  onClick,
  className,
  ...props
}: ComponentProps<typeof Button> & {
  /** why it can't be used; undefined when it can */
  why: string | undefined;
}): ReactElement {
  const [open, setOpen] = useState(false);
  if (why === undefined) return <Button className={className} onClick={onClick} {...props} />;
  return (
    <Tooltip open={open} onOpenChange={setOpen}>
      <TooltipTrigger asChild>
        <Button
          {...props}
          aria-disabled
          // as a disabled button looks (ui/button.tsx)
          className={cn(
            className,
            'cursor-not-allowed border-transparent bg-muted text-muted-foreground shadow-none hover:border-transparent hover:bg-muted',
          )}
          onClick={(e) => {
            // the tooltip would close on a press
            e.preventDefault();
            setOpen(true);
          }}
        />
      </TooltipTrigger>
      <TooltipContent>{why}</TooltipContent>
    </Tooltip>
  );
}
