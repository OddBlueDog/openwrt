import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// "Is this blocked?": one box for an address, a network, a MAC address or a
// domain name. The router looks in every loaded list (and resolves a name),
// and says where it is and why, with the fix one click away: unblock it,
// always allow it, block it, end its open connections, or ask its registry
// who it belongs to.
import { BanIcon, CheckIcon, GlobeIcon, LoaderCircleIcon, SearchIcon, ShieldCheckIcon, UnplugIcon, UndoIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { errorMessage } from '@/lib/utils';
import {
  allowAddress,
  endConnections,
  listEntry,
  type Registry,
  registryOf,
  type Search,
  search,
  type SetHit,
  unblock,
} from './api';
import { useBanipWrite } from './queries';
import { infoOf } from './feeds';
import { lineOwner } from './model';

function direction(h: SetHit): string {
  if (h.verdict === 'allow-only') return tx('banip', 'lookup.outsideTheAllowlist');
  if (h.inbound && h.outbound) return tx('banip', 'lookup.bothWays');
  if (h.outbound) return tx('banip', 'lookup.forYourDevices');
  return tx('banip', 'lookup.comingIn');
}

function HitLine({ h }: { h: SetHit }): ReactElement {
  const feed =
    h.feed === 'blocklist'
      ? tx('banip', 'lookup.hit.yourBlocklist')
      : h.feed === 'allowlist'
        ? tx('banip', 'lookup.hit.yourAllowlist')
        : h.feed;
  const info = infoOf(h.feed);
  return (
    <li className="flex flex-wrap items-baseline gap-x-2 text-sm">
      <span className="font-medium">{feed}</span>
      <span className="text-muted-foreground">
        {h.feed === 'allowlist' ? tx('banip', 'lookup.letsItThrough') : tx('banip', 'lookup.blocksIt', { value: direction(h) })}
        {h.ports !== null && h.ports !== undefined ? tx('banip', 'lookup.ports', { ports: h.ports }) : ''}
        {h.element.includes('/') || h.element.includes('-') ? tx('banip', 'lookup.asPartOf') : ''}
      </span>
      {(h.element.includes('/') || h.element.includes('-')) && <span className="font-mono text-xs">{h.element}</span>}
      {h.packets !== null && h.packets !== undefined && h.packets > 0 && (
        <span className="text-xs text-muted-foreground tabular">
          <T ns="banip" k="lookup.packetsSoFar" values={{ packets: h.packets }} />
        </span>
      )}
      {h.expires !== null && h.expires !== undefined && (
        <span className="text-xs text-muted-foreground">
          <T ns="banip" k="activity.expiresIn" values={{ expires: h.expires }} />
        </span>
      )}
      {info !== undefined && <span className="w-full text-xs text-muted-foreground">{info.text}</span>}
    </li>
  );
}

export interface LookupActionsProps {
  conntrack: boolean;
  onChanged: () => void;
}

/** The answer for one address, with what can be done about it. */
function AddressResult({
  r,
  conntrack,
  onChanged,
  redo,
}: {
  r: NonNullable<Search['results']>[number];
  conntrack: boolean;
  onChanged: () => void;
  redo: () => void;
}): ReactElement {
  const [busy, setBusy] = useState<string>();
  const [note, setNote] = useState<string>();
  const [who, setWho] = useState<Registry>();
  const blocks = r.sets.filter((s) => s.feed !== 'allowlist');
  const allowed = r.sets.some((s) => s.feed === 'allowlist') || r.allowlist.length > 0;
  const inBlocklist = r.blocklist.length > 0 || r.sets.some((s) => s.feed === 'blocklist');
  const mineAllowed = r.allowlist.filter((l) => lineOwner(l.comment) === 'you');
  // the lookup's writes (unblock, allow, block, end connections): banIP's reads are asked again once each went through
  const write = useBanipWrite<string | undefined>();
  const run = (what: string, fn: () => Promise<string | undefined>): void => {
    setBusy(what);
    setNote(undefined);
    write.mutateAsync(fn).then(
      (msg) => {
        setBusy(undefined);
        setNote(msg);
        onChanged();
        redo();
      },
      (err: unknown) => {
        setBusy(undefined);
        setNote(errorMessage(err));
      },
    );
  };
  const spin = (what: string): ReactElement | null => (busy === what ? <LoaderCircleIcon className="animate-spin" /> : null);
  const verdict = allowed
    ? blocks.length > 0
      ? tx('banip', 'lookup.verdict.allowedOverrides')
      : tx('banip', 'lookup.verdict.allowed')
    : blocks.length > 0
      ? tx('banip', 'lookup.verdict.blocked')
      : tx('banip', 'lookup.verdict.notBlocked');
  return (
    <div className="flex flex-col gap-2 border-t pt-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <span className="font-mono text-sm">{r.address}</span>
        <span
          className={
            allowed
              ? 'text-sm font-medium text-success'
              : blocks.length > 0
                ? 'text-sm font-medium text-primary'
                : 'text-sm text-muted-foreground'
          }
        >
          {verdict}
        </span>
      </div>
      {(blocks.length > 0 || r.allowlist.length > 0) && (
        <ul className="flex flex-col gap-1.5">
          {blocks.map((h) => (
            <HitLine key={h.set} h={h} />
          ))}
          {r.allowlist.map((l) => (
            <li key={`a${String(l.line)}`} className="text-sm">
              <span className="font-medium">{tx('banip', 'lookup.hit.yourAllowlist')}</span>
              <span className="text-muted-foreground">
                {' '}
                {tx('banip', 'lookup.has')} <span className="font-mono text-xs">{l.value}</span>
                {l.comment !== null && l.comment !== undefined && l.comment !== '' ? ` (${l.comment})` : ''}
              </span>
            </li>
          ))}
        </ul>
      )}
      {who !== undefined && (
        <p className="text-sm text-muted-foreground">
          {[who.org ?? who.name, who.country, who.network]
            .filter((x) => x !== null && x !== undefined && x !== '')
            .join(', ')
            .replace(/^$/, tx('banip', 'lookup.who.none'))}
          {who.registry !== null && who.registry !== undefined && (
            <span className="text-xs">
              <T ns="banip" k="lookup.who.from" values={{ registry: who.registry }} />
            </span>
          )}
        </p>
      )}
      {note !== undefined && <p className="text-sm text-muted-foreground">{note}</p>}
      <div className="flex flex-wrap gap-2">
        {inBlocklist && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy !== undefined}
            onClick={() => {
              run('unblock', async () => {
                const x = await unblock(r.address);
                return x.still !== undefined && x.still.length > 0
                  ? tx('banip', 'lookup.outOfYourBlocklistStillOnAlways', { value: x.still.join(', ') })
                  : tx('banip', 'lookup.unblocked');
              });
            }}
          >
            {spin('unblock') ?? <UndoIcon />} {tx('banip', 'lookup.unblock')}
          </Button>
        )}
        {blocks.length > 0 && !allowed && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy !== undefined}
            onClick={() => {
              run('allow', async () => {
                await allowAddress(r.address);
                return tx('banip', 'lookup.allowed');
              });
            }}
          >
            {spin('allow') ?? <ShieldCheckIcon />} {tx('banip', 'lookup.allow')}
          </Button>
        )}
        {mineAllowed.length > 0 && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy !== undefined}
            onClick={() => {
              run('unallow', async () => {
                for (const l of mineAllowed) await listEntry('allowlist', 'remove', l.value);
                return tx('banip', 'lookup.unallowed');
              });
            }}
          >
            {spin('unallow') ?? <UndoIcon />} {tx('banip', 'lookup.unallow')}
          </Button>
        )}
        {blocks.length === 0 && !allowed && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy !== undefined}
            onClick={() => {
              run('block', async () => {
                await listEntry('blocklist', 'add', r.address, tx('banip', 'lookup.blockedOnTheBanIPPage'));
                return tx('banip', 'lookup.blocked');
              });
            }}
          >
            {spin('block') ?? <BanIcon />} {tx('banip', 'lookup.block')}
          </Button>
        )}
        {blocks.length > 0 && !allowed && conntrack && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy !== undefined}
            onClick={() => {
              run('flush', async () => {
                const x = await endConnections(r.address);
                const ended = x.ended ?? 0;
                return ended === 0 ? tx('banip', 'lookup.flushed.none') : tx('banip', 'lookup.flushed', { count: ended });
              });
            }}
          >
            {spin('flush') ?? <UnplugIcon />} {tx('banip', 'lookup.flush')}
          </Button>
        )}
        {!r.address.includes('/') && (
          <Button
            size="sm"
            variant="ghost"
            disabled={busy !== undefined || who !== undefined}
            onClick={() => {
              setBusy('who');
              registryOf(r.address).then(
                (x) => {
                  setBusy(undefined);
                  setWho(x);
                },
                (err: unknown) => {
                  setBusy(undefined);
                  setNote(errorMessage(err));
                },
              );
            }}
          >
            {spin('who') ?? <GlobeIcon />} {tx('banip', 'lookup.who')}
          </Button>
        )}
      </div>
    </div>
  );
}

