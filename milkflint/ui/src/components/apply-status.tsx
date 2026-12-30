import { tx } from '@/i18n/core';
import type { UseMutationResult } from '@tanstack/react-query';
import { CheckCircle2Icon, LoaderCircleIcon, TriangleAlertIcon, XIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useEffect, useMemo, useState } from 'react';
import type { ApplyState } from '@/hooks/use-apply';
import { T, useT } from '@/i18n';
import { cn, errorMessage } from '@/lib/utils';

/** How long "Saved and applied" stays before it goes. Errors and moves stay until dismissed. */
const DONE_MS = 6000;

/** A page with its own save mutation. Keep the same notice through edits
 * and live updates so they can't reset its timer or cancel a dismissal. */
export function MutationApplyStatus({
  mutation,
}: {
  mutation: Pick<UseMutationResult, 'status' | 'error' | 'submittedAt'>;
}): ReactElement {
  const { status, error, submittedAt } = mutation;
  const state = useMemo<ApplyState>(() => {
    if (status === 'pending') return { phase: 'applying' };
    if (status === 'error') return { phase: 'failed', message: errorMessage(error) };
    if (status === 'success') return { phase: 'done', nothingChanged: false };
    return { phase: 'idle' };
  }, [status, error]);
  return <ApplyStatus key={submittedAt} state={state} />;
}

function Toast({
  tone,
  icon,
  title,
  children,
  onClose,
}: {
  tone: 'info' | 'success' | 'destructive';
  icon: ReactNode;
  title: string;
  children?: ReactNode;
  onClose?: () => void;
}): ReactElement {
  const t = useT('components');
  return (
    <div
      role={tone === 'destructive' ? 'alert' : 'status'}
      className={cn(
        'pointer-events-auto flex w-full animate-[mf-toast-in_var(--mf-duration-base)_var(--mf-ease-enter)] items-start gap-3 rounded-xl border bg-popover px-4 py-3 text-sm text-popover-foreground shadow-lg sm:w-96',
        tone === 'destructive' && 'border-destructive/40',
      )}
    >
      <span
        className={cn(
          'mt-0.5 shrink-0 [&>svg]:size-4',
          tone === 'success' ? 'text-success' : tone === 'destructive' ? 'text-destructive' : 'text-info',
        )}
      >
        {icon}
      </span>
      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
        <p className="font-semibold">{title}</p>
        {children !== undefined && <div className="text-foreground">{children}</div>}
      </div>
      {onClose !== undefined && (
        <button
          type="button"
          onClick={onClose}
          aria-label={t('applyStatus.dismiss')}
          className="-mt-1 -mr-2 flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
        >
          <XIcon className="size-4" />
        </button>
      )}
    </div>
  );
}

/**
 * What happened to the last save, as a toast at the bottom of the screen,
 * beside where Save was pressed, however long the page. A page renders it
 * anywhere; it places itself.
 */
export function ApplyStatus({ state }: { state: ApplyState }): ReactElement | null {
  const t = useT('components');
  const [hidden, setHidden] = useState<ApplyState | undefined>(undefined);
  useEffect(() => {
    if (state.phase !== 'done') return;
    const timer = window.setTimeout(() => {
      setHidden(state);
    }, DONE_MS);
    return () => {
      window.clearTimeout(timer);
    };
  }, [state]);
  if (state.phase === 'idle' || hidden === state) return null;
  const close = (): void => {
    setHidden(state);
  };

  let toast: ReactElement;
  switch (state.phase) {
    case 'applying':
      toast = <Toast tone="info" icon={<LoaderCircleIcon className="animate-spin" />} title={t('applyStatus.applying')} />;
      break;
    case 'done':
      toast = (
        <Toast
          tone="success"
          icon={<CheckCircle2Icon />}
          title={
            state.title ??
            (state.nothingChanged ? tx('components', 'applyStatus.nothingChanged') : tx('components', 'applyStatus.done'))
          }
          onClose={close}
        >
          {state.note}
        </Toast>
      );
      break;
    case 'moved':
      toast = (
        <Toast tone="info" icon={<CheckCircle2Icon />} title={t('applyStatus.moved.title')}>
          <T
            ns="components"
            k="applyStatus.moved.body"
            values={{
              url: state.url,
              link: (c) => (
                <a href={state.url} className="font-medium text-primary underline">
                  {c}
                </a>
              ),
            }}
          />
        </Toast>
      );
      break;
    case 'failed':
      toast = (
        <Toast
          tone="destructive"
          icon={<TriangleAlertIcon />}
          title={state.title ?? tx('components', 'applyStatus.failed')}
          onClose={close}
        >
          {state.message}
        </Toast>
      );
      break;
  }
  return (
    <div data-slot="toasts" className="pointer-events-none fixed inset-x-4 bottom-4 z-40 flex justify-end sm:inset-x-6">
      {toast}
    </div>
  );
}
