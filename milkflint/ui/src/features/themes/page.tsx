import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { themeName } from './texts';
// Themes: how the interface looks. The theme in use is the router's, so every
// device that opens the interface shows it; light or dark is each device's
// own. Built-in themes can be customised into your own, kept on the router.
// #/themes lists them; #/themes/new/<id> customises one (a built-in, or a
// copy of your own); #/themes/edit/<id> changes one of yours. One of yours can
// be saved as a file, and added from one (src/theme/file.ts).
import { Link } from '@tanstack/react-router';
import { TriangleAlertIcon, UploadIcon } from 'lucide-react';
import { type ReactElement, useRef, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Segmented } from '@/components/ui/segmented';
import type { ApplyState } from '@/hooks/use-apply';
import { pageLink, useSubPath } from '@/lib/router';
import { type SchemeChoice, setTheme, useTheme, useThemes } from '@/lib/theme';
import { errorMessage } from '@/lib/utils';
import { contrastFailures } from '@/theme/checks';
import type { Theme } from '@/theme/contract';
import { schemesOf } from '@/theme/css';
import { baseOf, type CustomTheme, resolveCustom } from '@/theme/custom';
import { themes as builtIn } from '@/theme/themes';
import { type EditorSource, ThemeEditor } from './editor';
import { openThemeFile, saveThemeFile } from './files';
import { ThemeGrid } from './gallery';
import { useAddTheme, useDeleteTheme, useUseTheme } from './queries';

/** What #/themes/new/<id> or #/themes/edit/<id> opens, if that theme exists. */
function sourceFor(path: string, view: ReturnType<typeof useThemes>): EditorSource | undefined {
  const [action, id] = path.split('/');
  const mine = view.custom.find((c) => c.saved.id === id)?.saved;
  if (action === 'edit' && mine !== undefined)
    return { id: mine.id, name: mine.name, base: baseOf(mine, builtIn), colors: mine.colors };
  if (action !== 'new') return undefined;
  if (mine !== undefined)
    return {
      name: tx('themes', 'page.copyName', { name: mine.name }).slice(0, 40),
      base: baseOf(mine, builtIn),
      colors: structuredClone(mine.colors),
    };
  const theme = view.builtIn.find((t) => t.id === id);
  return theme === undefined
    ? undefined
    : {
        name: tx('themes', 'page.myName', { name: themeName(theme) }).slice(0, 40),
        base: theme,
        colors: { light: {}, dark: {} },
      };
}

/** How many pairs of an imported theme are below WCAG 2.2 AA, counted as the editor counts them. */
function pairsBelow(theme: CustomTheme): number {
  const { light, dark } = schemesOf(resolveCustom(theme, builtIn));
  return contrastFailures(light.color).length + contrastFailures(dark.color).length;
}

function SchemePicker(): ReactElement {
  const { choice } = useTheme();
  return (
    <div className="flex flex-wrap items-center gap-2">
      <span className="text-sm text-muted-foreground" id="themes-scheme-label">
        {tx('themes', 'page.scheme.title')}
      </span>
      <Segmented<SchemeChoice>
        label={tx('themes', 'page.scheme.label')}
        value={choice}
        options={[
          { value: 'light', label: tx('themes', 'page.scheme.light') },
          { value: 'system', label: tx('themes', 'page.scheme.system') },
          { value: 'dark', label: tx('themes', 'page.scheme.dark') },
        ]}
        onChange={setTheme}
      />
    </div>
  );
}

