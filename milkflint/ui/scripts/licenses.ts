// The licence files the image serves at /licenses/milkflint/: LICENSE.txt, and
// THIRD-PARTY-NOTICES.txt, which `pnpm notices` writes.
import { fileURLToPath } from 'node:url';

export const LICENSES = fileURLToPath(
  new URL('../../../package/milkflint/milkflint-ui/files/features/milkflint/licenses/', import.meta.url),
);
