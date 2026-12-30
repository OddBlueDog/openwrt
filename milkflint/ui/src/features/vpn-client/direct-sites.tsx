import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Sites that go direct, for every tunnel: names typed or pasted, which
// dnsmasq turns into addresses the tunnels' marking rules leave alone. The
// page saves them with its own save bar.
import { ChevronDownIcon, RefreshCwIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Note } from '@/components/note';
import { Card, CardContent } from '@/components/ui/card';
import { Textarea } from '@/components/ui/textarea';
import { parseSites } from '@/lib/hostnames';
import { MAX_DIRECT } from './model';

/**
 * Sites that go direct, typed or pasted one a line (or with commas): the
 * form holds the names as cleaned, the field what was typed, with what it
 * left out, until the list changes from outside it (Revert, the reload after
 * a save), when it shows the names as kept. Only where the router's dnsmasq
 * can fill the sets.
 */
export function DirectSites({
  at,
  sites,
  nftset,
  error,
  onChange,
}: {
  at: string;
  sites: string[];
  nftset: boolean;
  error: string | undefined;
  onChange: (s: string[]) => void;
}): ReactElement {
  const [text, setText] = useState(() => sites.join('\n'));
  const [shown, setShown] = useState(sites);
  // the field's own edits hand back the list it shows; any other is from outside
  if (shown !== sites) {
    setShown(sites);
    setText(sites.join('\n'));
  }
  const parsed = parseSites(text, MAX_DIRECT);
  const problem = error !== undefined || parsed.bad.length > 0 || parsed.over;
  // what the field says about itself: what's wrong with it first, then how to fill it in
  const describedBy = [...(problem ? [`${at}-direct-problem`] : []), `${at}-direct-note`];
  return (
    <Card>
      <CardHeading
        title={tx('vpn-client', 'directSites.sitesThatGoDirect')}
        description={tx('vpn-client', 'directSites.sitesThatWontWorkThroughAVPN')}
      />
      <CardContent className="flex flex-col gap-2">
        {!nftset ? (
          <Note tone="info" icon={<RefreshCwIcon />}>
            {tx('vpn-client', 'directSites.thisFirmwaresDNSCantDoThisYet')}
          </Note>
        ) : (
          <>
            <Textarea
              id={`${at}-direct`}
              value={text}
              rows={4}
              spellCheck={false}
              autoCapitalize="none"
              autoCorrect="off"
              placeholder={'bbc.co.uk\nbbci.co.uk'}
              aria-label={tx('vpn-client', 'directSites.sitesThatGoDirect')}
              aria-invalid={error !== undefined}
              aria-describedby={describedBy.join(' ')}
              className="font-mono text-xs placeholder:font-sans"
              onChange={(e) => {
                setText(e.target.value);
                const next = parseSites(e.target.value, MAX_DIRECT).sites;
                setShown(next);
                onChange(next);
              }}
            />
            {error !== undefined ? (
              <p id={`${at}-direct-problem`} className="text-xs text-destructive">
                {error}
              </p>
            ) : parsed.bad.length > 0 ? (
              <p id={`${at}-direct-problem`} className="text-xs text-warning">
                <T ns="vpn-client" k="directSites.notASitesNameLeftOut" values={{ value: parsed.bad.join(', ') }} />
              </p>
            ) : parsed.over ? (
              <p id={`${at}-direct-problem`} className="text-xs text-warning">
                <T
                  ns="vpn-client"
                  k="directSites.atMostTheFirstAreUsed"
                  values={{ MAX_DIRECT: String(MAX_DIRECT), MAX_DIRECT2: String(MAX_DIRECT) }}
                />
              </p>
            ) : null}
            <p id={`${at}-direct-note`} className="text-xs text-muted-foreground">
              {tx('vpn-client', 'directSites.oneSiteALineOrCommasBetween')}
            </p>
            <details className="group text-xs text-muted-foreground">
              <summary className="flex w-fit cursor-pointer list-none items-center gap-1 font-medium text-foreground [&::-webkit-details-marker]:hidden">
                {tx('vpn-client', 'directSites.goodToKnow')}
                <ChevronDownIcon
                  className="size-3.5 transition-transform duration-fast group-open:rotate-180"
                  aria-hidden="true"
                />
              </summary>
              <ul className="mt-1.5 flex list-disc flex-col gap-1 pl-4">
                <li>{tx('vpn-client', 'directSites.aDeviceUsingItsOwnEncryptedDNS')}</li>
                <li>{tx('vpn-client', 'directSites.sitesOnASharedCDNAddressCan')}</li>
                <li>{tx('vpn-client', 'directSites.namesAreLookedUpOverYourNormal')}</li>
                <li>{tx('vpn-client', 'directSites.addingASiteBreaksAConnectionAlready')}</li>
              </ul>
            </details>
          </>
        )}
      </CardContent>
    </Card>
  );
}
