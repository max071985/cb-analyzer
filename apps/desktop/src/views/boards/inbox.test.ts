import { describe, expect, it } from "vitest";
import type { BoardSide } from "../../types";
import { ReferenceInbox, type Arrival, type Offers } from "./inbox";

function setup(withReference: BoardSide[] = []) {
  const refs = new Set<BoardSide>(withReference);
  const uploaded: string[] = [];
  const unused: string[] = [];
  let offers: Offers = {};
  let busy = false;
  const finish: (() => void)[] = [];
  const inbox = new ReferenceInbox({
    hasReference: (s) => refs.has(s),
    busy: () => busy,
    upload: (a) =>
      new Promise((done) => {
        uploaded.push(`${a.fileName}>${a.side}`);
        finish.push(() => {
          refs.add(a.side);
          done();
        });
      }),
    unused: (a) => unused.push(a.path),
    changed: (o) => (offers = o),
  });
  const tick = () => new Promise((r) => setTimeout(r, 0));
  return {
    inbox,
    uploaded,
    unused,
    offers: () => offers,
    setBusy: (b: boolean) => (busy = b),
    done: async () => {
      finish.shift()!();
      await tick();
    },
  };
}
const arrival = (fileName: string, side: BoardSide = "front", chosen = false): Arrival => ({
  fileName,
  path: `C:/${fileName}`,
  side,
  chosen,
});

describe("captures reaching the board editor", () => {
  it("does not replace a reference without asking", async () => {
    const t = setup(["front"]);
    t.inbox.arrive(arrival("a.jpg"));
    expect(t.uploaded).toEqual([]);
    expect(t.offers().front).toMatchObject({ fileName: "a.jpg", more: 0 });
    t.inbox.keep("front");
    expect(t.offers()).toEqual({});
    expect(t.uploaded).toEqual([]);
  });

  it("uses the first capture for an empty side and offers the latest of the rest", async () => {
    const t = setup();
    t.inbox.arrive(arrival("a.jpg"));
    t.inbox.arrive(arrival("b.jpg"));
    t.inbox.arrive(arrival("c.jpg"));
    await t.done();
    expect(t.uploaded).toEqual(["a.jpg>front"]);
    expect(t.offers().front).toMatchObject({ fileName: "c.jpg", more: 1 });
  });

  it("replaces when asked to, and takes a chosen file without asking", async () => {
    const t = setup(["front", "back"]);
    t.inbox.arrive(arrival("a.jpg"));
    t.inbox.replace("front");
    await t.done();
    t.inbox.arrive(arrival("b.jpg", "back", true));
    expect(t.uploaded).toEqual(["a.jpg>front", "b.jpg>back"]);
    expect(t.offers()).toEqual({});
  });

  it("asks about a referenced side at once, even while the editor is busy", () => {
    const t = setup(["front"]);
    t.setBusy(true);
    t.inbox.arrive(arrival("a.jpg"));
    expect(t.offers().front).toMatchObject({ fileName: "a.jpg" });
  });

  it("holds a file that arrives while the editor is busy", async () => {
    const t = setup();
    t.setBusy(true);
    t.inbox.arrive(arrival("a.jpg", "back"));
    expect(t.uploaded).toEqual([]);
    t.setBusy(false);
    void t.inbox.pump();
    expect(t.uploaded).toEqual(["a.jpg>back"]);
  });

  it("names every file it did not use when the editor closes, and uploads none afterwards", () => {
    const t = setup(["front"]);
    t.setBusy(true);
    t.inbox.arrive(arrival("asked.jpg"));
    t.inbox.arrive(arrival("waiting.jpg", "back"));
    t.inbox.close();
    t.setBusy(false);
    t.inbox.arrive(arrival("late.jpg", "back", true));
    expect(t.unused).toEqual(["C:/asked.jpg", "C:/waiting.jpg", "C:/late.jpg"]);
    expect(t.uploaded).toEqual([]);
  });
});
