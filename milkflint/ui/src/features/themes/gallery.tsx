import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { themeName, themeDescription } from './texts';
// The Themes page's list: every theme as a card with a picture of it in
// light and dark, the one in use marked; built-in themes first, then your
// own. More themes only add cards: the grid takes as many as come.
import { CopyIcon, DownloadIcon, PencilIcon, Trash2Icon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import type { Theme } from '@/theme/contract';
import { ThemeThumbnail } from './preview';

export interface CardActions {
  onUse: () => void;
  /** #/themes/new/<id>: a new custom theme from this one */
  customise: string;
  /** a custom theme's own page */
  edit?: string;
  /** save it as a file */
  onExport?: () => void;
  onDelete?: () => void;
}

function ThemeCard({
  theme,
  inUse,
  busy,
  custom,
  description,
  actions,
}: {
  theme: Theme;
  inUse: boolean;
  busy: boolean;
  custom: boolean;
  description: string | undefined;
  actions: CardActions;
}): ReactElement {
  const [asking, setAsking] = useState(false);
  const titleId = `theme-${theme.id}-name`;
  return (
    <li
      aria-labelledby={titleId}
      className="flex min-w-0 flex-col overflow-hidden rounded-xl border bg-card text-card-foreground shadow-xs"
    >
      {/* light and dark side by side: each device picks its own */}
      <div className="grid grid-cols-2 gap-px border-b bg-border">
        <ThemeThumbnail themeId={theme.id} dark={false} label={tx('themes', 'gallery.light', { value: themeName(theme) })} />
        <ThemeThumbnail themeId={theme.id} dark label={tx('themes', 'gallery.dark', { value: themeName(theme) })} />
      </div>
      <div className="flex flex-1 flex-col gap-1 px-4 pt-3.5 pb-3">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <h3 id={titleId} className="font-semibold">
            {themeName(theme)}
          </h3>
          {inUse && <Badge variant="success">{tx('themes', 'card.inUse')}</Badge>}
        </div>
        {description !== undefined && <p className="text-sm text-muted-foreground">{description}</p>}
      </div>
      <div className="flex flex-wrap items-center gap-2 px-4 pb-4">
        {!inUse && (
          <Button size="sm" onClick={actions.onUse} disabled={busy}>
            {tx('themes', 'card.use')}
          </Button>
        )}
        {custom && actions.edit !== undefined ? (
          <>
            <Button size="sm" variant="outline" asChild>
              <a href={actions.edit}>
                <PencilIcon />
                {tx('themes', 'card.edit')}
              </a>
            </Button>
            {/* kept together when a narrow card wraps them */}
            <span className="flex">
              <Button size="icon" variant="ghost" className="size-8" asChild>
                <a
                  href={actions.customise}
                  aria-label={tx('themes', 'gallery.copy', { value: themeName(theme) })}
                  title={tx('themes', 'card.copy.title')}
                >
                  <CopyIcon />
                </a>
              </Button>
              <Button
                size="icon"
                variant="ghost"
                className="size-8"
                aria-label={tx('themes', 'gallery.export', { value: themeName(theme) })}
                title={tx('themes', 'gallery.export2')}
                onClick={actions.onExport}
              >
                <DownloadIcon />
              </Button>
              <Button
                size="icon"
                variant="ghost"
                className="size-8 text-destructive"
                aria-label={tx('themes', 'gallery.delete', { value: themeName(theme) })}
                title={tx('themes', 'card.delete.title')}
                disabled={busy}
                onClick={() => {
                  setAsking(true);
                }}
              >
                <Trash2Icon />
              </Button>
            </span>
          </>
        ) : (
          <Button size="sm" variant="outline" asChild>
            <a href={actions.customise}>{tx('themes', 'card.customise')}</a>
          </Button>
        )}
      </div>
      {actions.onDelete !== undefined && (
        <Dialog open={asking} onOpenChange={setAsking}>
          <DialogContent>
            <DialogHeader>
              <DialogTitle>
                <T ns="themes" k="gallery.delete2" values={{ value: themeName(theme) }} />
              </DialogTitle>
              <DialogDescription>{inUse ? tx('themes', 'delete.inUse') : tx('themes', 'delete.notInUse')}</DialogDescription>
            </DialogHeader>
            <DialogFooter>
              <Button
                variant="outline"
                onClick={() => {
                  setAsking(false);
                }}
              >
                {tx('themes', 'delete.keep')}
              </Button>
              <Button
                variant="destructive"
                onClick={() => {
                  setAsking(false);
                  actions.onDelete?.();
                }}
              >
                {tx('themes', 'card.delete.title')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </li>
  );
}

export function ThemeGrid({
  themes,
  current,
  busy,
  custom,
  describe = themeDescription,
  actionsFor,
}: {
  themes: readonly Theme[];
  current: string;
  busy: boolean;
  custom: boolean;
  /** the line under its name; a built-in theme has its own */
  describe?: (theme: Theme) => string | undefined;
  actionsFor: (theme: Theme) => CardActions;
}): ReactElement {
  return (
    <ul className="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
      {themes.map((t) => (
        <ThemeCard
          key={t.id}
          theme={t}
          inUse={t.id === current}
          busy={busy}
          custom={custom}
          description={describe(t)}
          actions={actionsFor(t)}
        />
      ))}
    </ul>
  );
}
