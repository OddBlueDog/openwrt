// Language: the interface's language, the router's one setting (every device
// shows it; Automatic shows each device its browser's), and whether LuCI
// follows it, which it does where it has a language pack for the same one.
import { InfoIcon, LanguagesIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { ChoiceCards, type ChoiceOption } from '@/components/page-kit';
import { SaveBar } from '@/components/save-bar';
import { Alert, AlertDescription } from '@/components/ui/alert';
import { Card, CardContent } from '@/components/ui/card';
import { featureById } from '@/features';
import {
  activeLocale,
  Flag,
  type LanguageSetting,
  type LocaleInfo,
  localeInfo,
  offeredLocales,
  resolveSetting,
  setLanguage,
  T,
  translatedShare,
  useLanguage,
  useT,
} from '@/i18n';
import { listFormat } from '@/i18n/intl';
import type { LuciLanguages } from '@/lib/api/language';
import { errorMessage } from '@/lib/utils';

/** A language's name in the language shown ("German", "Allemand"); its English name where the browser can't say. */
function nameHere(l: LocaleInfo): string {
  try {
    const name = new Intl.DisplayNames([activeLocale()], { type: 'language' }).of(l.tag);
    return name === undefined || name === l.tag ? l.english : name;
  } catch {
    return l.english;
  }
}

/** A language's own name, marked as that language. */
function Own({ l }: { l: LocaleInfo }): ReactElement {
  return (
    <span lang={l.tag} className="inline-flex items-center gap-2">
      <Flag flag={l.flag} className="text-base" />
      {l.name}
    </span>
  );
}

/** What LuCI does with the setting: follows, has no pack for it (and which to add), or picks for itself. */
function LuciStatus({ setting, luci }: { setting: LanguageSetting; luci: LuciLanguages }): ReactElement {
  const t = useT('language');
  if (setting === 'auto') {
    const installed = luci.languages.length;
    return <p>{installed === 0 ? t('luci.autoNone') : t('luci.auto', { list: listFormat().format(luci.languages) })}</p>;
  }
  const l = localeInfo(setting);
  if (l === undefined) return <p>{t('luci.autoNone')}</p>;
  const name = nameHere(l);
  const has = l.luci.find((code) => code === 'en' || luci.languages.includes(code));
  if (has !== undefined) return <p>{t('luci.following', { name })}</p>;
  const pack = l.luci[0];
  if (pack === undefined) return <p>{t('luci.none', { name })}</p>;
  return (
    <p>
      <T
        ns="language"
        k="luci.missing"
        values={{
          name,
          pack: pack.replace('_', '-'),
          code: (c) => <code className="rounded bg-muted px-1 py-0.5 font-mono text-xs">{c}</code>,
        }}
      />
    </p>
  );
}

export function LanguagePage(): ReactElement {
  const t = useT('language');
  const feature = featureById('language');
  const { setting, luci } = useLanguage();
  // Follow the router or the menu picker until this page has an edit.
  const [edit, setEdit] = useState<LanguageSetting>();
  const choice = edit ?? setting;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const automatic = localeInfo(resolveSetting('auto'));

  const hint = (l: LocaleInfo): string | undefined => {
    const share = translatedShare(l.tag);
    const here = nameHere(l);
    const parts = [here === l.name ? undefined : here, share < 0.995 ? t('partial', { share }) : undefined];
    const shown = parts.filter((p) => p !== undefined);
    return shown.length === 0 ? undefined : shown.join(' · ');
  };

  const options: ChoiceOption<LanguageSetting>[] = [
    {
      value: 'auto',
      label: t('auto.label'),
      icon: LanguagesIcon,
      hint: t('auto.hint', { name: automatic?.name ?? 'English' }),
    },
    ...offeredLocales.map((l): ChoiceOption<LanguageSetting> => {
      const h = hint(l);
      return { value: l.tag, label: <Own l={l} />, ...(h === undefined ? {} : { hint: h }) };
    }),
  ];

  const save = async (): Promise<void> => {
    setBusy(true);
    setError(undefined);
    try {
      await setLanguage(choice);
      setEdit(undefined);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <PageHeader title={feature.title} description={feature.description} />
      <div className="flex flex-col gap-6">
        {error !== undefined && (
          <Alert variant="destructive" role="alert">
            <TriangleAlertIcon />
            <AlertDescription>{error}</AlertDescription>
          </Alert>
        )}
        <Card>
          <CardHeading title={t('choose.title')} description={t('choose.description')} />
          <CardContent>
            <ChoiceCards
              label={t('choose.label')}
              value={choice}
              options={options}
              onChange={(next) => {
                setEdit(next === setting ? undefined : next);
                setError(undefined);
              }}
              columns={3}
              disabled={busy}
            />
          </CardContent>
        </Card>
        {luci !== undefined && (
          <Card>
            <CardHeading title={t('luci.title')} description={t('luci.description')} />
            <CardContent className="text-sm">
              <LuciStatus setting={setting} luci={luci} />
            </CardContent>
          </Card>
        )}
        <Note tone="info" icon={<InfoIcon />} title={t('about.title')}>
          {t('about.body')}
        </Note>
      </div>
      <SaveBar
        visible={choice !== setting}
        busy={busy}
        invalid={false}
        onSave={() => void save()}
        onRevert={() => {
          setEdit(undefined);
          setError(undefined);
        }}
      />
    </>
  );
}