export function ThemesPage(): ReactElement {
  const path = useSubPath();
  const view = useThemes();
  const [state, setState] = useState<ApplyState>({ phase: 'idle' });
  const pickTheme = useUseTheme();
  const deleteTheme = useDeleteTheme();
  const addTheme = useAddTheme();
  const filePicker = useRef<HTMLInputElement>(null);
  // the last imported theme, when some of its text or lines are hard to see
  const [hardToSee, setHardToSee] = useState<string>();
  const busy = state.phase === 'applying';
  const source = path === '' ? undefined : sourceFor(path, view);

  const run = async (work: () => Promise<void>, note: string): Promise<void> => {
    setState({ phase: 'applying' });
    try {
      await work();
      setState({ phase: 'done', nothingChanged: false, note });
    } catch (e) {
      setState({ phase: 'failed', message: e instanceof Error ? e.message : String(e) });
    }
  };
  const pick = (theme: Theme): void => {
    void run(() => pickTheme.mutateAsync(theme.id), tx('themes', 'page.isInUse', { value: themeName(theme) }));
  };

  const importFile = async (file: File): Promise<void> => {
    setState({ phase: 'applying' });
    const failed = (message: string): void => {
      setState({ phase: 'failed', title: tx('themes', 'page.couldntImportThatFile'), message });
    };
    const read = await openThemeFile(file);
    if (!read.ok) {
      failed(read.error);
      return;
    }
    try {
      const added = await addTheme.mutateAsync(read.value);
      setHardToSee(pairsBelow(added) > 0 ? added.id : undefined);
      setState({
        phase: 'done',
        nothingChanged: false,
        title: tx('themes', 'page.themeImported'),
        note: tx('themes', 'page.isWithYourThemes', { name: added.name }),
      });
    } catch (e) {
      failed(errorMessage(e));
    }
  };
  // the import's warning goes with the theme, once it's deleted or its colours are changed
  const warned = view.custom.find((c) => c.saved.id === hardToSee)?.saved;
  const below = warned === undefined ? 0 : pairsBelow(warned);

  if (source !== undefined) {
    return (
      <>
        <ThemeEditor
          // a new path is a new draft
          key={path}
          source={source}
          takenIds={view.custom.map((c) => c.saved.id)}
          onStatus={setState}
        />
        <ApplyStatus state={state} />
      </>
    );
  }

  return (
    <>
      <PageHeader title={tx('themes', 'page.themes')} description={tx('themes', 'page.description')} actions={<SchemePicker />} />
      <div className="flex flex-col gap-8">
        {path !== '' && (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {tx('themes', 'page.missing')}
          </Note>
        )}
        <section aria-labelledby="themes-built-in" className="flex flex-col gap-3">
          <h2 id="themes-built-in" className="text-base font-semibold">
            {tx('themes', 'page.builtIn')}
          </h2>
          <ThemeGrid
            themes={view.builtIn}
            current={view.current}
            busy={busy}
            custom={false}
            actionsFor={(t) => ({
              onUse: () => {
                pick(t);
              },
              customise: `#/themes/new/${t.id}`,
            })}
          />
        </section>
        <section aria-labelledby="themes-yours" className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 id="themes-yours" className="text-base font-semibold">
              {tx('themes', 'page.yours')}
            </h2>
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => {
                filePicker.current?.click();
              }}
            >
              <UploadIcon />
              {tx('themes', 'page.importATheme')}
            </Button>
            <input
              ref={filePicker}
              type="file"
              aria-label={tx('themes', 'page.themeFile')}
              accept=".json,application/json"
              hidden
              onChange={(e) => {
                const file = e.currentTarget.files?.[0];
                e.currentTarget.value = '';
                if (file !== undefined) void importFile(file);
              }}
            />
          </div>
          {warned !== undefined && below > 0 && (
            <Note
              tone="warning"
              icon={<TriangleAlertIcon />}
              title={tx('themes', 'page.someTextOrLinesInAreHard', { name: warned.name })}
            >
              <T
                ns="themes"
                k="page.pairsBelow"
                values={{
                  count: below,
                  link: (c) => (
                    <Link {...pageLink('themes', `edit/${warned.id}`)} className="link">
                      {c}
                    </Link>
                  ),
                }}
              />
            </Note>
          )}
          {view.custom.length === 0 ? (
            <p className="max-w-prose text-sm text-muted-foreground">{tx('themes', 'page.noneYetCustomiseAThemeAboveTo')}</p>
          ) : (
            <ThemeGrid
              themes={view.custom.map((c) => c.theme)}
              current={view.current}
              busy={busy}
              custom
              describe={(t) => {
                const mine = view.custom.find((c) => c.saved.id === t.id);
                return mine && tx('themes', 'page.yourOwnFrom', { name: themeName(baseOf(mine.saved, builtIn)) });
              }}
              actionsFor={(t) => ({
                onUse: () => {
                  pick(t);
                },
                customise: `#/themes/new/${t.id}`,
                edit: `#/themes/edit/${t.id}`,
                onExport: () => {
                  const mine = view.custom.find((c) => c.saved.id === t.id);
                  if (mine !== undefined) saveThemeFile(mine.saved);
                },
                onDelete: () => {
                  void run(() => deleteTheme.mutateAsync(t.id), tx('themes', 'page.note.deleted', { name: t.name }));
                },
              })}
            />
          )}
        </section>
      </div>
      <ApplyStatus state={state} />
    </>
  );
}
