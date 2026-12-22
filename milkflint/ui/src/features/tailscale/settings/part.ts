// What a block's own settings are drawn from.
import type { TailscaleData } from '../build';
import type { TailscaleForm, TailscaleStatus } from '../model';

export interface PartProps {
  form: TailscaleForm;
  data: TailscaleData;
  /** undefined until Tailscale has said */
  status: TailscaleStatus | undefined;
  /** each setting's error, by its name in the form */
  errors: Partial<Record<string, string>>;
  set: (change: Partial<TailscaleForm>) => void;
}
