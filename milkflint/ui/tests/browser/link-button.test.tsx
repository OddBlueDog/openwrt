// A button that reads as a link stands among other words, so it has no
// padding of its own at its sides, whatever its size.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { expect, test } from 'vitest';
import { cleanup, render } from 'vitest-browser-react';
import { Button } from '@/components/ui/button';

test('a link button starts where its words do, in every size; the others keep their padding', async () => {
  const sizes = ['default', 'sm', 'lg'] as const;
  const screen = await render(
    <div>
      {sizes.map((size) => (
        <p key={size}>
          <Button variant="link" size={size}>{`link ${size}`}</Button>
          <Button variant="outline" size={size}>{`plain ${size}`}</Button>
        </p>
      ))}
      <Button variant="link" className="px-2">
        asked for
      </Button>
    </div>,
  );
  const sides = (name: string): string[] => {
    const { paddingLeft, paddingRight } = getComputedStyle(screen.getByRole('button', { name, exact: true }).element());
    return [paddingLeft, paddingRight];
  };
  for (const size of sizes) expect(sides(`link ${size}`), size).toEqual(['0px', '0px']);
  expect(sizes.map((size) => sides(`plain ${size}`)[0])).toEqual(['16px', '12px', '20px']);
  expect(sides('asked for')).toEqual(['8px', '8px']);
  await cleanup();
});
