import { expect, it } from "vitest";
import { setBackend } from "../ipc";
import { createFakeBackend } from "../test/fakeBackend";
import { allowPermission, hasAskedPermission } from "./permissions";

it("asks macOS once per kind, then opens the privacy pane", async () => {
  const backend = createFakeBackend();
  setBackend(backend);
  expect(hasAskedPermission("screen")).toBe(false);
  await allowPermission("screen");
  expect(hasAskedPermission("screen")).toBe(true);
  await allowPermission("screen");
  await allowPermission("microphone");
  expect(backend.calls.map((c) => [c.command, c.args])).toEqual([
    ["request_permission", { kind: "screen" }],
    ["open_privacy_pane", { kind: "screen" }],
    ["request_permission", { kind: "microphone" }],
  ]);
});

it("still counts as asked when the request fails", async () => {
  const backend = createFakeBackend();
  backend.on("request_permission", () => {
    throw new Error("denied");
  });
  setBackend(backend);
  await expect(allowPermission("accessibility")).resolves.toBeUndefined();
  expect(hasAskedPermission("accessibility")).toBe(true);
});
