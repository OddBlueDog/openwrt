// The extra passwords' reads (see ARCHITECTURE.md).
import { type RouterQuery, settingsQuery } from '@/lib/query/options';
import { loadPasswords } from './api';
import type { PpskData } from './model';

export const passwordQueries = {
  settings: (): RouterQuery<PpskData> => settingsQuery(['wifi', 'passwords'], loadPasswords),
};
