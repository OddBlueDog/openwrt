// SearchSelect in a real browser: a choice made with the mouse closes the
// list but leaves the focus in the box, and a click on the box (its arrows)
// opens the list again, without clicking away first.
import { type ReactElement, useState } from 'react';
import { afterEach, expect, test } from 'vitest';
import { userEvent } from 'vitest/browser';
import { cleanup } from 'vitest-browser-react';
import { SearchSelect } from '@/components/search-select';
import { renderWithProviders } from './render';

const options = [
  { value: 'a', label: 'Laptop' },
  { value: 'b', label: 'Phone' },
  { value: 'c', label: 'Tablet' },
];

function Picker(): ReactElement {
  const [value, setValue] = useState('');
  return (
    <>
      <label htmlFor="pick">Device</label>
      <SearchSelect id="pick" options={options} value={value} onChange={setValue} placeholder="Add a device…" />
    </>
  );
}

afterEach(async () => {
  await cleanup();
});

test('after a choice made with the mouse, a click on the box opens the list again', async () => {
  const screen = await renderWithProviders(<Picker />);
  const box = screen.getByRole('combobox', { name: 'Device' });
  await box.click();
  await expect.element(screen.getByRole('listbox')).toBeVisible();
  await screen.getByRole('option', { name: 'Phone' }).click();
  await expect.element(box).toHaveAttribute('aria-expanded', 'false');
  await expect.element(box).toHaveValue('Phone');
  expect(document.activeElement).toBe(box.element());

  await box.click();
  await expect.element(box).toHaveAttribute('aria-expanded', 'true');
  await expect.element(screen.getByRole('option', { name: 'Tablet' })).toBeVisible();
  // the choice selected, ready to be typed over
  const input = box.element() as HTMLInputElement;
  expect([input.selectionStart, input.selectionEnd]).toEqual([0, 'Phone'.length]);
});

test('the arrow keys open it again after a choice too', async () => {
  const screen = await renderWithProviders(<Picker />);
  const box = screen.getByRole('combobox', { name: 'Device' });
  await box.click();
  await screen.getByRole('option', { name: 'Laptop' }).click();
  await expect.element(box).toHaveAttribute('aria-expanded', 'false');
  box.element().dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
  await expect.element(box).toHaveAttribute('aria-expanded', 'true');
  // on the chosen option, not wherever the last search left the highlight
  await expect.element(box).toHaveAttribute('aria-activedescendant', 'pick-option-a');
});

test('opening it keeps the choice in the box, selected, and typing replaces it', async () => {
  const screen = await renderWithProviders(<Picker />);
  const box = screen.getByRole('combobox', { name: 'Device' });
  await box.click();
  await screen.getByRole('option', { name: 'Tablet' }).click();
  // away and back: the click that gives it the focus
  (box.element() as HTMLInputElement).blur();
  await box.click();
  await expect.element(box).toHaveAttribute('aria-expanded', 'true');
  await expect.element(box).toHaveValue('Tablet');
  const input = box.element() as HTMLInputElement;
  expect([input.selectionStart, input.selectionEnd]).toEqual([0, 'Tablet'.length]);
  // every option until something is typed, the chosen one marked
  await expect.element(screen.getByRole('option', { name: 'Laptop' })).toBeVisible();
  await expect.element(screen.getByRole('option', { name: 'Tablet' })).toHaveAttribute('aria-selected', 'true');

  // typed keys, not fill(), which would empty the box whatever was selected
  await userEvent.keyboard('pho');
  await expect.element(box).toHaveValue('pho');
  await expect.element(screen.getByRole('option', { name: 'Phone' })).toBeVisible();
  await expect.element(screen.getByRole('option', { name: 'Laptop' })).not.toBeInTheDocument();

  // Escape puts the choice back
  box.element().dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
  await expect.element(box).toHaveAttribute('aria-expanded', 'false');
  await expect.element(box).toHaveValue('Tablet');
});
