import { describe, expect, it } from "vitest";
import { createDialogStack, isToastEcho, noteToastPress } from "./topLayer";

describe("open dialog stack", () => {
  it("names the dialog opened last as the top one", () => {
    const s = createDialogStack<string>();
    expect(s.top()).toBeNull();
    s.push("settings");
    s.push("confirm");
    expect(s.top()).toBe("confirm");
    s.remove("confirm");
    expect(s.top()).toBe("settings");
    s.remove("settings");
    expect(s.top()).toBeNull();
  });

  it("keeps the top one when a lower dialog closes first", () => {
    const s = createDialogStack<string>();
    s.push("a");
    s.push("b");
    s.remove("a");
    expect(s.top()).toBe("b");
    s.remove("b");
    expect(s.top()).toBeNull();
  });

  it("moves a re-opened dialog to the top without listing it twice", () => {
    const s = createDialogStack<string>();
    s.push("a");
    s.push("b");
    s.push("a");
    expect(s.top()).toBe("a");
    s.remove("a");
    expect(s.top()).toBe("b");
  });
});

describe("backdrop press after a toast press", () => {
  it("is ignored for the length of a double click only", () => {
    expect(isToastEcho(1000)).toBe(false);
    noteToastPress(1000);
    expect(isToastEcho(1200)).toBe(true);
    expect(isToastEcho(1600)).toBe(false);
  });
});
