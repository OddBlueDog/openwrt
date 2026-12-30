import { tx } from '@/i18n/core';
// "Details", which opens the UPS's panel, as Home's widget and About show it.
import { ChevronRightIcon } from 'lucide-react';
import { type ReactElement, Suspense, useState } from 'react';
import type { UpsStatus } from './api';
import { UpsSheet } from './ups-sheet';

export function UpsButton({ status }: { status: UpsStatus }): ReactElement {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        aria-haspopup="dialog"
        onClick={() => {
          setOpen(true);
        }}
        className="inline-flex min-h-6 min-w-6 cursor-pointer items-center justify-center gap-0.5 text-sm font-medium link"
      >
        <span className="narrow:in-data-[slot=widget-aside]:sr-only">{tx('ups', 'details')}</span>
        <ChevronRightIcon className="size-4" aria-hidden="true" />
      </button>
      {open && (
        <Suspense>
          <UpsSheet
            status={status}
            onClose={() => {
              setOpen(false);
            }}
          />
        </Suspense>
      )}
    </>
  );
}