/** The answer to a lookup. */
export function LookupResult({
  result,
  conntrack,
  onChanged,
  redo,
}: {
  result: Search;
  conntrack: boolean;
  onChanged: () => void;
  redo: () => void;
}): ReactElement {
  const results = result.results ?? [];
  return (
    <div className="flex flex-col gap-2">
      {result.kind === 'domain' && (
        <p className="text-sm text-muted-foreground">
          <T
            ns="banip"
            k="lookup.is"
            values={{
              query: result.query,
              value:
                results.length === 0
                  ? tx('banip', 'lookup.notFoundInDNS')
                  : tx('banip', 'lookup.atBanIPBlocksAddressesSoEachIs', { value: results.map((r) => r.address).join(', ') }),
            }}
          />
        </p>
      )}
      {result.loaded === false && <p className="text-sm text-muted-foreground">{tx('banip', 'lookup.notLoaded')}</p>}
      {result.stale === true && <p className="text-sm text-muted-foreground">{tx('banip', 'lookup.stale')}</p>}
      {results.map((r) => (
        <AddressResult key={r.address} r={r} conntrack={conntrack} onChanged={onChanged} redo={redo} />
      ))}
      {result.kind === 'mac' && (
        <p className="text-sm text-muted-foreground">
          {(result.allowlist?.length ?? 0) + (result.blocklist?.length ?? 0) === 0
            ? tx('banip', 'lookup.mac.none')
            : [
                ...(result.allowlist ?? []).map((l) => tx('banip', 'lookup.mac.allowlist', { value: l.value })),
                ...(result.blocklist ?? []).map((l) => tx('banip', 'lookup.mac.blocklist', { value: l.value })),
              ].join('. ')}
        </p>
      )}
    </div>
  );
}

