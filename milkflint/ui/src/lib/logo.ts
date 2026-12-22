// MilkFlint's mark as SVG paths on a 64 x 64 square (docs/logo.svg): the
// flint, chipped to a point, and the milk it's half full of. The menu draws
// it as it is; Home's traffic map pours the milk to how full the line is.
export const LOGO_SIZE = 64;
export const STONE =
  'M39.1 6.6 51.9 17.4Q55 20 55.5 24L57.5 40Q58 44 55.2 46.8L44.8 57.2Q42 60 38 60H23Q19 60 16.5 56.9L8.5 47.1Q6 44 6.8 40.1L10.2 22.9Q11 19 14.4 16.9L32.6 6.1Q36 4 39.1 6.6Z';
export const MILK = 'M0 37C11 30.5 21 30.5 32 35.5S52 41 64 34V64H0Z';
/** The stone's rim, stroked around STONE: the milk stays inside it. */
export const STONE_RIM = 3.2;
/** Where the stone's inside starts and ends, top and bottom. */
export const STONE_TOP = 5.5;
export const STONE_FOOT = 60;
