// What the extra passwords' sheet reads: the wireless config, the subnets and
// whether WED is on. Writing is plain UCI (model.ts's changes).
import { getConfig, type Section } from '@/lib/api/uci';
import { wedOn } from '../tuning/wed';
import { type PpskData, subnetsOf, wifiNames } from './model';

export async function loadPasswords(): Promise<PpskData> {
  const [wireless, network, milkflint] = await Promise.all([
    getConfig('wireless'),
    getConfig('network'),
    getConfig('milkflint').catch((): Section[] => []),
  ]);
  return { wireless, names: wifiNames(wireless), subnets: subnetsOf(network, milkflint), wed: wedOn(milkflint) };
}
