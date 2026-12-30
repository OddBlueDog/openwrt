// What app blocks, SafeSearch and time limits can't do, each said only
// where it applies.
import { Link } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { tx } from '@/i18n/core';
import { pageLink } from '@/lib/router';
import { type NoticeFacts, notices } from './limits-model';

export function Notices({ facts }: { facts: NoticeFacts }): ReactElement | null {
  const found = notices(facts);
  if (found.length === 0) return null;
  return (
    <ul className="grid gap-1 text-xs text-muted-foreground">
      {found.map((n) => (
        <li key={n}>
          {tx('device-control', `notice.${n}`)}
          {(n === 'intercept' || n === 'blockDot') && (
            <>
              {' '}
              <Link {...pageLink('dns')} className="link underline-offset-4">
                {tx('device-control', 'personSheet.dNSPage')}
              </Link>
            </>
          )}
        </li>
      ))}
    </ul>
  );
}
