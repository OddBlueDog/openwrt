import { tx } from '@/i18n/core';
// Networks & radios' card for extra passwords: each Wi-Fi name with how many
// it has, and its editor. Router mode only, as the subnets they lead to are.
import { Link } from '@tanstack/react-router';
import { type ReactElement, useId, useState } from 'react';
import { LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';
import { useRead } from '@/lib/query/use-read';
import { pageLink } from '@/lib/router';
import { useRouterMode } from '@/lib/router-mode';
import { bandsWithout, passwordsOf } from './model';
import { PasswordsSheet } from './passwords-sheet';
import { passwordQueries } from './queries';

export function PasswordsCard({ unsaved }: { unsaved: boolean }): ReactElement | null {
  const ap = useRouterMode() === 'ap';
  const { data, error, refresh } = useRead({ ...passwordQueries.settings(), enabled: !ap });
  const [open, setOpen] = useState<string>();
  const id = useId();
  if (ap) return null;
  if (data === undefined) return error === undefined ? null : <LoadError error={error} retry={refresh} />;
  if (data.names.length === 0) return null;
  const none = data.subnets.length === 0;
  return (
    <Card aria-labelledby="ppsk-title">
      <CardHeader>
        <CardTitle id="ppsk-title">{tx('ppsk', 'title')}</CardTitle>
        <CardDescription>{tx('ppsk', 'card.description')}</CardDescription>
      </CardHeader>
      <CardContent>
        {none && (
          <p className="pb-3 text-sm text-muted-foreground">
            {tx('ppsk', 'card.noSubnets')}{' '}
            <Link {...pageLink('subnets')} className="font-medium link">
              {tx('menu', 'page.subnets.title')}
            </Link>
          </p>
        )}
        {unsaved && <p className="pb-3 text-sm text-muted-foreground">{tx('ppsk', 'card.unsaved')}</p>}
        <ul className="divide-y border-t">
          {data.names.map((name, i) => {
            const count = passwordsOf(data.wireless, name).length;
            const behind = bandsWithout(data.wireless, name);
            const at = `${id}-${String(i)}`;
            return (
              <li key={name.ssid} className="flex items-center justify-between gap-3 py-3">
                <div className="min-w-0">
                  <p id={`${at}-name`} className="truncate text-sm font-medium">
                    {name.ssid}
                  </p>
                  <p className="text-xs text-muted-foreground">{tx('ppsk', 'count', { count })}</p>
                  {behind !== undefined && <p className="text-xs text-warning">{tx('ppsk', 'card.behind', { bands: behind })}</p>}
                </div>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={unsaved || (none && count === 0)}
                  id={at}
                  aria-labelledby={`${at} ${at}-name`}
                  onClick={() => {
                    setOpen(name.ssid);
                  }}
                >
                  {count === 0 ? tx('ppsk', 'card.add') : tx('ppsk', 'card.edit')}
                </Button>
              </li>
            );
          })}
        </ul>
      </CardContent>
      {open !== undefined && (
        <PasswordsSheet
          ssid={open}
          onClose={() => {
            setOpen(undefined);
          }}
        />
      )}
    </Card>
  );
}
