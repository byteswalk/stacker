import { describe, expect, it } from "vitest";
import { pathsToMarks } from "./protection";

describe("pathsToMarks", () => {
  it("keeps the paths whose flag is set", () => {
    expect([...pathsToMarks(["a", "b", "c"], [true, false, true])]).toEqual(["a", "c"]);
  });
  it("treats a short answer as unprotected", () => {
    expect([...pathsToMarks(["a", "b"], [true])]).toEqual(["a"]);
  });
});
