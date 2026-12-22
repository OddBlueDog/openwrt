// What marks do, and don't, while Smart Queue is off.
import { Link } from '@tanstack/react-router';
import { InfoIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { Note } from '@/components/note';
import { pageLink } from '@/lib/router';
import type { PriorityStatus } from './api';

export function WithoutQueue({ restored }: { restored: PriorityStatus['restored'] }): ReactElement {
  return (
    <Note tone="info" icon={<InfoIcon />} title="What marks do while Smart Queue is off">
      <ul className="grid list-disc gap-1 pl-4">
        <li>Uploads leave with their mark. Your provider may use it, or ignore it.</li>
        <li>
          {restored === 'nowhere'
            ? 'Downloads keep the mark they arrive with. This router’s kernel can’t put their connection’s mark back without Smart Queue.'
            : restored === 'retrying'
              ? 'Downloads keep the mark they arrive with for now. The router couldn’t set up putting their connection’s mark back, and is trying again.'
              : 'Downloads get their connection’s mark back on the way to your devices, so Wi-Fi can send calls and games first.'}
        </li>
        <li>On a busy internet line, marked traffic still waits its turn. Only Smart Queue can let it go first.</li>
      </ul>
      <Link {...pageLink('sqm', 'setup')} className="mt-2 inline-block font-medium link">
        Set up Smart Queue
      </Link>
    </Note>
  );
}
