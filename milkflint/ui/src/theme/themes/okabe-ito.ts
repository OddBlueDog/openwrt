// Okabe-Ito: the colour-blind-safe palette of Masataka Okabe and Kei Ito
// (Color Universal Design) on neutral greys. Type, shape, layout and
// Home's widgets are Plain milk's.
//
// A colour is as published wherever it passes the checks (checks.ts and
// tests/theme.test.ts). In dark every one is, with sky blue as the accent
// (blue is under 4.5:1 there). On white, some are darkened, each keeping its
// hue:
//   success (bluish green), warning (orange), destructive (vermillion) and
//     info (sky blue) are text, and the published ones are under 4.5:1.
//     Green and vermillion go darker than that needs, so that the four
//     states stay 0.06 apart in every colour vision, as chart lines do;
//   chart-5 (orange) is under 3:1 as a line, and stays near vermillion or
//     reddish purple until it's this dark.
// Yellow and sky blue would need to change more than orange to be the sixth
// line on white, so they're lines in dark only.
import type { Theme } from '../contract.ts';
import { logo, mono, ramp } from '../primitives.ts';
import { plainMilk } from './plain-milk.ts';

/** As published. */
const palette = {
  black: '#000000',
  orange: '#e69f00',
  skyBlue: '#56b4e9',
  bluishGreen: '#009e73',
  yellow: '#f0e442',
  blue: '#0072b2',
  vermillion: '#d55e00',
  reddishPurple: '#cc79a7',
} as const;

/** Darkened to be read on white. */
const onWhite = {
  bluishGreen: '#007351',
  orange: '#966500',
  vermillion: '#963e00',
  skyBlue: '#0077a9',
  orangeLine: '#8a5d00',
} as const;

/** Blue's own hue, lighter and darker: tints, hover, the "how much" ramp. */
const blue = ramp(244, {
  50: [96.5, 0.017],
  100: [93, 0.035],
  200: [84, 0.075],
  300: [69, 0.12],
  700: [46.5, 0.113],
  800: [38, 0.092],
} as const);

/** Sky blue's, the same for dark. */
const sky = ramp(236, {
  200: [87, 0.06],
  300: [80, 0.095],
  600: [54, 0.105],
  800: [39, 0.075],
  850: [34, 0.063],
  900: [29, 0.05],
  950: [23.5, 0.035],
} as const);

