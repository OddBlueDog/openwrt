import { useMemo } from 'react';
import { type Namespace, translator, type Translate } from './core';
import { useLanguage } from './language';

/**
 * A namespace's texts in a component: const t = useT('wifi'); t('band.title').
 * The same function for the component's life (the language changing redraws
 * the interface from scratch), so it's safe in a hook's dependencies.
 */
export function useT<N extends Namespace>(ns: N): Translate<N> {
  // subscribes, so a component drawn outside I18nRoot redraws too; the
  // function reads the language when called, so it needn't change
  useLanguage();
  return useMemo(() => translator(ns), [ns]);
}
