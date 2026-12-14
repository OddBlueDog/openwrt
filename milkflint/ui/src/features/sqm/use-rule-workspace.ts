import { evaluate } from '@tanstack/react-form';
import { useCallback, useId, useMemo, useRef, useState } from 'react';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import type { SqmForm } from './model';
import type { LibraryView } from './preset-dialog';
import type { PriorityRule } from './priority-presets';

export function focusAfterRender(target: () => HTMLElement | null): void {
  requestAnimationFrame(() => {
    const element = target();
    if (!element || element.closest('[hidden]')) return;
    element.focus({ preventScroll: true });
    element.scrollIntoView({ block: 'center' });
  });
}

/** Runs `then` once `find` has its element, or after about three seconds without it. */
export function whenPresent(find: () => HTMLElement | null, then: () => void, frames = 180): void {
  if (find() !== null || frames <= 0) then();
  else
    requestAnimationFrame(() => {
      whenPresent(find, then, frames - 1);
    });
}

interface Addition {
  values: SqmForm;
  before: SqmForm;
  start: number;
  count: number;
}

// Keep the view above the tab bodies. Rows use their original indices even
// when a keyword search, a mapped priority or a validation error reveals one.
function useRuleList() {
  const id = useId();
  const input = useRef<HTMLInputElement>(null);
  const [view, show] = useState<LibraryView>();
  const [search, setSearch] = useState('');
  const [priority, setPriority] = useState('all');
  const [expanded, expand] = useState<Set<number>>(new Set());
  const [editing, setEditing] = useState<Set<number>>(new Set());
  return useMemo(
    () => ({ id, input, view, show, search, setSearch, priority, setPriority, expanded, expand, editing, setEditing }),
    [id, view, search, priority, expanded, editing],
  );
}

interface Workspace {
  list: ReturnType<typeof useRuleList>;
  filter: (priority: string) => void;
  reveal: (index: number, field?: string) => void;
  insert: (extra: PriorityRule[], start?: number) => void;
  addition: Addition | undefined;
  undo: () => void;
  last: { index: number; rule: PriorityRule } | undefined;
  forget: () => void;
}

export function useRuleWorkspace(form: SettingsFormApi<SqmForm>, values: SqmForm, saving: boolean): Workspace {
  const list = useRuleList();
  const { id, input, setSearch, setPriority, expanded, expand, setEditing } = list;
  const [addition, remember] = useState<Addition>();
  const [last, setLast] = useState<{ index: number; rule: PriorityRule }>();
  if (addition && (saving || !evaluate(addition.values, values))) remember(undefined);

  const filter = (next: string) => {
    setSearch('');
    setPriority(next);
    setEditing(new Set());
    focusAfterRender(() => input.current ?? document.getElementById(id + '-title'));
  };
  const reveal = (index: number, field = 'toggle') => {
    setSearch('');
    setPriority('all');
    setEditing(new Set());
    expand(new Set(expanded).add(index));
    focusAfterRender(
      () =>
        document.getElementById(id + '-' + String(index) + '-' + field) ??
        document.getElementById(id + '-' + String(index) + '-toggle') ??
        document.getElementById(id + '-title'),
    );
  };
  const insert = useCallback(
    (extra: PriorityRule[], start = values.rules.length) => {
      if (extra.length === 0) return;
      const rules = [...values.rules.slice(0, start), ...extra, ...values.rules.slice(start)];
      const next = { ...values, rules, custom: true };
      if (!values.custom) form.setFieldValue('custom', true);
      form.setFieldValue('rules', rules);
      remember({ values: next, before: values, start, count: extra.length });
      const first = extra[0];
      if (first) setLast({ index: start, rule: first });
      setSearch('');
      setPriority('all');
      setEditing(new Set());
      const moved = new Set([...expanded].map((i) => (i < start ? i : i + extra.length)));
      expand(extra.length === 1 ? moved.add(start) : new Set());
      focusAfterRender(() => document.getElementById(id + '-' + String(start) + (extra.length === 1 ? '-name' : '-toggle')));
    },
    [values, form, expanded, id, setSearch, setPriority, expand, setEditing],
  );
  const undo = () => {
    if (!addition || !evaluate(addition.values, values)) return;
    const { before, start, count } = addition;
    form.setFieldValue('rules', before.rules);
    if (!before.custom) form.setFieldValue('custom', false);
    setLast(undefined);
    remember(undefined);
    expand(new Set([...expanded].filter((i) => i < start || i >= start + count).map((i) => (i < start ? i : i - count))));
    focusAfterRender(() => document.getElementById('priority-find'));
  };
  return {
    list,
    filter,
    reveal,
    insert,
    addition,
    undo,
    last,
    // Back to the saved list: its rows have their saved positions again, so
    // which were open or being edited says nothing about them any more.
    forget: () => {
      remember(undefined);
      setLast(undefined);
      expand(new Set());
      setEditing(new Set());
    },
  };
}
