import { useEffect, useState } from 'react';

/**
 * A firmware file dropped anywhere on the page is taken while `accept` says
 * so; at other times a drop does nothing (rather than the browser opening
 * the file and leaving the page). Anything else, like text for a search box,
 * is the browser's. Gives whether a file is held over the page.
 */
export function useFileDrop(accept: boolean, take: (file: File) => void): boolean {
  const [dragging, setDragging] = useState(false);
  useEffect(() => {
    let depth = 0; // dragenter/dragleave come for every element crossed
    const files = (e: DragEvent): boolean => e.dataTransfer?.types.includes('Files') === true;
    const enter = (e: DragEvent): void => {
      depth += 1;
      if (accept && files(e)) setDragging(true);
    };
    const leave = (): void => {
      depth = Math.max(0, depth - 1);
      if (depth === 0) setDragging(false);
    };
    const over = (e: DragEvent): void => {
      if (!files(e)) return;
      e.preventDefault();
      if (e.dataTransfer !== null) e.dataTransfer.dropEffect = accept ? 'copy' : 'none';
    };
    const drop = (e: DragEvent): void => {
      depth = 0;
      if (!files(e)) return;
      e.preventDefault();
      setDragging(false);
      const file = e.dataTransfer?.files[0];
      if (accept && file !== undefined) take(file);
    };
    window.addEventListener('dragenter', enter);
    window.addEventListener('dragleave', leave);
    window.addEventListener('dragover', over);
    window.addEventListener('drop', drop);
    return () => {
      window.removeEventListener('dragenter', enter);
      window.removeEventListener('dragleave', leave);
      window.removeEventListener('dragover', over);
      window.removeEventListener('drop', drop);
    };
  }, [accept, take]);
  return dragging;
}
