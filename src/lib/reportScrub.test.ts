// @ts-nocheck: run with `bun test src/lib` (bun's own runner and types).
import { expect, test } from "bun:test";
import { gate, scrub, scrubEvent } from "./reportScrub";

const CANARY = "CANARYcanary0123456789";

test("a report keeps no secret, person or song", () => {
  const s =
    `Cookie: SAPISID=${CANARY}; __Secure-3PSID=${CANARY} SAPISIDHASH 1730000000_0123456789abcdef ` +
    `https://rr3---sn-abc.googlevideo.com/videoplayback?expire=1&sig=${CANARY} ` +
    `https://music.youtube.com/watch?v=4D7u5KF7SP8&list=PLgVLQgm4lkANkwLnIYZiwf6o2jKIc5Th3 ` +
    `art://localhost/abc?s=120 played dQwhyWfakeX /Users/someone/x C:\\Users\\someone\\x /home/someone/x`;
  const r = scrub(s);
  for (const gone of [CANARY, "0123456789abcdef", "4D7u5KF7SP8", "dQwhyWfakeX", "PLgVLQgm4lk", "someone", "expire=", "s=120"]) expect(r.includes(gone)).toBe(false);
  expect(r.includes("https://music.youtube.com/watch ")).toBe(true);
  expect(r.includes("art://localhost/abc ")).toBe(true);
  const plain = "Cannot read properties of undefined (reading 'title') in Collection.svelte";
  expect(scrub(plain)).toBe(plain);
});

test("an event loses its user, host and request headers; frames keep their place", () => {
  const e = scrubEvent({
    message: `failed for 4D7u5KF7SP8`,
    user: { ip_address: "{{auto}}" },
    server_name: "someones-mac",
    request: { url: "http://localhost:1420/?signedin&q=secret", headers: { "User-Agent": "x" } },
    breadcrumbs: [{ message: `/Users/someone/a ${CANARY}`, data: { url: "https://x.test/?token=1" } }],
    exception: { values: [{ value: `boom SID=${CANARY}`, stacktrace: { frames: [{ filename: "http://localhost:1420/src/lib/App.svelte?t=123", function: "run", lineno: 3 }] } }] },
  });
  const out = JSON.stringify(e);
  for (const gone of [CANARY, "4D7u5KF7SP8", "someone", "ip_address", "User-Agent", "secret", "token=", "?t=123"]) expect(out.includes(gone)).toBe(false);
  expect(e.request).toEqual({ url: "http://localhost:1420/" });
  expect(e.exception.values[0].stacktrace.frames[0]).toEqual({ filename: "http://localhost:1420/src/lib/App.svelte", function: "run", lineno: 3, abs_path: undefined, vars: undefined });
});

test("nothing is kept or sent while reports are off", () => {
  let on = false;
  const g = gate(() => on);
  expect(g.beforeSend({ message: "x" })).toBeNull();
  expect(g.beforeBreadcrumb({ message: "x" })).toBeNull();
  on = true;
  expect(g.beforeSend({ message: "played 4D7u5KF7SP8" })).toEqual({ message: "played <id>", request: undefined });
  expect(g.beforeBreadcrumb({ message: "ok" })?.message).toBe("ok");
  on = false;
  expect(g.beforeSend({ message: "x" })).toBeNull();
});
