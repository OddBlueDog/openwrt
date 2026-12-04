// Each kind of subnet's icon, for the add sheet's choices and the quick starts.
import { BriefcaseIcon, CctvIcon, HousePlugIcon, SlidersHorizontalIcon, UsersIcon } from 'lucide-react';

export const kindIcons = {
  visitors: UsersIcon,
  devices: HousePlugIcon,
  cameras: CctvIcon,
  work: BriefcaseIcon,
  custom: SlidersHorizontalIcon,
} as const;
