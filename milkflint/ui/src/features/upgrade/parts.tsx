import { tx } from '@/i18n/core';
// Small parts the Upgrade page's steps share.
import {
  CheckIcon,
  ChevronDownIcon,
  CircleDashedIcon,
  LoaderCircleIcon,
  ShieldCheckIcon,
  TriangleAlertIcon,
  XIcon,
} from 'lucide-react';
import type { ReactElement, ReactNode, Ref } from 'react';
import { Note } from '@/components/note';
import { CardTitle } from '@/components/ui/card';
import { cn } from '@/lib/utils';
import { type Problem, problemText, type Step, stepNames } from './model';

/** One screen of the way through. */
export interface Screen {
  at: Step;
  title: string;
  about?: ReactNode;
  body: ReactNode;
  foot?: ReactNode;
}

/** The four steps: a bar each that fills as it's done, the current one in ink. */
export function Steps({ at }: { at: Step }): ReactElement {
  return (
    <ol aria-label={tx('upgrade', 'parts.upgradeSteps')} className="grid grid-cols-4 gap-2 border-b px-5 pb-4 sm:gap-3">
      {stepNames().map((name, i) => {
        const done = i < at;
        const current = i === at;
        return (
          <li key={name} aria-current={current ? 'step' : undefined} className="flex min-w-0 flex-col gap-2">
            <span aria-hidden className="h-1 overflow-hidden rounded-full bg-muted forced-colors:border">
              <span
                className={cn(
                  'block h-full origin-left rounded-full bg-primary transition-transform duration-slow ease-standard forced-colors:bg-[Highlight]',
                  done || current ? 'scale-x-100' : 'scale-x-0',
                )}
              />
            </span>
            <span
              className={cn(
                'flex min-w-0 items-center gap-1 text-xs',
                current ? 'font-semibold text-foreground' : 'font-medium text-muted-foreground',
              )}
            >
              {/* on a phone the four words need the room: the filled bar says it */}
              {done && <CheckIcon className="size-3.5 shrink-0 max-sm:hidden" aria-hidden />}
              <span className="truncate">{name}</span>
              {done && <span className="sr-only">{tx('upgrade', 'parts.done')}</span>}
            </span>
          </li>
        );
      })}
    </ol>
  );
}

/** The title of the step under way: a screen reader is told of each new one, and the keyboard goes on from there. */
export function StepHeading({
  title,
  children,
  ref,
}: {
  title: string;
  children?: ReactNode;
  ref?: Ref<HTMLHeadingElement>;
}): ReactElement {
  return (
    <div className="flex flex-col gap-0.5 px-5">
      <CardTitle ref={ref} tabIndex={-1} className="outline-none">
        {title}
      </CardTitle>
      {children !== undefined && <p className="text-sm text-muted-foreground">{children}</p>}
    </div>
  );
}

/** What stopped a step, said once, with what the program that failed said folded under it. */
export function ProblemNote({ problem }: { problem: Problem }): ReactElement {
  const { title, text } = problemText(problem.code);
  return (
    <div role="alert" className="flex flex-col gap-2">
      <Note tone="destructive" icon={<TriangleAlertIcon />} title={title}>
        {text}
      </Note>
      <Said>{problem.detail}</Said>
    </div>
  );
}

/** The step's foot: what's safe right now at the left, what to do next at the right. */
export function StepFoot({
  safety,
  careful = false,
  children,
}: {
  safety: ReactNode;
  /** something that must not be interrupted */
  careful?: boolean;
  children?: ReactNode;
}): ReactElement {
  const Icon = careful ? TriangleAlertIcon : ShieldCheckIcon;
  return (
    <div className="flex flex-col gap-3 border-t px-5 pt-4 sm:flex-row sm:items-center sm:justify-between sm:gap-6">
      <p className="flex items-start gap-2 text-sm text-muted-foreground">
        <Icon className={cn('mt-0.5 size-4 shrink-0', careful && 'text-warning')} aria-hidden />
        <span className={cn(careful && 'font-medium text-foreground')}>{safety}</span>
      </p>
      {children !== undefined && (
        <div className="flex shrink-0 flex-col-reverse gap-2 sm:flex-row sm:justify-end">{children}</div>
      )}
    </div>
  );
}

/** More on something, folded away. */
export function Fold({ label, onOpen, children }: { label: string; onOpen?: () => void; children: ReactNode }): ReactElement {
  return (
    <details
      className="group text-sm open:w-full"
      onToggle={(e) => {
        if (e.currentTarget.open) onOpen?.();
      }}
    >
      <summary className="inline-flex min-h-6 cursor-pointer list-none items-center gap-0.5 rounded-sm font-medium link [&::-webkit-details-marker]:hidden">
        {label}
        <ChevronDownIcon className="size-4 transition-transform duration-fast group-open:rotate-180" aria-hidden />
      </summary>
      <div className="pt-2 text-muted-foreground">{children}</div>
    </details>
  );
}

export type Progressing = 'waiting' | 'working' | 'done' | 'failed';

const stateWords: Record<Progressing, string> = {
  get waiting(): string {
    return tx('upgrade', 'parts.waiting');
  },
  get working(): string {
    return tx('upgrade', 'parts.working');
  },
  get done(): string {
    return tx('upgrade', 'parts.done2');
  },
  get failed(): string {
    return tx('upgrade', 'parts.failed');
  },
};

/** How far one package has got, as an icon in its place and a word for screen readers. */
export function StateIcon({ state, words }: { state: Progressing; words?: Partial<Record<Progressing, string>> }): ReactElement {
  const shared = 'size-4 shrink-0';
  return (
    <span className="flex h-5 shrink-0 items-center">
      {state === 'waiting' ? (
        <CircleDashedIcon className={cn(shared, 'text-muted-foreground')} aria-hidden />
      ) : state === 'working' ? (
        <LoaderCircleIcon className={cn(shared, 'animate-spin text-muted-foreground')} aria-hidden />
      ) : state === 'done' ? (
        <CheckIcon
          className={cn(shared, 'animate-[mf-pop-in_var(--mf-duration-slow)_var(--mf-ease-enter)] text-success')}
          aria-hidden
        />
      ) : (
        <XIcon className={cn(shared, 'text-destructive')} aria-hidden />
      )}
      <span className="sr-only">{words?.[state] ?? stateWords[state]}</span>
    </span>
  );
}

/** What a program said when it failed, for whoever wants to look further. */
export function Said({ children }: { children: string | null | undefined }): ReactElement | null {
  if (children === null || children === undefined || children === '') return null;
  return (
    <Fold label={tx('upgrade', 'parts.whatTheRouterSaid')}>
      <pre className="max-h-40 overflow-auto rounded-md bg-muted p-3 font-mono text-xs whitespace-pre-wrap text-foreground">
        {children}
      </pre>
    </Fold>
  );
}
