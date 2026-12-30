import { tx } from '@/i18n/core';
// The page's opening answer: what runs now and, once an image is here, what
// it would run instead.
import { ArrowDownIcon, ArrowRightIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Badge } from '@/components/ui/badge';
import { Card } from '@/components/ui/card';
import type { Board } from '@/lib/api/system';
import { cn } from '@/lib/utils';
import { type Firmware, type Image, shortName } from './model';

function Side({
  second = false,
  label,
  name,
  badge,
  children,
}: {
  label: string;
  name: ReactNode;
  badge?: ReactNode;
  /** after the arrow, so with room for it */
  second?: boolean;
  children: ReactNode;
}): ReactElement {
  return (
    <div
      className={cn(
        'flex min-w-0 flex-1 flex-col gap-1 px-5 py-4',
        second && 'animate-[mf-fade-in_var(--mf-duration-slow)_var(--mf-ease-standard)] md:pl-9',
      )}
    >
      <dt className="text-sm text-muted-foreground">{label}</dt>
      <dd className="flex min-w-0 flex-col gap-1">
        <span className="flex min-h-7 min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1 text-xl font-semibold tracking-tight tabular">
          <span className="min-w-0 break-words">{name}</span>
          {badge}
        </span>
        <span className="text-sm text-muted-foreground tabular">{children}</span>
      </dd>
    </div>
  );
}

/** What's known of these, on one line; a dash when nothing is. */
const line = (...parts: (string | null | undefined)[]): string => {
  const known = parts.filter((p) => p !== null && p !== undefined && p !== '');
  return known.length === 0 ? '—' : known.join(' · ');
};

function DirectionBadge({ image }: { image: Image }): ReactElement | null {
  switch (image.direction) {
    case 'newer':
      return <Badge variant="success">{tx('upgrade', 'choose.newer')}</Badge>;
    case 'older':
      return <Badge variant="warning">{tx('upgrade', 'strip.older')}</Badge>;
    case 'same':
      return <Badge variant="secondary">{tx('upgrade', 'strip.sameVersion')}</Badge>;
    case 'unknown':
      return null;
  }
}

/** A new firmware nobody knows yet: that it's coming, and what's known of it. */
export interface Coming {
  how: string;
  what: string;
}

const NOT_CHOSEN: Coming = {
  get how(): string {
    return tx('upgrade', 'strip.notChosenYet');
  },
  get what(): string {
    return tx('upgrade', 'strip.chooseItBelow');
  },
};

export function FirmwareStrip({
  board,
  now,
  image,
  coming = NOT_CHOSEN,
}: {
  board: Board | undefined;
  now: Firmware | undefined;
  image: Image | null | undefined;
  coming?: Coming | undefined;
}): ReactElement {
  const kernel = now?.kernel ?? board?.kernel;
  const next = image?.firmware ?? undefined;
  return (
    <Card className="gap-0 overflow-hidden py-0">
      <dl className="flex flex-col md:flex-row">
        <Side label={tx('upgrade', 'cell.running')} name={shortName(now) ?? board?.release?.description ?? '—'}>
          {line(kernel === undefined ? undefined : tx('upgrade', 'strip.kernel', { kernel }), now?.revision, board?.model)}
        </Side>
        <div aria-hidden className="relative h-px bg-border md:h-auto md:w-px">
          <span className="absolute top-1/2 left-1/2 flex size-7 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border bg-card text-muted-foreground max-md:left-10">
            <ArrowRightIcon className="size-4 max-md:hidden" />
            <ArrowDownIcon className="size-4 md:hidden" />
          </span>
        </div>
        {image === null || image === undefined ? (
          <Side
            second
            label={tx('upgrade', 'strip.newFirmware')}
            name={<span className="font-normal text-muted-foreground">{coming.how}</span>}
          >
            <span className="break-all">{coming.what}</span>
          </Side>
        ) : (
          <Side
            key={image.sha256}
            second
            label={tx('upgrade', 'strip.newFirmware')}
            name={shortName(next) ?? tx('upgrade', 'strip.unknownFirmware')}
            badge={<DirectionBadge image={image} />}
          >
            {next === undefined
              ? tx('upgrade', 'strip.theRouterCouldntLookIntoThisImage')
              : line(
                  next.kernel === null
                    ? undefined
                    : next.kernel === kernel
                      ? tx('upgrade', 'strip.sameKernel', { kernel: next.kernel })
                      : tx('upgrade', 'strip.kernel', { kernel: next.kernel }),
                  next.revision,
                )}
          </Side>
        )}
      </dl>
    </Card>
  );
}
