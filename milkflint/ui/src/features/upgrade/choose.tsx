// Step 1: get an image. MilkFlint's newest release, looked up only when the
// button is pressed, or a file from this device, chosen or dropped anywhere
// on the page.
import {
  CloudUploadIcon,
  DownloadIcon,
  ExternalLinkIcon,
  LoaderCircleIcon,
  RefreshCwIcon,
  TriangleAlertIcon,
} from 'lucide-react';
import { type ChangeEvent, type ReactElement, type ReactNode, useEffect, useRef } from 'react';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { formatBytes } from '@/lib/format';
import { cn, errorMessage } from '@/lib/utils';
import { type Problem, RefusedError, type Release, type Words } from './model';
import { Fold, ProblemNote } from './parts';
import { useFetchRelease, type useReleases } from './queries';

type Look = ReturnType<typeof useReleases>;

/** MilkFlint's published images: the public fork's releases */
const RELEASES = 'https://github.com/OddBlueDog/openwrt/releases';

const day = new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'long', year: 'numeric' });

function published(release: Release): string {
  const at = new Date(release.published);
  return [
    release.prerelease ? 'Pre-release' : 'Release',
    ...(Number.isNaN(at.getTime()) ? [] : [day.format(at)]),
    formatBytes(release.size),
  ].join(' · ');
}

const relation: Record<Release['direction'], { badge?: ReactNode; line?: string; action: string }> = {
  newer: { badge: <Badge variant="success">Newer</Badge>, action: 'Download to the router' },
  same: { line: 'This router already runs it. There’s nothing newer.', action: 'Download it again' },
  older: { line: 'This router runs a later build than the newest release.', action: 'Download it anyway' },
  unknown: { action: 'Download to the router' },
};

function NewestRelease({ look, busy }: { look: Look; busy: boolean }): ReactElement {
  const fetchIt = useFetchRelease();
  // the router has forgotten what it found: ask again
  const forgotten = fetchIt.error instanceof RefusedError && fetchIt.error.code === 'no_release';
  const newest = forgotten ? undefined : look.data?.newest;
  const problem = look.data?.problem;
  const how = newest === null || newest === undefined ? undefined : relation[newest.direction];
  // the button that asked goes: the keyboard goes on from the one that takes its place
  const next = useRef<HTMLButtonElement>(null);
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current && how !== undefined && document.activeElement === document.body) next.current?.focus();
    if (how !== undefined) asked.current = false;
  }, [how]);
  return (
    <section aria-labelledby="up-newest" className="flex min-w-0 flex-col gap-3">
      <div className="flex flex-col gap-1">
        <h3 id="up-newest" className="text-sm font-medium">
          MilkFlint’s newest release
        </h3>
        <p className="text-sm text-muted-foreground">
          The router looks it up on GitHub when you press the button, never by itself.
        </p>
      </div>
      <div role="status" className="flex flex-col gap-3 empty:hidden">
        {newest !== null && newest !== undefined && how !== undefined && (
          <div className="flex flex-col gap-0.5">
            <p className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-lg font-semibold tracking-tight">
              MilkFlint {newest.version}
              {how.badge}
            </p>
            <p className="text-sm text-muted-foreground">{published(newest)}</p>
            {how.line !== undefined && <p className="pt-1 text-sm">{how.line}</p>}
          </div>
        )}
      </div>
      {problem !== null && problem !== undefined && <ProblemNote problem={problem} />}
      {(look.isError || fetchIt.isError) && (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(look.error ?? fetchIt.error)}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        {newest === null || newest === undefined || how === undefined ? (
          <Button
            variant="outline"
            disabled={look.isPending || busy}
            onClick={() => {
              asked.current = true;
              fetchIt.reset();
              look.mutate();
            }}
          >
            {look.isPending ? <LoaderCircleIcon className="animate-spin" /> : <RefreshCwIcon />}
            {look.isPending
              ? 'Asking GitHub…'
              : forgotten
                ? 'Check again'
                : problem === null || problem === undefined
                  ? 'Check for a new release'
                  : 'Try again'}
          </Button>
        ) : (
          <>
            <Button
              ref={next}
              variant={newest.direction === 'newer' || newest.direction === 'unknown' ? 'default' : 'outline'}
              disabled={fetchIt.isPending || busy}
              onClick={() => {
                fetchIt.mutate(newest.version);
              }}
            >
              <DownloadIcon />
              {how.action}
            </Button>
            <a
              href={newest.notes}
              target="_blank"
              rel="noreferrer"
              className="inline-flex items-center gap-1 text-sm font-medium link underline-offset-4"
            >
              What’s new
              <ExternalLinkIcon className="size-3.5" aria-hidden />
            </a>
          </>
        )}
      </div>
      <Fold label="What GitHub sees, and what is checked">
        <p>
          GitHub sees your internet address, as any website does, and nothing about the router or its settings. The router takes
          the file for its own model, and only if MilkFlint signed it and its SHA-256 is right.
        </p>
        <p className="mt-2">
          The key that signs releases isn’t kept on GitHub, so someone who got into MilkFlint’s page there couldn’t pass off a
          file of their own. A file you download yourself isn’t checked this way: compare its SHA-256 with the one on its download
          page.
        </p>
      </Fold>
    </section>
  );
}

