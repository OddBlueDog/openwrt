// 802.11s mesh router side: /etc/config/mesh11sd, /etc/config/wireless (for
// available radio bands), /etc/config/milkflint, and milkflint.mesh status/sync.
import { getConfig, type Section } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import type { MilkflintReply } from '@/lib/ubus-schema.generated';
import { availableBands, type MeshBand, type MeshForm, type MeshStatus, toForm } from './model';

export interface MeshData {
  installed: boolean;
  form: MeshForm;
  bands: MeshBand[];
  mesh: Section[];
  milkflint: Section[];
  status: MeshStatus | null;
}

export function getMeshStatus(): Promise<MeshStatus> {
  return call('milkflint.mesh', 'status', {});
}

export async function loadMesh(): Promise<MeshData> {
  const [mesh, wireless, milkflint, status] = await Promise.all([
    getConfig('mesh11sd').catch((): Section[] => []),
    getConfig('wireless').catch((): Section[] => []),
    getConfig('milkflint').catch((): Section[] => []),
    getMeshStatus().catch((): MeshStatus | null => null),
  ]);
  const installed = status?.installed ?? mesh.length > 0;
  return {
    installed,
    form: toForm(mesh, wireless, milkflint),
    bands: availableBands(wireless),
    mesh,
    milkflint,
    status,
  };
}

/** Enable/restart /etc/init.d/mesh11sd when enabled, or stop/disable it when off. */
export function syncMesh(): Promise<MilkflintReply<'milkflint.mesh', 'sync'>> {
  return call('milkflint.mesh', 'sync', {});
}
