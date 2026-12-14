// Error reports from the UI to Sentry (D39), off unless the user turns
// them on. The DSN is built in from `ENCORE_SENTRY_FRONTEND_DSN` (see
// vite.config.js); without one nothing here loads. The SDK is loaded and
// started the first time reports are on; after that the setting is read on
// every event, so turning it off stops them at once, without a restart.
// Errors only: no tracing, no Session Replay, no logs, and no breadcrumbs
// of clicks, console lines or requests (they can name songs).

import { os } from "./platform";
import { gate } from "./reportScrub";

declare const __ENCORE_SENTRY_DSN__: string;
declare const __ENCORE_VERSION__: string;

const DSN = typeof __ENCORE_SENTRY_DSN__ === "string" ? __ENCORE_SENTRY_DSN__.trim() : "";
const VERSION = typeof __ENCORE_VERSION__ === "string" ? __ENCORE_VERSION__ : "0.0.0";

/** This build can send the UI's errors. */
export const uiReportsAvailable = DSN !== "";

let on = false;
let started: Promise<void> | null = null;

/** Follow the setting: start on the first "on", stop sending on "off". */
export function setUiReports(want: boolean) {
  on = want && uiReportsAvailable;
  if (!on || started) return;
  started = import("@sentry/svelte").then((Sentry) => {
    Sentry.init({
      dsn: DSN,
      release: `encore@${VERSION}`,
      environment: import.meta.env.DEV ? "development" : "production",
      // Sentry's `sendDefaultPii: false`, item by item: no user, cookies,
      // headers, query strings, bodies or local variables.
      dataCollection: { userInfo: false, cookies: false, httpHeaders: false, urlQueryParams: false, httpBodies: [], stackFrameVariables: false },
      maxBreadcrumbs: 40,
      // The system, since no browser headers are sent.
      initialScope: { tags: { "os.name": os } },
      // No console lines, clicks, requests or navigation as breadcrumbs,
      // no sessions, and not the locale or time zone.
      integrations: (defaults) => [
        ...defaults.filter((i) => !["Breadcrumbs", "Console", "BrowserSession", "CultureContext"].includes(i.name)),
        Sentry.breadcrumbsIntegration({ dom: false, fetch: false, xhr: false, history: false, sentry: false }),
      ],
      ...gate(() => on),
    });
    Sentry.setUser(null);
  });
}
