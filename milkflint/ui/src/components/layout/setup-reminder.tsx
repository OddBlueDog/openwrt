import { tx } from '@/i18n/core';
// First setup lives above Home's widgets. Elsewhere keep the unfinished
// actions in reach without asking people to open the form they're already on.
import { Link } from '@tanstack/react-router';
import { ClockIcon, KeyRoundIcon, type LucideIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useRef } from 'react';
import { Button } from '@/components/ui/button';
import { timeQueries } from '@/features/time/queries';
import { useRead } from '@/lib/query/use-read';
import { type PageLink, pageLink, type Route, useSubPath } from '@/lib/router';
import { useSession } from '@/lib/session';
import { cn } from '@/lib/utils';
import { useStickyOffset } from './sticky-offset';

interface Step {
  to: PageLink;
  title: string;
  reason: string;
  action: string;
  icon: LucideIcon;
}

export function SetupReminder({ route, className }: { route: Route; className?: string }): ReactElement | null {
  const session = useSession();
  const { data: chosen } = useRead(timeQueries.zoneChosen());
  const tab = useSubPath().split('/')[0];
  const onPassword = route === 'admin-password' && (tab === '' || tab === 'password');
  if (session.status !== 'authenticated') return null;

  const steps: Step[] = [];
  if (session.adminPassword !== 'set' && !onPassword) {
    const none = session.adminPassword === 'none';
    steps.push({
      to: pageLink('admin-password', 'password'),
      title: none ? tx('shell', 'setupReminder.noAdminPassword') : tx('shell', 'setupReminder.defaultAdminPasswordStillInUse'),
      reason: tx('shell', 'setupReminder.anyoneOnYourNetworkCanSignIn'),
      action: none ? tx('shell', 'setupReminder.setAdminPassword') : tx('shell', 'setupReminder.changeAdminPassword'),
      icon: KeyRoundIcon,
    });
  }
  if (chosen === false && route !== 'time') {
    steps.push({
      to: pageLink('time', 'zone'),
      title: tx('shell', 'setupReminder.timeZoneNotSet'),
      reason: tx('shell', 'setupReminder.schedulesAndLogsUseUTCUntilYou'),
      action: tx('shell', 'setupReminder.setTimeZone'),
      icon: ClockIcon,
    });
  }

  if (steps.length === 0) return null;
  if (route !== 'dashboard') {
    // Keep the current form's Save button primary until the step is done.
    const inProgress = (onPassword && session.adminPassword !== 'set') || (route === 'time' && chosen === false);
    return <SetupBar steps={steps} inProgress={inProgress} className={className} />;
  }

  return (
    <section
      aria-labelledby="setup-title"
      className="mb-4 rounded-xl border border-warning/50 bg-warning-subtle px-4 pt-4 shadow-xs sm:px-5"
    >
      <h2 id="setup-title" className="flex items-center gap-2 text-lg font-semibold tracking-tight">
        <TriangleAlertIcon className="size-5 shrink-0 text-warning" aria-hidden="true" />
        {tx('shell', 'setupReminder.finishSettingUpYourRouter')}
      </h2>
      <div className="divide-y divide-warning/25">
        {steps.map(({ to, title, reason, action, icon: Icon }, i) => (
          <div key={action} className="flex flex-col gap-3 py-4 sm:flex-row sm:items-center sm:justify-between sm:gap-5">
            <div className="text-sm">
              <h3 className="font-semibold">{title}</h3>
              <p className="mt-0.5">{reason}</p>
            </div>
            <Button asChild variant={i === 0 ? 'default' : 'outline'} className="sm:min-w-48">
              <Link {...to} resetScroll={false}>
                <Icon aria-hidden="true" /> {action}
              </Link>
            </Button>
          </div>
        ))}
      </div>
    </section>
  );
}

function SetupBar({
  steps,
  inProgress,
  className,
}: {
  steps: Step[];
  inProgress: boolean;
  className: string | undefined;
}): ReactElement {
  const bar = useRef<HTMLElement>(null);
  useStickyOffset(bar, 'bottom');
  return (
    <section
      ref={bar}
      aria-label={tx('shell', 'setupReminder.routerSetup')}
      className={cn(
        'fixed inset-x-0 bottom-0 z-20 border-t border-warning/50 bg-warning-subtle pb-[env(safe-area-inset-bottom)]',
        className,
      )}
    >
      <div className="mx-auto flex max-w-(--mf-content-max) items-center gap-3 px-3 py-3 sm:px-6 lg:px-(--mf-gutter)">
        <TriangleAlertIcon className="hidden size-5 shrink-0 text-warning sm:block" aria-hidden="true" />
        <div className="hidden flex-1 text-sm sm:block">
          <p className="font-semibold">{steps[0]?.title}</p>
          <p className="hidden xl:block">{steps[0]?.reason}</p>
        </div>
        <div className="flex flex-1 flex-wrap gap-2 sm:flex-none">
          {steps.map(({ to, action }, i) => (
            <Button key={action} asChild variant={i === 0 && !inProgress ? 'default' : 'outline'} className="grow px-3 sm:px-4">
              <Link {...to} resetScroll={false}>
                {action}
              </Link>
            </Button>
          ))}
        </div>
      </div>
    </section>
  );
}
