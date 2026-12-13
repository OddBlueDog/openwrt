import { CalculatorIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { Button } from '@/components/ui/button';
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { suggestedLimit } from './surface';

function Measurement({
  direction,
  value,
  onChange,
}: {
  direction: 'download' | 'upload';
  value: string;
  onChange: (v: string) => void;
}): ReactElement {
  const id = 'measured-' + direction;
  const limit = suggestedLimit(value);
  const invalid = value !== '' && limit === undefined;
  return (
    <div className="grid gap-1.5">
      <Label htmlFor={id}>Measured {direction}</Label>
      <div className="flex items-center gap-2">
        <Input
          id={id}
          inputMode="decimal"
          value={value}
          className="tabular"
          onChange={(e) => {
            onChange(e.target.value);
          }}
          aria-invalid={invalid}
          aria-describedby={id + '-unit ' + id + '-result'}
        />
        <span className="text-sm text-muted-foreground" id={id + '-unit'}>
          Mbit/s
        </span>
      </div>
      <p
        id={id + '-result'}
        aria-live="polite"
        className={invalid ? 'text-xs text-destructive' : 'text-xs text-muted-foreground tabular'}
      >
        {invalid
          ? 'Enter a speed from 0.001 to 10,000 Mbit/s.'
          : 'Suggested limit · ' + (limit === undefined ? '—' : limit + ' Mbit/s')}
      </p>
    </div>
  );
}

/** Measurements are local to the dialog. Never take another 10% off the current limits. */
export function LimitCalculator({ onUse }: { onUse: (download: string, upload: string) => void }): ReactElement {
  const [open, setOpen] = useState(false);
  const [down, setDown] = useState('');
  const [up, setUp] = useState('');
  const download = suggestedLimit(down);
  const upload = suggestedLimit(up);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <Button type="button" size="sm" variant="outline">
          <CalculatorIcon /> Calculate limits
        </Button>
      </DialogTrigger>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>Calculate limits</DialogTitle>
          <DialogDescription>
            Enter the results of a wired speed test with Smart Queue off. Start with 90% of each speed. You can adjust the limits
            before saving.
          </DialogDescription>
        </DialogHeader>
        <form
          className="grid gap-4"
          onSubmit={(e) => {
            e.preventDefault();
            if (download === undefined || upload === undefined) return;
            onUse(download, upload);
            setOpen(false);
          }}
        >
          <Measurement direction="download" value={down} onChange={setDown} />
          <Measurement direction="upload" value={up} onChange={setUp} />
          <DialogFooter>
            <DialogClose asChild>
              <Button type="button" variant="outline">
                Cancel
              </Button>
            </DialogClose>
            <Button type="submit" disabled={download === undefined || upload === undefined}>
              Use these limits
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
