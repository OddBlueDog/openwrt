// The controls of one filtering choice: what is filtered, the extra lists,
// SafeSearch and YouTube. Used by Device control's sheet and by a network's
// on Filtered Milk.
import { TriangleAlertIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Note } from '@/components/note';
import { Segmented } from '@/components/ui/segmented';
import { useT } from '@/i18n';
import { SwitchRow } from '../firewall/parts';
import { type Choice, type Filtering, FILTERINGS, QUICK_LISTS, type YouTube, YOUTUBE } from './choice';

export function ChoiceFields({
  id,
  value,
  onChange,
  safeHint,
}: {
  id: string;
  value: Choice;
  onChange: (next: Choice) => void;
  /** what SafeSearch covers, or what it needs here */
  safeHint: ReactNode;
}): ReactElement {
  const t = useT('dnsfilter');
  const set = (part: Partial<Choice>): void => {
    onChange({ ...value, ...part });
  };
  return (
    <div className="grid gap-4">
      <div className="grid gap-2">
        <span className="text-sm font-medium">{t('choice.filtering')}</span>
        <Segmented<Filtering>
          label={t('choice.filtering')}
          value={value.filtering}
          onChange={(filtering) => {
            set({ filtering });
          }}
          options={FILTERINGS.map((m) => ({ value: m, label: t(`choice.mode.${m}`) }))}
        />
        {value.filtering === 'off' ? (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {t('choice.offWarning')}
          </Note>
        ) : (
          <p className="text-xs text-muted-foreground">{t(`choice.modeHint.${value.filtering}`)}</p>
        )}
      </div>
      {value.filtering !== 'off' && (
        <div className="grid gap-2">
          <span className="text-sm font-medium">{t('choice.alsoBlock')}</span>
          {QUICK_LISTS.map((quick) => (
            <SwitchRow
              key={quick.id}
              id={`${id}-${quick.key}`}
              checked={value.lists.includes(quick.id)}
              onChange={(on) => {
                set({ lists: on ? [...value.lists, quick.id] : value.lists.filter((x) => x !== quick.id) });
              }}
              title={t(`choice.quick.${quick.key}`)}
            />
          ))}
        </div>
      )}
      <SwitchRow
        id={`${id}-safe`}
        checked={value.safeSearch}
        onChange={(safeSearch) => {
          set({ safeSearch });
        }}
        title={t('choice.safeSearch')}
        hint={safeHint}
      />
      <div className="grid gap-2">
        <span className="text-sm font-medium">{t('choice.youtube')}</span>
        <Segmented<YouTube>
          label={t('choice.youtube')}
          value={value.youtube}
          onChange={(youtube) => {
            set({ youtube });
          }}
          options={YOUTUBE.map((y) => ({ value: y, label: t(`choice.youtubeMode.${y}`) }))}
        />
      </div>
    </div>
  );
}
