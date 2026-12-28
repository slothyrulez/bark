// bark's part in a window of OpenCode. It tells bark's part in the service which session the window shows and which it has as
// tabs, and nothing else about them: OpenCode itself does not say when a window has closed. When bark does not start, it
// tells the user so. `bark setup opencode --write` wrote this file, and `bark setup opencode --remove` takes it out again.
import { randomUUID } from "node:crypto";

// In milliseconds. How often it looks what has changed.
const LOOK = 1_000;
// How often it says that, also when nothing has.
const SAY = 5_000;

// The same words are in `server.js`.
const OBJECT = { type: "object" };
const WINDOWS = { id: "bark", methods: { shows: { input: OBJECT, output: OBJECT } }, events: {} };

export default {
  id: "bark-window",
  setup(context) {
    const window = randomUUID();
    let last, told;
    let at = 0;
    let isAsking = false;

    // To the copy of its own folder: without a folder OpenCode would load the one of the home folder for it.
    const say = (it) => {
      const location = { directory: context.location.directory };
      return context.client.rpc(WINDOWS).shows({ window, ...it }, { location });
    };

    const look = async () => {
      if (isAsking) return;
      isAsking = true;
      try {
        const { router, tabs, toast } = context.ui;
        const on = router.current()?.sessionID ?? null;
        const has = tabs.enabled() ? tabs.list().map(({ sessionID }) => sessionID) : [];
        const now = JSON.stringify([on, has]);
        if (now === last && Date.now() - at < SAY) return;
        const why = (await say({ on, tabs: has }))?.why;
        last = now;
        at = Date.now();
        if (why && why !== told) toast.show({ title: "bark", message: why, variant: "warning" });
        told = why;
      } catch {
        // bark's part in the service is not there yet, or any more.
      } finally {
        isAsking = false;
      }
    };

    const timer = setInterval(look, LOOK);
    look();
    return () => {
      clearInterval(timer);
      say({ on: null, tabs: [] }).catch(() => {});
    };
  },
};
