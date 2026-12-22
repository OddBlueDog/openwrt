// Step 4: everything's here. The last question, with what stays and what
// goes, then the countdown while the router installs and restarts.
import { Link } from '@tanstack/react-router';
import { CheckCircle2Icon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type RefObject, useEffect, useRef, useState } from 'react';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Progress } from '@/components/ui/progress';
import { listText } from '@/lib/format';
import { pageLink } from '@/lib/router';
import type { RestartPhase } from '../backup-reset/api';
import { BackupFirst } from '../backup-reset/backup-first';
import { erasedText, type ImageKind } from './keep';
import { count, type Image, shortName, type Status } from './model';

/** How long an upgrade usually takes, from Install until the router answers again. */
const UPGRADE_SECONDS = 120;

const PHASES: Record<RestartPhase, string> = {
  starting: 'Starting the upgrade…',
  offline: 'Installing and restarting; the router is offline',
  back: 'The router is back. Reloading…',
};

/**
 * The upgrade under way: a countdown to the router's usual return, then a
 * note that it's taking longer. `since`: when Install was pressed, if this
 * browser knows.
 */
export function Upgrading({ since: pressed, phase }: { since: number | undefined; phase: RestartPhase }): ReactElement {
  const [now, setNow] = useState(() => Date.now());
  const [since] = useState(pressed ?? now);
  useEffect(() => {
    const t = window.setInterval(() => {
      setNow(Date.now());
    }, 1000);
    return () => {
      window.clearInterval(t);
    };
  }, []);
  const elapsed = Math.max(0, Math.min(UPGRADE_SECONDS, Math.floor((now - since) / 1000)));
  const left = UPGRADE_SECONDS - elapsed;
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-end justify-between gap-3">
        <div className="flex flex-col gap-0.5">
          <span role="status" className="text-sm font-medium">
            {PHASES[phase]}
          </span>
          <span className="text-sm text-muted-foreground">
            {phase === 'back'
              ? 'Sign in again to see the new firmware.'
              : left > 0
                ? 'Usually back in about 2 minutes.'
                : 'Taking a little longer than usual; still checking.'}
          </span>
        </div>
        <span
          className="text-2xl font-semibold tabular"
          role="timer"
          aria-label={`${String(Math.floor(left / 60))} minutes ${String(left % 60)} seconds left`}
        >
          {String(Math.floor(left / 60))}:{String(left % 60).padStart(2, '0')}
        </span>
      </div>
      <Progress value={phase === 'back' ? 100 : (elapsed / UPGRADE_SECONDS) * 100} aria-label="Upgrade progress" />
    </div>
  );
}

/** What Install would do, and with which image: the question is about nothing else. */
export interface Going {
  sha256: string;
  stage: Status['stage'];
  kind: ImageKind;
  keep: boolean;
  force: boolean;
  /** the packages that come along, by name */
  brings: readonly string[];
  /** the added packages that won't be there; null: the router can't say which */
  behind: readonly string[] | null;
}

/** What stays, what comes along and what goes, before the button that does it. */
export function Confirm({
  open,
  onOpenChange,
  image,
  going,
  next,
  onInstall,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  image: Image;
  going: Going;
  /** where the keyboard goes when the button that opened it is gone */
  next: RefObject<HTMLElement | null>;
  onInstall: () => void;
}): ReactElement {
  const { kind, keep, force, brings, behind } = going;
  // the button that opened it gets the keyboard back (Radix does that only for its own trigger)
  const opener = useRef<Element>(null);
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto"
        onOpenAutoFocus={() => {
          opener.current = document.activeElement;
        }}
        onCloseAutoFocus={(e) => {
          e.preventDefault();
          const back = opener.current?.isConnected === true ? opener.current : next.current;
          if (back instanceof HTMLElement) back.focus({ preventScroll: true });
        }}
      >
        <DialogHeader>
          <DialogTitle>{keep ? 'Install and keep your settings?' : 'Install and erase every setting?'}</DialogTitle>
          <DialogDescription>
            The router installs{' '}
            <span className="font-medium break-all text-foreground">{shortName(image.firmware) ?? image.name}</span> and restarts:
            it’s offline for about 2 minutes. Once it starts it can’t be stopped, so don’t unplug it.
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-4 text-sm">
          {keep ? (
            <Note tone="success" icon={<CheckCircle2Icon />} title="Settings are kept">
              It comes back with the same address, admin password and Wi-Fi.
            </Note>
          ) : (
            <Note tone="destructive" icon={<TriangleAlertIcon />} title="All settings are erased">
              {erasedText(kind)} A backup brings them back, on{' '}
              <Link {...pageLink('backup-reset')} className="font-medium link">
                Backup &amp; reset
              </Link>
              .
            </Note>
          )}
          {brings.length > 0 && (
            <Note
              tone="success"
              icon={<CheckCircle2Icon />}
              title={`${count(brings.length, 'package')} ${brings.length === 1 ? 'comes' : 'come'} along`}
            >
              <p className="max-h-24 overflow-y-auto break-words">{listText(brings)}</p>
            </Note>
          )}
          {behind === null ? (
            <Note tone="warning" icon={<TriangleAlertIcon />} title="Packages you added won’t be there">
              The router couldn’t read which ones there are, so none come along.
            </Note>
          ) : (
            behind.length > 0 && (
              <Note
                tone="warning"
                icon={<TriangleAlertIcon />}
                title={`${count(behind.length, 'package')} you added won’t be there`}
              >
                <p className="max-h-24 overflow-y-auto break-words">{listText(behind)}</p>
              </Note>
            )
          )}
          {image.direction === 'older' && keep && (
            <Note tone="warning" icon={<TriangleAlertIcon />} title="It’s an older version">
              The settings come from a newer one and may not suit it.
            </Note>
          )}
          {force && (
            <Note tone="warning" icon={<TriangleAlertIcon />} title="It failed the router’s checks">
              It’s installed anyway, as you chose. A wrong image can stop the router from starting.
            </Note>
          )}
          <BackupFirst />
        </div>
        <DialogFooter>
          <Button
            variant="ghost"
            onClick={() => {
              onOpenChange(false);
            }}
          >
            Cancel
          </Button>
          <Button variant={!keep || force ? 'destructive' : 'default'} onClick={onInstall}>
            {keep ? 'Install and restart' : 'Erase and install'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
