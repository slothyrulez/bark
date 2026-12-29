// bark's part in OpenCode's service. It gives OpenCode the tools of bark, and each session a process of bark's own, which has
// the mailbox. While a window shows a session that is idle, that process waits for mail, and a turn starts when some comes.
// `bark-opencode setup --write --no-wake` turns that off. `bark setup opencode --write` wrote this file, and
// `bark setup opencode --remove` takes it out again.
//
// OpenCode loads a copy of it for each folder, all in one process, and waits until `setup` is done. So that waits for nothing.
import { execFile, spawn } from "node:child_process";
import { existsSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

const BARK = "/the/path/of/bark";

// In milliseconds. How often it looks what has changed.
const LOOK = 1_000;
// A window says every 5 seconds what it shows. One that has not for so long is gone.
const GONE = 15_000;
// How long a session that no window has keeps its process after its last turn.
const KEPT = 600_000;
// Before it tries again what failed, so that nothing that is wrong becomes a loop.
const PAUSE = 60_000;
// How long bark may take to say which tools it has.
const LIST = 10_000;
// How long a call waits for the last process of its session. That takes up to 15 seconds to end, unless it hangs.
const LEFT = 20_000;
// How long a prompt of the user waits for what bark has to say before it.
const PROMPT = 1_000;

// Offered to the model by themselves. It finds the others with OpenCode's `execute`.
const DIRECT = ["send", "inbox", "ack"];
// They hold the id of a session and none of its texts.
const BEGINS = "session.execution.started";
const SETTLES = ["session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"];
const LEAVES = ["session.deleted", "session.archived", "session.moved"];

// Of the lines between this file and `bark-opencode`. It is the first word of both, and with another one neither does anything.
const VERSION = 1;

const NO_TOOLS = "bark does not start, so its tools are missing. `bark report` in a terminal says more.";
const NOT_DONE = "bark does not start. Nothing was done. Ask your user to run `bark report`.";
const OTHER_BARK =
  "This part of bark in OpenCode belongs to another version of bark. Nothing was done. " +
  "`bark setup opencode --write` in a terminal puts that right.";
const NOT_CERTAIN = "bark has ended. It is not certain whether this was done.";
const CANCELLED = "The call was cancelled. It is not certain whether this was done.";
// After these, a tool may have a sentence of its own.
const UNSURE = [NOT_CERTAIN, CANCELLED];
const NOT_BEGUN = "The call was cancelled. Nothing was done.";
const STAYS =
  "What bark ran for this session before does not end. Nothing was done. Try it again in a minute. " +
  "If it stays so, ask your user to run `bark report`.";

// The same words are in `tui.js`.
const OBJECT = { type: "object" };
const WINDOWS = { id: "bark", methods: { shows: { input: OBJECT, output: OBJECT } }, events: {} };

// What each copy has to know of the others, also of those that a reload has ended.
const { windows, leaving } = (globalThis[Symbol.for("bark.opencode.1")] ??= {
  // What the windows have said last. Each copy hears only some of them.
  windows: new Map(),
  // The sessions whose process is ending. With another one beside it, the session would get another mailbox.
  leaving: new Map(),
});

const isText = (it) => typeof it === "string";
// It goes to a program, and names a mailbox there.
const isPlain = (id) => isText(id) && /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/.test(id);
const parsed = (line) => {
  try {
    return JSON.parse(line);
  } catch {
    return undefined;
  }
};
// As OpenCode matches the names in its rules.
const matches = (pattern, name) => {
  const its = pattern.replace(/[^A-Za-z0-9_]/g, (it) => ({ "*": ".*", "?": "." })[it] ?? `\\${it}`);
  return new RegExp(`^${its}$`).test(name);
};
const pause = (time) => new Promise((ready) => setTimeout(ready, time));

// Next to bark, or next to the real file when bark is a link.
const program = () => {
  const beside = (bark) => join(dirname(bark), "bark-opencode");
  return existsSync(beside(BARK)) ? beside(BARK) : beside(realpathSync(BARK));
};

const hears = (it) => {
  if (!isText(it?.window)) return;
  const tabs = Array.isArray(it.tabs) ? it.tabs.filter(isText) : [];
  windows.set(it.window, { on: isText(it.on) ? it.on : undefined, tabs, at: Date.now() });
};

const open = () => {
  for (const [window, { at }] of windows) if (Date.now() - at > GONE) windows.delete(window);
  return [...windows.values()];
};

// A service that was killed leaves a turn without an end. None is older than the service.
const isBusy = ({ time }) => time.busy > (time.idle ?? 0) && time.busy > Date.now() - process.uptime() * 1_000;

export default {
  id: "bark",
  setup(ctx) {
    const over = new AbortController();
    // By the id of the session that the user started. Those of its subagents lead to it.
    const sessions = new Map();
    const roots = new Map();
    let why;

    const rootOf = async (id) => {
      if (roots.has(id)) return roots.get(id);
      let its = await ctx.session.get({ sessionID: id });
      while (its.parentID) its = await ctx.session.get({ sessionID: its.parentID });
      const root = { id: its.id, isHere: its.location.directory === ctx.location.directory };
      roots.set(id, root);
      return root;
    };

    // Half of a character, which a text of JavaScript may hold, would make a line that bark cannot read.
    const whole = (_, it) => (isText(it) ? it.toWellFormed() : it);
    const write = (its, line) => its.child?.stdin.write(`${JSON.stringify(line, whole)}\n`);

    const fail = (its, words) => {
      for (const { failed } of its.calls.values()) failed(new Error(words));
      its.calls.clear();
    };

    const end = (its) => {
      sessions.delete(its.id);
      const { id, child } = its;
      if (child) {
        const left = new Promise((ready) => child.once("close", ready)).then(() => leaving.delete(id));
        leaving.set(id, left);
        child.stdin.end();
      }
      its.child = undefined;
      fail(its, NOT_CERTAIN);
    };

    // The session gets a turn with what bark says. Only what bark hears to be told counts as that.
    const tell = async (its, mail, line) => {
      // The mail has crossed with the word to stop. Without an answer the next wait gets it again.
      if (!its.waits) return;
      its.waits = false;
      its.told = Date.now();
      // The process may be another one by the time OpenCode answers, and that knows nothing of this line.
      const { child } = its;
      its.tells = child;
      const answer = { told: mail };
      try {
        await ctx.session.synthetic({ sessionID: its.id, text: line, description: "bark: mail", delivery: "queue" });
      } catch {
        answer.failed = true;
      }
      if (child === its.child) write(its, answer);
      if (its.tells === child) its.tells = undefined;
    };

    const differs = (its) => {
      why = OTHER_BARK;
      its.child.stdin.end();
      its.child = undefined;
      fail(its, OTHER_BARK);
    };

    const reads = (its, said) => {
      if (said?.mail && isText(said.line)) return void tell(its, said.mail, said.line);
      if (said?.off) return void (its.isOff = true);
      const call = its.calls.get(said?.answer);
      its.calls.delete(said?.answer);
      if (said?.failed) call?.failed(new Error(said.text));
      else call?.done(said);
    };

    const start = (its, hasWindow) => {
      const env = { ...process.env, BARK_CONVERSATION: its.id };
      // With it the session has its mailbox at once, and not with the first call.
      if (hasWindow) env.BARK_WINDOW = "true";
      else delete env.BARK_WINDOW;
      Object.assign(its, { waits: false, isOff: false, started: Date.now() });
      let own;
      const gone = (words) => {
        if (own !== its.child) return;
        its.child = undefined;
        fail(its, words);
      };
      try {
        own = spawn(program(), ["--bark", BARK, "session"], { cwd: ctx.location.directory, env, stdio: ["pipe", "pipe", "ignore"] });
      } catch {
        return gone(NOT_DONE);
      }
      its.child = own;
      let isFirst = true;
      createInterface({ input: own.stdout }).on("line", (line) => {
        if (own !== its.child) return;
        const said = parsed(line);
        if (isFirst && said?.version !== VERSION) return differs(its);
        isFirst = false;
        reads(its, said);
      });
      // It may be gone when a word comes.
      own.stdin.on("error", () => {});
      own.on("error", () => gone(NOT_DONE)).on("close", () => gone(NOT_CERTAIN));
      // Others hear at once that nothing wakes a session without a window, until one waits for its mail.
      write(its, { version: VERSION, wakes: hasWindow });
    };

    const session = async (id) => {
      const known = sessions.get(id);
      if (known) return known;
      const now = await ctx.session.get({ sessionID: id });
      // Another call may have been faster.
      if (!sessions.has(id)) {
        sessions.set(id, { id, calls: new Map(), unsaid: [], last: 0, isBusy: isBusy(now), used: Date.now(), told: 0 });
      }
      return sessions.get(id);
    };

    const call = async (tool, input, { sessionID, agent, messageID, id, signal }) => {
      // OpenCode asks by itself only for a tool of an MCP server. The name is the one that the tool has there, so that a rule
      // of the user holds for both.
      await ctx.permission.assert({
        sessionID,
        agent,
        source: { type: "tool", messageID, id },
        action: `bark_${tool}`,
        resources: ["*"],
        save: ["*"],
        metadata: { input },
      });
      const root = await rootOf(sessionID);
      if (!isPlain(root.id)) throw new Error("bark cannot use the id of this session. Nothing was done.");
      const since = Date.now();
      let its;
      for (;;) {
        its = await session(root.id);
        if (over.signal.aborted || signal?.aborted) throw new Error(NOT_BEGUN);
        if (!leaving.has(root.id)) break;
        // Never another one beside it.
        if (Date.now() - since > LEFT) throw new Error(STAYS);
        await Promise.race([leaving.get(root.id), pause(LOOK)]);
      }
      its.used = Date.now();
      return new Promise((done, failed) => {
        const number = ++its.last;
        const answered = ({ text }) => {
          // A name that was kept is not its name any more. Nor is one that is still on its way, which goes to the old list.
          if (tool === "rename") its.unsaid = [];
          done({ content: text });
        };
        its.calls.set(number, { done: answered, failed });
        if (!its.child) start(its, open().some(({ on }) => roots.get(on)?.id === its.id));
        write(its, { call: number, tool, input });
        signal?.addEventListener("abort", () => {
          if (!its.calls.delete(number)) return;
          write(its, { cancel: number });
          failed(new Error(CANCELLED));
        });
      });
    };

    // Which sessions are woken: only those that a window shows. A turn costs, and nobody sees one in a session without a window.
    const isWoken = (its, shown) => shown.has(its.id);

    // A turn is of no use to an agent that may not read its mail. The last rule that matches is the one that holds.
    const mayRead = async (its) => {
      const { agent = "build" } = await ctx.session.get({ sessionID: its.id });
      const { data } = await ctx.agent.get({ agentID: agent });
      const rule = data.permissions.findLast((it) => it.resource === "*" && matches(it.action, "bark_inbox"));
      return rule?.effect !== "deny";
    };

    // What bark has to say stands before the prompt, and starts no turn. A subagent hears nothing: only sessions that the user started
    // are here. Without a process the session has no mailbox, and none is started for this. What could not be said in time and is said only
    // once is kept for the next prompt. The rest is asked anew then: the agent may have dealt with it.
    const saysUnread = async (id, prompt) => {
      const its = sessions.get(id);
      if (!its || !(await mayRead(its).catch(() => true)) || !its.child || prompt.isGone) return;
      const { unsaid } = its;
      const { text, once } = await new Promise((done, failed) => {
        const number = ++its.last;
        its.calls.set(number, { done, failed });
        write(its, { prompt: number });
      });
      const keep = (lines) => unsaid.push(...lines.filter(isText));
      // Too late: a session at work would make a request to its model only for that line.
      if (prompt.isGone) return void keep([once]);
      // Taken out before OpenCode has them: it may be slow, and another prompt may come meanwhile.
      const kept = unsaid.splice(0);
      const lines = [...kept, text].filter(isText);
      if (!lines.length) return;
      try {
        await ctx.session.synthetic({ sessionID: id, text: lines.join("\n"), description: "bark: mail", resume: false });
      } catch {
        keep([...kept, once]);
      }
    };

    // OpenCode sends the prompt when this ends, and never when it throws.
    const beforePrompt = async ({ sessionID, delivery }) => {
      // OpenCode takes a queued one in alone. The line would be a request to the model of its own, before that.
      if (delivery === "queue") return;
      const prompt = { isGone: false };
      await Promise.race([saysUnread(sessionID, prompt).catch(() => {}), pause(PROMPT)]);
      prompt.isGone = true;
    };

    const look = async () => {
      const all = open();
      const here = async (ids) => {
        const found = new Set();
        for (const id of ids) {
          const root = await rootOf(id).catch(() => undefined);
          if (root?.isHere && isPlain(root.id)) found.add(root.id);
        }
        return found;
      };
      const shown = await here(new Set(all.flatMap(({ on }) => on ?? [])));
      // A window keeps the tabs of windows that are closed. So an old one starts nothing.
      const tabs = new Set(all.flatMap((it) => it.tabs));
      for (const id of shown) await session(id).catch(() => {});
      if (over.signal.aborted) return;
      for (const its of sessions.values()) {
        if (its.isBusy || its.calls.size || shown.has(its.id) || tabs.has(its.id)) its.used = Date.now();
        if (Date.now() - its.used > KEPT) {
          end(its);
          continue;
        }
        if (!its.child && !leaving.has(its.id) && shown.has(its.id) && Date.now() - (its.started ?? 0) > PAUSE) start(its, true);
        const waits = isWoken(its, shown) && !its.isBusy && !its.isOff && Date.now() - its.told > PAUSE;
        // Not before it has heard of its last line, also when that turn is over: it would say the same mail again.
        if (!its.child || its.tells === its.child || waits === its.waits) continue;
        if (waits && !(await mayRead(its).catch(() => true))) continue;
        // A turn may have begun meanwhile, or the process ended.
        if (waits && (its.isBusy || !its.child)) continue;
        its.waits = waits;
        write(its, { wait: waits });
      }
    };

    const looks = async () => {
      while (!over.signal.aborted) {
        await look().catch(() => {});
        await pause(LOOK);
      }
    };

    const happens = ({ type, data }) => {
      const id = data?.sessionID;
      // Also those of its subagents, which lead to it.
      if (LEAVES.includes(type)) roots.clear();
      const its = sessions.get(id);
      if (!its) return;
      if (LEAVES.includes(type)) return end(its);
      its.isBusy = type === BEGINS;
      its.used = Date.now();
      // The turn that bark started has come.
      its.told = 0;
      // Its user may have turned waking on meanwhile.
      if (!its.isBusy) its.isOff = false;
      if (its.isBusy && its.waits) {
        its.waits = false;
        write(its, { wait: false, turn: true });
      }
    };

    // What happened while nobody listened. The pause lets the events begin first.
    const catchesUp = async () => {
      await pause(0);
      for (const its of sessions.values()) {
        const now = await ctx.session.get({ sessionID: its.id }).catch(() => undefined);
        if (now) its.isBusy = isBusy(now);
      }
    };

    // OpenCode ends the events for one who is too slow.
    const listens = async () => {
      while (!over.signal.aborted) {
        try {
          const types = [BEGINS, ...SETTLES, ...LEAVES];
          const events = ctx.event.subscribe({ types, signal: over.signal });
          catchesUp();
          for await (const event of events) happens(event);
        } catch {
          // It listens again.
        }
        await pause(LOOK);
      }
    };

    const list = () =>
      new Promise((done, failed) => {
        const limits = { cwd: "/", timeout: LIST, killSignal: "SIGKILL", maxBuffer: 1024 * 1024 };
        execFile(program(), ["--bark", BARK, "tools"], limits, (error, text) => (error ? failed(error) : done(parsed(text))));
      });

    const offers = async () => {
      while (!over.signal.aborted) {
        try {
          const { version, instructions, tools } = await list();
          if (over.signal.aborted) return;
          if (version !== VERSION) throw new Error(OTHER_BARK);
          await ctx.tool.transform((editor) => {
            editor.namespace({ name: "bark", description: instructions });
            for (const { name, description, input, if_unsure } of tools) {
              const options = { namespace: "bark", codemode: !DIRECT.includes(name) };
              const execute = (given, context) =>
                call(name, given, context).catch((error) => {
                  const isUnsure = if_unsure && UNSURE.includes(error.message);
                  throw isUnsure ? new Error(`${error.message} ${if_unsure}`) : error;
                });
              editor.add({ name, description, input, options, execute });
            }
          });
          why = undefined;
          return;
        } catch (error) {
          why = error.message === OTHER_BARK ? OTHER_BARK : NO_TOOLS;
        }
        await pause(PAUSE);
      }
    };

    const answers = async () => {
      const shows = async (it) => {
        hears(it);
        return why ? { why } : {};
      };
      await ctx.rpc.register(WINDOWS, { shows });
    };

    listens();
    looks();
    offers();
    answers().catch(() => {});
    // An OpenCode that has no such hook has all the rest.
    (async () => ctx.session.hook("prompt", beforePrompt))().catch(() => {});
    return () => {
      over.abort();
      for (const its of [...sessions.values()]) end(its);
    };
  },
};
