// The page's blocks, in the order they're drawn.
import { acceptRoutes } from './accept-routes';
import { admin } from './admin';
import type { Brick } from './brick';
import { names } from './names';
import { offerExit } from './offer-exit';
import { reach } from './reach';
import { serveDns } from './serve-dns';
import { share } from './share';
import { ssh } from './ssh';
import { useExit } from './use-exit';

export const bricks: readonly Brick[] = [share, offerExit, serveDns, admin, ssh, reach, names, acceptRoutes, useExit];