export const okabeIto = {
  ...plainMilk,
  id: 'okabe-ito',
  name: 'Okabe-Ito',
  description: 'The Okabe-Ito palette, made to be told apart in every kind of colour vision.',
  schemes: {
    light: {
      color: {
        background: mono[97],
        foreground: palette.black,
        card: mono[100],
        'card-foreground': palette.black,
        popover: mono[100],
        'popover-foreground': palette.black,
        muted: mono[96.5],
        'muted-foreground': mono[45],
        secondary: mono[96.5],
        'secondary-foreground': palette.black,
        accent: mono[95],
        'accent-foreground': palette.black,
        primary: palette.blue,
        'primary-hover': blue[700],
        'primary-foreground': mono[100],
        'primary-subtle': blue[50],
        'primary-subtle-foreground': blue[800],
        success: onWhite.bluishGreen,
        'success-foreground': mono[100],
        'success-subtle': 'oklch(96.5% 0.025 165)',
        warning: onWhite.orange,
        'warning-foreground': mono[100],
        'warning-subtle': 'oklch(96.5% 0.03 77)',
        destructive: onWhite.vermillion,
        'destructive-foreground': mono[100],
        'destructive-subtle': 'oklch(96.5% 0.02 48)',
        info: onWhite.skyBlue,
        'info-foreground': mono[100],
        'info-subtle': 'oklch(96.5% 0.018 236)',
        border: mono[90],
        rule: mono[82],
        input: mono[55],
        ring: palette.blue,
        selection: blue[100],
        scrim: 'oklch(10% 0 0 / 0.42)',
        sidebar: mono[100],
        'sidebar-foreground': mono[32],
        'sidebar-muted-foreground': mono[45],
        'sidebar-accent': mono[95],
        'sidebar-accent-foreground': palette.black,
        'sidebar-primary': blue[50],
        'sidebar-primary-foreground': blue[800],
        'sidebar-border': mono[90],
        'sidebar-ring': palette.blue,
        'chart-1': palette.blue,
        'chart-2': palette.vermillion,
        'chart-3': palette.bluishGreen,
        'chart-4': palette.reddishPurple,
        'chart-5': onWhite.orangeLine,
        'chart-6': palette.black,
        'chart-grid': mono[93],
        'chart-axis': mono[45],
        'ramp-1': blue[100],
        'ramp-2': blue[200],
        'ramp-3': blue[300],
        'ramp-4': palette.blue,
        'ramp-5': blue[800],
        'brand-stone': logo.stone,
        'brand-milk': logo.milk,
      },
      elevation: plainMilk.schemes.light.elevation,
      more: {
        'muted-foreground': mono[30],
        'sidebar-muted-foreground': mono[30],
        'chart-axis': mono[30],
        border: mono[70],
        rule: mono[55],
        input: mono[35],
      },
    },
    dark: {
      color: {
        background: mono[14],
        foreground: mono[97],
        card: mono[18],
        'card-foreground': mono[97],
        popover: mono[21],
        'popover-foreground': mono[97],
        muted: mono[21],
        'muted-foreground': mono[71],
        secondary: mono[24],
        'secondary-foreground': mono[97],
        accent: mono[24],
        'accent-foreground': mono[97],
        primary: palette.skyBlue,
        'primary-hover': sky[300],
        'primary-foreground': palette.black,
        'primary-subtle': sky[900],
        'primary-subtle-foreground': sky[200],
        success: palette.bluishGreen,
        'success-foreground': palette.black,
        'success-subtle': 'oklch(20% 0.03 165)',
        warning: palette.orange,
        'warning-foreground': palette.black,
        'warning-subtle': 'oklch(22% 0.035 77)',
        destructive: palette.vermillion,
        'destructive-foreground': palette.black,
        'destructive-subtle': 'oklch(20% 0.035 48)',
        info: palette.skyBlue,
        'info-foreground': palette.black,
        'info-subtle': sky[950],
        border: mono[27],
        rule: mono[36],
        input: mono[55],
        ring: palette.skyBlue,
        selection: sky[800],
        scrim: 'oklch(0% 0 0 / 0.6)',
        sidebar: mono[18],
        'sidebar-foreground': mono[89],
        'sidebar-muted-foreground': mono[71],
        'sidebar-accent': mono[24],
        'sidebar-accent-foreground': mono[97],
        'sidebar-primary': sky[900],
        'sidebar-primary-foreground': sky[200],
        'sidebar-border': mono[27],
        'sidebar-ring': palette.skyBlue,
        'chart-1': palette.skyBlue,
        'chart-2': palette.vermillion,
        'chart-3': palette.bluishGreen,
        'chart-4': palette.reddishPurple,
        'chart-5': palette.orange,
        'chart-6': palette.yellow,
        'chart-grid': mono[27],
        'chart-axis': mono[71],
        'ramp-1': sky[850],
        'ramp-2': sky[800],
        'ramp-3': sky[600],
        'ramp-4': palette.skyBlue,
        'ramp-5': sky[200],
        'brand-stone': logo.stoneOnDark,
        'brand-milk': logo.milk,
      },
      elevation: plainMilk.schemes.dark.elevation,
      more: {
        'muted-foreground': mono[90],
        'sidebar-muted-foreground': mono[90],
        'chart-axis': mono[90],
        border: mono[50],
        rule: mono[60],
        input: mono[78],
      },
    },
  },
} as const satisfies Theme;
