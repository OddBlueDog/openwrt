import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { LoaderCircleIcon, ShieldAlertIcon, WrenchIcon } from 'lucide-react';
import { Link } from '@tanstack/react-router';
import { pageLink } from '@/lib/router';
import { type ReactElement, useState } from 'react';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { useLive } from '@/lib/query/use-live';
import { errorMessage } from '@/lib/utils';
import { repairAdGuard } from './api';
import { needsAttention } from './model';
import { adguardQueries, useAdGuardWrite } from './queries';

/**
 * The Dashboard's warning while AdGuard Home is on but lookups go round it
 * (it isn't answering: devices get unfiltered DNS) or fail until it's back,
 * or while a setting
 * changed in its own web interface breaks the DNS chain, with "Put back".
 * Nothing otherwise, nor where there's no AdGuard Home.
 */
export function AdGuardHomeNote(): ReactElement | null {
  // a firmware without it answers "not found": then no data, and nothing shows
  const { data } = useLive(adguardQueries.statusEvery15s());
  // asks the status again once it went through
  const write = useAdGuardWrite();
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string>();
  const { fallback, blocking, broken } = needsAttention(data);
  if (!fallback && !blocking && broken.length === 0) return null;
  const down =
    data?.reason === 'stopped' ? tx('adguardhome', 'dashboardNote.hasStopped') : tx('adguardhome', 'dashboardNote.isntAnswering');
  return (
    <Alert variant="warning">
      <ShieldAlertIcon />
      <AlertTitle>
        {blocking
          ? tx('adguardhome', 'note.title.blocking')
          : fallback
            ? tx('adguardhome', 'note.title.fallback')
            : tx('adguardhome', 'note.title.broken')}
      </AlertTitle>
      <AlertDescription>
        {blocking
          ? tx('adguardhome', 'dashboardNote.itYourDevicesLookupsFailUntilIts', { down })
          : fallback
            ? tx('adguardhome', 'dashboardNote.itYourDevicesGetAnswersFromThe', { down })
            : broken.map((b) => b.what).join(' ')}
        {failed !== undefined && <span className="text-destructive">{failed}</span>}
        <div className="mt-2 flex flex-wrap gap-2">
          {broken.length > 0 && (
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => {
                setBusy(true);
                setFailed(undefined);
                write.mutateAsync(repairAdGuard).then(
                  () => {
                    setBusy(false);
                  },
                  (err: unknown) => {
                    setBusy(false);
                    setFailed(errorMessage(err));
                  },
                );
              }}
            >
              <T
                ns="adguardhome"
                k="dashboardNote.putBack"
                values={{ value: busy ? <LoaderCircleIcon className="animate-spin" /> : <WrenchIcon /> }}
              />
            </Button>
          )}
          <Button size="sm" variant="outline" asChild>
            <Link {...pageLink('adguardhome')}>{tx('adguardhome', 'note.page')}</Link>
          </Button>
        </div>
      </AlertDescription>
    </Alert>
  );
}
