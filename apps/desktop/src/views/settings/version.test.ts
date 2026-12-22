import { describe, expect, it } from "vitest";
import { isAheadOfRelease } from "./version";

describe("installed build against the latest release", () => {
  it("is ahead when an up-to-date check reports another version", () => {
    expect(isAheadOfRelease("0.4.0", "0.3.1")).toBe(true);
    expect(isAheadOfRelease("0.3.1", "0.3.1-rc.1")).toBe(true);
  });

  it("is not ahead of the same version or another build of it", () => {
    expect(isAheadOfRelease("0.3.1", "0.3.1")).toBe(false);
    expect(isAheadOfRelease("0.3.1", "0.3.1+build.5")).toBe(false);
    expect(isAheadOfRelease("0.3.1+local", "0.3.1")).toBe(false);
    expect(isAheadOfRelease("0.3.1", null)).toBe(false);
  });
});
