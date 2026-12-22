/**
 * The open modal dialogs in the order they were opened, which is their order in the top layer.
 * `showModal()` makes everything outside the dialog inert, so whatever has to stay usable
 * (the toasts) must live inside the last one.
 */
export function createDialogStack<T>() {
  const open: T[] = [];
  const remove = (d: T) => {
    const i = open.indexOf(d);
    if (i >= 0) open.splice(i, 1);
  };
  return {
    remove,
    push(d: T) {
      remove(d);
      open.push(d);
    },
    top(): T | null {
      return open.at(-1) ?? null;
    },
  };
}

export const dialogStack = createDialogStack<HTMLDialogElement>();

/** Long enough for the second click of a double click. */
const ECHO_MS = 500;
let toastPressedAt = -Infinity;

export function noteToastPress(now = performance.now()): void {
  toastPressedAt = now;
}

/**
 * A press on the backdrop right after one on a toast is most likely the second click of a double
 * click on a toast that has already gone, not a wish to close the dialog.
 */
export function isToastEcho(now = performance.now()): boolean {
  return now - toastPressedAt < ECHO_MS;
}
