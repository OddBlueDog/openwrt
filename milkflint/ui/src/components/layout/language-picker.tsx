// The language in use, as its flag beside the light/dark switch; it opens a
// short list of the languages to switch to at once, and a link to the
// Language page. Each language is listed in its own words (with its own lang,
// so a screen reader says it right); Automatic shows the one it came to.
import { Link } from '@tanstack/react-router';
import { CheckIcon, LanguagesIcon, LoaderCircleIcon, SettingsIcon } from 'lucide-react';
import { type KeyboardEvent, type ReactElement, useCallback, useId, useRef, useState } from 'react';
import { Flag, type LanguageSetting, offeredLocales, setLanguage, useLanguage, useT } from '@/i18n';
import { pageLink } from '@/lib/router';
import { cn, errorMessage } from '@/lib/utils';
import { useDismiss } from './dismiss';

const itemClass =
  'flex w-full cursor-pointer items-center gap-2.5 rounded-md px-2.5 py-1.5 text-start text-sm hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:outline-none disabled:cursor-wait';

export function LanguagePicker({
  className,
  side = 'top',
  align = 'start',
  showName = false,
}: {
  className?: string;
  /** Where the list opens: above the button (the rail's footer), below it (a top bar), or in place, pushing what's below down (inside another popup) */
  side?: 'top' | 'bottom' | 'inline';
  align?: 'start' | 'end';
  /** The language's name beside the flag, not just the flag */
  showName?: boolean;
}): ReactElement {
  const t = useT('shell');
  const { setting, locale } = useLanguage();
  const [open, setOpen] = useState(false);
  const [saving, setSaving] = useState<LanguageSetting>();
  const [error, setError] = useState<string>();
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const panel = useId();

  const dismiss = useCallback((next: boolean) => {
    if (!next && root.current?.contains(document.activeElement) === true) button.current?.focus();
    setOpen(next);
    if (!next) setError(undefined);
  }, []);
  useDismiss(open, dismiss, root);

  const pick = async (next: LanguageSetting): Promise<void> => {
    if (next === setting) {
      dismiss(false);
      return;
    }
    setSaving(next);
    setError(undefined);
    try {
      await setLanguage(next);
      // Automatic and an explicit choice can show the same language.
      dismiss(false);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setSaving(undefined);
    }
  };

  // up and down move through the list, as in a menu
  const onKey = (e: KeyboardEvent): void => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    const items = [...(list.current?.querySelectorAll<HTMLElement>('button, a') ?? [])];
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next = items[(at + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length];
    if (next !== undefined) {
      e.preventDefault();
      next.focus();
    }
  };

  const options: { value: LanguageSetting; label: ReactElement; lang?: string }[] = [
    {
      value: 'auto',
      label: (
        <>
          <LanguagesIcon aria-hidden="true" className="w-[1.25em] shrink-0 text-muted-foreground" />
          <span className="min-w-0 flex-1 truncate">{t('language.automatic')}</span>
        </>
      ),
    },
    ...offeredLocales.map((l) => ({
      value: l.tag,
      lang: l.tag,
      label: (
        <>
          <Flag flag={l.flag} />
          <span className="min-w-0 flex-1 truncate">{l.name}</span>
        </>
      ),
    })),
  ];

  return (
    <div ref={root} className={cn('relative', className)}>
      <button
        ref={button}
        type="button"
        aria-expanded={open}
        aria-controls={panel}
        aria-label={t('language.button', { name: locale.name })}
        title={t('language.button', { name: locale.name })}
        onClick={() => {
          setOpen((o) => !o);
        }}
        className={cn(
          'flex h-9 w-full cursor-pointer items-center gap-2 rounded-lg px-2.5 text-sm font-medium text-sidebar-foreground transition-colors duration-fast hover:bg-sidebar-accent hover:text-sidebar-accent-foreground',
          open && 'bg-sidebar-accent',
        )}
      >
        <Flag flag={locale.flag} className="text-base" />
        {showName && (
          <span lang={locale.tag} className="min-w-0 flex-1 truncate text-start">
            {locale.name}
          </span>
        )}
      </button>
      <div
        id={panel}
        hidden={!open}
        className={cn(
          'rounded-lg border bg-popover p-1 text-popover-foreground',
          side === 'inline'
            ? 'mt-1'
            : cn(
                'absolute z-50 w-60 animate-[mf-pop-in_var(--mf-duration-base)_var(--mf-ease-enter)] shadow-lg',
                side === 'top' ? 'bottom-full mb-1' : 'top-full mt-1',
                align === 'start' ? 'start-0' : 'end-0',
              ),
        )}
      >
        {open && (
          <>
            <p className="px-2.5 pt-1.5 pb-1 text-xs font-medium text-muted-foreground">{t('language.heading')}</p>
            {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- arrow keys between its buttons */}
            <ul ref={list} onKeyDown={onKey} className="flex max-h-[min(24rem,70dvh)] flex-col overflow-y-auto">
              {options.map((o) => {
                const current = o.value === setting;
                return (
                  <li key={o.value}>
                    <button
                      type="button"
                      lang={o.lang}
                      aria-current={current || undefined}
                      disabled={saving !== undefined}
                      onClick={() => void pick(o.value)}
                      className={cn(itemClass, current && 'font-semibold')}
                    >
                      {o.label}
                      {saving === o.value ? (
                        <LoaderCircleIcon aria-label={t('language.saving')} className="size-4 shrink-0 animate-spin" />
                      ) : (
                        current && <CheckIcon aria-hidden="true" className="size-4 shrink-0 text-primary" />
                      )}
                    </button>
                    {o.value === 'auto' && setting === 'auto' && (
                      <p lang={locale.tag} className="flex items-center gap-2.5 px-2.5 pb-1.5 text-xs text-muted-foreground">
                        <Flag flag={locale.flag} />
                        {locale.name}
                      </p>
                    )}
                  </li>
                );
              })}
              <li className="mt-1 border-t pt-1">
                <Link
                  {...pageLink('language')}
                  onClick={() => {
                    setOpen(false);
                  }}
                  className={cn(itemClass, 'text-muted-foreground')}
                >
                  <SettingsIcon aria-hidden="true" className="size-4 shrink-0" />
                  {t('language.settings')}
                </Link>
              </li>
            </ul>
            {error !== undefined && (
              <p role="alert" className="px-2.5 py-1.5 text-xs font-medium text-destructive">
                {error}
              </p>
            )}
          </>
        )}
      </div>
    </div>
  );
}
