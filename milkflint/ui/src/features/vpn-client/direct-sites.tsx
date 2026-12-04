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
        title="Sites that go direct"
        description="Sites that won’t work through a VPN skip every tunnel, using your normal line."
      />
      <CardContent className="flex flex-col gap-2">
        {!nftset ? (
          <Note tone="info" icon={<RefreshCwIcon />}>
            This firmware’s DNS can’t do this yet: update MilkFlint to use sites that go direct.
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
              aria-label="Sites that go direct"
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
                Not a site’s name, left out: {parsed.bad.join(', ')}
              </p>
            ) : parsed.over ? (
              <p id={`${at}-direct-problem`} className="text-xs text-warning">
                At most {String(MAX_DIRECT)}: the first {String(MAX_DIRECT)} are used.
              </p>
            ) : null}
            <p id={`${at}-direct-note`} className="text-xs text-muted-foreground">
              One site a line, or commas between them. Each covers everything under it: bbc.co.uk covers www.bbc.co.uk. A service
              can need more than one: iPlayer needs bbc.co.uk and bbci.co.uk.
            </p>
            <details className="group text-xs text-muted-foreground">
              <summary className="flex w-fit cursor-pointer list-none items-center gap-1 font-medium text-foreground [&::-webkit-details-marker]:hidden">
                Good to know
                <ChevronDownIcon
                  className="size-3.5 transition-transform duration-fast group-open:rotate-180"
                  aria-hidden="true"
                />
              </summary>
              <ul className="mt-1.5 flex list-disc flex-col gap-1 pl-4">
                <li>A device using its own encrypted DNS (Android’s Private DNS, a browser’s DNS over HTTPS) skips this list.</li>
                <li>
                  Sites on a shared CDN address can take others on it with them. Don’t list a DNS service’s own name (dns.google,
                  say): lookups through it would skip the VPN too.
                </li>
                <li>
                  Names are looked up over your normal line: with plain DNS someone on the way could send other sites direct;
                  encrypted DNS on the DNS page stops that.
                </li>
                <li>
                  Adding a site breaks a connection already open to it through the VPN once; removing one may restart connections
                  to the others.
                </li>
              </ul>
            </details>
          </>
        )}
      </CardContent>
    </Card>
  );
}
