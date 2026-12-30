import { tx } from '@/i18n/core';
import { midSentence } from '@/i18n/intl';
import { T } from '@/i18n/react';
import { Link } from '@tanstack/react-router';
import { ShieldAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { describe } from './model';
import { dnsFilterQueries } from './queries';

/**
 * Home's warning while Filtered Milk (the DNS filter) is on but not filtering as it should:
 * stopped after failing three times in a minute, not answering, waiting for
 * AdGuard Home to be off, or refused its lists for memory. Nothing
 * otherwise, nor where there's no filter, nor in access point mode (where
 * it is stopped on purpose).
 */
export function DnsFilterNote(): ReactElement | null {
  const { data } = useLive(dnsFilterQueries.statusEvery15s());
  if (data?.enabled !== true) return null;
  const d = describe(data);
  if (d.tone !== 'bad' && d.tone !== 'warn') return null;
  return (
    <Alert variant="warning">
      <ShieldAlertIcon />
      <AlertTitle>
        <T ns="dnsfilter" k="dashboardNote.filteredMilk" values={{ value: midSentence(d.title) }} />
      </AlertTitle>
      <AlertDescription>
        {d.sentence}
        <div className="mt-2">
          <Button size="sm" variant="outline" asChild>
            <Link {...pageLink('dnsfilter')}>{tx('dnsfilter', 'dashboardNote.filteredMilkPage')}</Link>
          </Button>
        </div>
      </AlertDescription>
    </Alert>
  );
}
