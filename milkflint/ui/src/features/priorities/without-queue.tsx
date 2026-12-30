import { tx } from '@/i18n/core';
// What marks do, and don't, while Smart Queue is off.
import { Link } from '@tanstack/react-router';
import { InfoIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Note } from '@/components/note';
import { pageLink } from '@/lib/router';
import type { PriorityStatus } from './api';

export function WithoutQueue({ restored }: { restored: PriorityStatus['restored'] }): ReactElement {
  return (
    <Note tone="info" icon={<InfoIcon />} title={tx('priorities', 'withoutQueue.whatMarksDoWhileSmartQueueIs')}>
      <ul className="grid list-disc gap-1 pl-4">
        <li>{tx('priorities', 'withoutQueue.uploadsLeaveWithTheirMarkYourProvider')}</li>
        <li>
          {restored === 'nowhere'
            ? tx('priorities', 'withoutQueue.downloadsKeepTheMarkTheyArriveWith')
            : restored === 'retrying'
              ? tx('priorities', 'withoutQueue.downloadsKeepTheMarkTheyArriveWith2')
              : tx('priorities', 'withoutQueue.downloadsGetTheirConnectionsMarkBackOn')}
        </li>
        <li>{tx('priorities', 'withoutQueue.onABusyInternetLineMarkedTraffic')}</li>
      </ul>
      <Link {...pageLink('sqm', 'setup')} className="mt-2 inline-block font-medium link">
        {tx('priorities', 'priorityOverview.setUpSmartQueue')}
      </Link>
    </Note>
  );
}
