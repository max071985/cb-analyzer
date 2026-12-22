import { describe, expect, it } from "vitest";
import { classifyStreamError } from "./cameraChoice";

const err = (name: string) => ({ name });

describe("a video camera that cannot start", () => {
  it("is reported missing when it was chosen, instead of being replaced by the default", () => {
    expect(classifyStreamError(err("OverconstrainedError"), "flir-id")).toBe("missing");
    expect(classifyStreamError(err("NotFoundError"), "flir-id")).toBe("missing");
  });
  it("is just not there when nothing was chosen", () => {
    expect(classifyStreamError(err("NotFoundError"), "")).toBe("none");
    expect(classifyStreamError(err("NotReadableError"), "flir-id")).toBe("busy");
  });
});
