// What an error report from the UI may say (D39), as Rust's
// `encore_core::redact::for_report` decides it: no secrets, no URL queries,
// no home folders, no song or list ids. Pure, so `bun test` runs it.

const HOME = /(?:\/Users\/|\/home\/|\b[A-Z]:(?:\\+|\/)Users(?:\\+|\/))[^/\\\s"'<>:]+/gi;

const RULES: [RegExp, string][] = [
  // Any URL keeps its scheme, host and path (`art://` keys included).
  [/\b((?:https?|wss?|art|tauri|asset|ipc):\/\/[^\s?#"'<>]+)[?#][^\s"'<>]*/gi, "$1"],
  // Authorization header values.
  [/(SAPISID(?:1P|3P)?HASH)\s+[0-9]+_[0-9a-f]+(?:_u)?/gi, "$1 <redacted>"],
  [/(authorization\s*[:=]\s*)(Bearer\s+)?[^\s,;]+/gi, "$1<redacted>"],
  // Google session cookies.
  [
    /\b((?:__Secure-[0-9A-Za-z-]+|__Host-[0-9A-Za-z-]+|SAPISID|APISID|HSID|SSID|SID|SIDCC|LOGIN_INFO|NID|AEC|SOCS|VISITOR_INFO1_LIVE|VISITOR_PRIVACY_METADATA|YSC|PREF)\s*=\s*)[^;\s,]+/gi,
    "$1<redacted>",
  ],
  [/("(?:poToken|visitorData|cookie|authorization|sapisid|accessToken|refreshToken)"\s*:\s*")[^"]*"/gi, '$1<redacted>"'],
  [/\bya29\.[0-9A-Za-z_-]+/g, "<redacted-oauth>"],
  [HOME, "~"],
];

/** A string as a report may say it. */
export function scrub(s: string): string {
  let out = s;
  for (const [re, rep] of RULES) out = out.replace(re, rep);
  // Ids: 11 or more letters, digits, `-` or `_` with a digit and a letter
  // in them, or 11 in mixed case (a video id may have no digit).
  return out.replace(/[A-Za-z0-9_-]{11,}/g, (t) => {
    const id = (/\d/.test(t) && /[A-Za-z]/.test(t)) || (t.length === 11 && /[A-Z]/.test(t) && /[a-z]/.test(t));
    return id ? "<id>" : t;
  });
}

/** Every string in a value, as a report may say it. */
export function scrubDeep<T>(v: T): T {
  if (typeof v === "string") return scrub(v) as T;
  if (Array.isArray(v)) return v.map(scrubDeep) as T;
  if (v && typeof v === "object") {
    const o: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) o[k] = scrubDeep(x);
    return o as T;
  }
  return v;
}

/** A frame's file: without its query (Vite's `?v=` and `?t=`) or home folder. */
function frameFile(f: string): string {
  return f.replace(/[?#].*$/, "").replace(HOME, "~");
}

type Loose = Record<string, any>; // eslint-disable-line @typescript-eslint/no-explicit-any

export function scrubBreadcrumb<B extends Loose>(b: B): B {
  return { ...b, message: typeof b.message === "string" ? scrub(b.message) : b.message, data: b.data ? scrubDeep(b.data) : b.data };
}

/** A Sentry event as a report keeps it: no user, host or request
 *  headers, every string scrubbed. Stack frames keep their file and
 *  function (how a frame is read), without a query or home folder. */
export function scrubEvent<E extends Loose>(e: E): E {
  const out: Loose = { ...e };
  delete out.user;
  delete out.server_name;
  out.request = e.request?.url ? { url: scrub(e.request.url) } : undefined;
  for (const k of ["message", "transaction", "culprit"]) if (typeof e[k] === "string") out[k] = scrub(e[k]);
  for (const k of ["tags", "extra", "contexts", "logentry"]) if (e[k]) out[k] = scrubDeep(e[k]);
  if (Array.isArray(e.breadcrumbs)) out.breadcrumbs = e.breadcrumbs.map(scrubBreadcrumb);
  if (e.exception?.values) {
    out.exception = {
      ...e.exception,
      values: e.exception.values.map((x: Loose) => ({
        ...x,
        value: typeof x.value === "string" ? scrub(x.value) : x.value,
        stacktrace: x.stacktrace?.frames
          ? { ...x.stacktrace, frames: x.stacktrace.frames.map((f: Loose) => ({ ...f, filename: f.filename && frameFile(f.filename), abs_path: f.abs_path && frameFile(f.abs_path), vars: undefined })) }
          : x.stacktrace,
      })),
    };
  }
  return out as E;
}

/** The consent gate (D39): while `on()` is false nothing is kept or sent;
 *  otherwise everything goes out scrubbed. Checked on every event, so the
 *  setting applies at once. */
export function gate(on: () => boolean) {
  return {
    beforeSend: <E extends Loose>(e: E): E | null => (on() ? scrubEvent(e) : null),
    beforeBreadcrumb: <B extends Loose>(b: B): B | null => (on() ? scrubBreadcrumb(b) : null),
  };
}
