/** Build metadata (`+...`) does not make a version newer or older. */
const precedence = (v: string) => v.split("+")[0];

/**
 * For an "up to date" result, which only says that the latest release is not newer than the
 * installed build: if the two differ, the installed one is ahead of it.
 */
export function isAheadOfRelease(current: string, latest: string | null): boolean {
  return latest !== null && precedence(current) !== precedence(latest);
}