/** The box, and its answer below it. */
export function LookupBox({
  conntrack,
  onChanged,
  initial,
}: {
  conntrack: boolean;
  onChanged: () => void;
  initial?: string;
}): ReactElement {
  const [query, setQuery] = useState(initial ?? '');
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<Search>();
  const [failed, setFailed] = useState<string>();
  const go = (q = query): void => {
    const t = q.trim();
    if (t === '') return;
    setBusy(true);
    setFailed(undefined);
    search(t).then(
      (r) => {
        setBusy(false);
        setResult(r);
      },
      (err: unknown) => {
        setBusy(false);
        setResult(undefined);
        setFailed(errorMessage(err));
      },
    );
  };
  return (
    <div className="flex flex-col gap-3">
      <form
        className="flex gap-2"
        role="search"
        onSubmit={(e) => {
          e.preventDefault();
          go();
        }}
      >
        <label htmlFor="banip-lookup" className="sr-only">
          {tx('banip', 'lookup.label')}
        </label>
        <Input
          id="banip-lookup"
          value={query}
          spellCheck={false}
          autoComplete="off"
          placeholder={tx('banip', 'lookup.placeholder')}
          className="min-w-0 flex-1 font-mono placeholder:font-sans"
          onChange={(e) => {
            setQuery(e.target.value);
          }}
        />
        <Button type="submit" variant="outline" disabled={busy || query.trim() === ''}>
          <T
            ns="banip"
            k="lookup.lookUp"
            values={{ value: busy ? <LoaderCircleIcon className="animate-spin" /> : <SearchIcon /> }}
          />
        </Button>
      </form>
      {failed !== undefined && <p className="text-sm text-destructive">{failed}</p>}
      {result !== undefined && (
        <div className="flex flex-col gap-2">
          <LookupResult
            result={result}
            conntrack={conntrack}
            onChanged={onChanged}
            redo={() => {
              go(result.query ?? query);
            }}
          />
          <Button
            size="sm"
            variant="ghost"
            className="w-fit"
            onClick={() => {
              setResult(undefined);
            }}
          >
            <CheckIcon /> {tx('banip', 'lookup.done')}
          </Button>
        </div>
      )}
    </div>
  );
}