function DropZone({ dragging, busy, onFile }: { dragging: boolean; busy: boolean; onFile: (file: File) => void }): ReactElement {
  const choose = (event: ChangeEvent<HTMLInputElement>): void => {
    const file = event.target.files?.[0];
    event.target.value = '';
    if (file !== undefined) onFile(file);
  };
  return (
    <section aria-labelledby="up-own" className="flex min-w-0 flex-col gap-3">
      <div className="flex flex-col gap-1">
        <h3 id="up-own" className="text-sm font-medium">
          A file of your own
        </h3>
        <p className="text-sm text-muted-foreground">
          A sysupgrade image for this router, from{' '}
          <a href={RELEASES} target="_blank" rel="noreferrer" className="font-medium link">
            MilkFlint’s releases
          </a>
          , your own build or openwrt.org.
        </p>
      </div>
      <label
        className={cn(
          'flex flex-1 cursor-pointer flex-col items-center justify-center gap-2 rounded-lg border border-dashed border-rule px-4 py-8 text-center transition-colors duration-fast hover:bg-accent/50 has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-2 has-[:focus-visible]:outline-ring',
          dragging && 'border-primary bg-primary-subtle hover:bg-primary-subtle',
          busy && 'cursor-not-allowed text-muted-foreground hover:bg-transparent',
        )}
      >
        <CloudUploadIcon className={cn('size-6 text-muted-foreground', dragging && 'text-primary')} aria-hidden />
        <span className="text-sm font-medium">{dragging ? 'Drop it to upload' : 'Choose a firmware file, or drop it here'}</span>
        <input type="file" accept=".bin,.itb,.img,.gz" className="sr-only" disabled={busy} onChange={choose} />
      </label>
    </section>
  );
}

export function Choose({
  dragging,
  busy,
  problem,
  refused,
  look,
  onFile,
}: {
  dragging: boolean;
  /** packages are being installed: no image is taken meanwhile */
  busy: boolean;
  /** what stopped the last image */
  problem: Problem | null;
  /** why the last file isn't here */
  refused: Words | undefined;
  /** the newest release, once it's been asked for */
  look: Look;
  onFile: (file: File) => void;
}): ReactElement {
  return (
    <>
      {problem !== null && <ProblemNote problem={problem} />}
      {refused !== undefined && (
        <div role="alert">
          <Note tone="destructive" icon={<TriangleAlertIcon />} title={refused.title}>
            {refused.text}
          </Note>
        </div>
      )}
      {busy && (
        <Note tone="info" icon={<LoaderCircleIcon className="animate-spin" />} title="Packages are being installed">
          Choose the firmware when that’s done: the router does one thing at a time.
        </Note>
      )}
      <div className="grid gap-x-8 gap-y-6 md:grid-cols-2">
        <NewestRelease look={look} busy={busy} />
        <DropZone dragging={dragging} busy={busy} onFile={onFile} />
      </div>
    </>
  );
}
