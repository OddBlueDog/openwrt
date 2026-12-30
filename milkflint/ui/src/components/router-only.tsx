import { T, useT } from '@/i18n';
import { Link } from '@tanstack/react-router';
import { pageLink } from '@/lib/router';
import { RadioTowerIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { PageHeader } from '@/components/layout/page-header';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import type { Feature } from '@/features/types';

/** In place of a page only the main router needs, in access point mode (an old link or bookmark). */
export function RouterOnly({ feature }: { feature: Feature }): ReactElement {
  const t = useT('common');
  return (
    <>
      <PageHeader title={feature.title} description={feature.description} />
      <Alert variant="info">
        <RadioTowerIcon />
        <AlertTitle>{t('routerOnly.title')}</AlertTitle>
        <AlertDescription>
          <span>
            <T
              ns="common"
              k="routerOnly.body"
              values={{
                link: (content) => (
                  <Link {...pageLink('mode')} className="font-medium text-foreground underline underline-offset-2">
                    {content}
                  </Link>
                ),
              }}
            />
          </span>
        </AlertDescription>
      </Alert>
    </>
  );
}
