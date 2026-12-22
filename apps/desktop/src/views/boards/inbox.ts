import type { UvcScale } from "../../captureMethods";
import type { BoardSide } from "../../types";

/** A capture for this board's reference. Board and side are fixed when it arrives. */
export interface Arrival {
  path: string;
  fileName: string;
  side: BoardSide;
  /** The user picked or captured it here; anything else never replaces a reference unasked. */
  chosen: boolean;
  scale?: UvcScale;
}

/** "Replace the reference with this file?" `more`: how many came for the side before it. */
export interface Offer extends Arrival {
  more: number;
}

export type Offers = Partial<Record<BoardSide, Offer>>;

export interface InboxDeps {
  hasReference(side: BoardSide): boolean;
  /** The editor is saving. */
  busy(): boolean;
  upload(a: Arrival): Promise<void>;
  /** The editor closed before the file was used. */
  unused(a: Arrival): void;
  changed(offers: Offers): void;
}

/** Takes the captures that reach the board editor, one upload at a time, dropping none silently. */
export class ReferenceInbox {
  private queue: Arrival[] = [];
  private offers: Offers = {};
  private uploading = false;
  private closed = false;

  constructor(private deps: InboxDeps) {}

  open() {
    this.closed = false;
  }

  close() {
    this.closed = true;
    const left = [...Object.values(this.offers), ...this.queue];
    this.queue = [];
    this.offers = {};
    left.forEach((a) => this.deps.unused(a));
  }

  arrive(a: Arrival) {
    if (this.closed) return this.deps.unused(a);
    // Asking does not have to wait for whatever the editor is doing.
    if (!a.chosen && this.deps.hasReference(a.side)) return this.offer(a);
    this.queue.push(a);
    void this.pump();
  }

  /** Call when the editor stops being busy. */
  async pump(): Promise<void> {
    if (this.closed || this.uploading || this.deps.busy()) return;
    const next = this.queue.shift();
    if (!next) return;
    // An earlier file in the queue may have filled the side.
    if (!next.chosen && this.deps.hasReference(next.side)) {
      this.offer(next);
      return this.pump();
    }
    this.uploading = true;
    try {
      await this.deps.upload(next);
    } finally {
      this.uploading = false;
    }
    return this.pump();
  }

  replace(side: BoardSide) {
    const offered = this.offers[side];
    if (!offered) return;
    this.keep(side);
    this.arrive({ ...offered, chosen: true });
  }

  keep(side: BoardSide) {
    const { [side]: _, ...rest } = this.offers;
    this.offers = rest;
    this.deps.changed(rest);
  }

  private offer(a: Arrival) {
    const before = this.offers[a.side];
    this.offers = { ...this.offers, [a.side]: { ...a, more: before ? before.more + 1 : 0 } };
    this.deps.changed(this.offers);
  }
}
