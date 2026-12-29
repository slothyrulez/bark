// A stand-in for what OpenCode 2.6.7 gives a plugin, as far as bark's two files use it, and for the program `bark-opencode`.
import { equal } from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const SRC = new URL("../src/", import.meta.url);

// It writes down how it was started and each line that it got. Files beside its log say what it does.
const PROGRAM = `#!${process.execPath}
import { appendFileSync, existsSync, readFileSync, rmSync } from "node:fs";
import { createInterface } from "node:readline";
const LOG = "THE_LOG", args = process.argv.slice(2), has = (it) => existsSync(LOG + "." + it);
const log = (it) => appendFileSync(LOG, JSON.stringify({ pid: process.pid, ...it }) + "\\n");
const say = (it) => process.stdout.write(JSON.stringify(it) + "\\n");
const { BARK_CONVERSATION: id, BARK_WINDOW: window } = process.env;
log({ start: args, cwd: process.cwd(), ...(args[2] === "session" && { id, window }) });
const version = has("other") ? 2 : 1;
console.error("a complaint that nobody may see");
if (args[2] === "tools") {
  if (has("hangs")) setInterval(() => {}, 1000);
  else if (has("broken")) process.exit(1);
  else if (has("garbage")) console.log("no JSON");
  else say({ version, instructions: "The rule.", tools: ["send", "inbox", "ack", "who", "rename"].map((name) =>
    ({ name, description: "Does " + name, input: { type: "object", properties: {} },
      ...(name === "inbox" && { if_unsure: "List again." }) })) });
} else {
  if (has("dies")) process.exit(1);
  say({ version });
  let waits = false, mails = 0;
  const timer = setInterval(() => {
    if (!waits || !has("mail")) return;
    waits = false;
    say({ mail: ++mails, line: readFileSync(LOG + ".mail", "utf8") });
    rmSync(LOG + ".mail");
  }, 5);
  createInterface({ input: process.stdin }).on("line", (line) => {
    const got = JSON.parse(line);
    if (got.version) return log(got);
    if (version === 2) return;
    log({ got });
    if ("wait" in got) waits = got.wait && !has("off");
    if (got.wait && has("off")) say({ off: true });
    if (got.wait === false && has("late")) say({ mail: ++mails, line: "bark: too late" });
    if (got.prompt && has("dumb")) process.exit(1);
    if (got.prompt && !has("mute")) {
      const text = has("odd") ? { text: 7 } : has("unread") ? readFileSync(LOG + ".unread", "utf8") : undefined;
      const once = has("once") ? readFileSync(LOG + ".once", "utf8") : undefined;
      if (once) rmSync(LOG + ".once");
      setTimeout(() => (say({ answer: got.prompt, text, once }), log({ answered: got.prompt })), has("slow") ? 400 : 0);
    }
    if (got.tool === "who") say({ new: "a line of a later bark" });
    if (got.tool === "who") say({ answer: got.call, text: "you are " + id });
    if (got.tool === "inbox" && got.input.ends) process.exit(1);
    if (got.tool === "inbox" && got.input.size) say({ answer: got.call, text: "x".repeat(got.input.size) });
    if (got.tool === "ack") say({ answer: got.call, text: "no such message", failed: true });
    if (got.tool === "rename" && !got.input.name) process.exit(1);
    if (got.tool === "rename") say({ answer: got.call, text: "you are?", failed: got.input.name === "taken" });
  }).on("close", () => {
    clearInterval(timer);
    const ends = () => (has("stays") ? setTimeout(ends, 5) : log({ end: true }));
    setTimeout(ends, has("lingers") ? 300 : 0);
  });
}
`;

export const pause = (time) => new Promise((ready) => setTimeout(ready, time));

export const until = async (what, ok) => {
  const begun = Date.now();
  for (;;) {
    const its = await ok();
    if (its) return its;
    if (Date.now() - begun > 10_000) throw new Error(`never: ${what}`);
    await pause(5);
  }
};

// OpenCode may be started from a session of another agent, which has it.
process.env.BARK_WINDOW = "true";

const TIMES = { LOOK: 15, GONE: 200, KEPT: 400, PAUSE: 300, LIST: 400, LEFT: 5_000, SAY: 60, PROMPT: 5_000 };

const KINDS = {
  wait: (it) => it.wait === true,
  stop: (it) => it.wait === false,
  taken: (it) => it.told && !it.failed,
  refused: (it) => it.told && it.failed,
  prompt: (it) => it.prompt,
};

/** Windows and sessions stay as long as the test. */
export const OPEN = { GONE: 60_000, KEPT: 60_000 };

/** `ses_a` in a window, with its process. */
export const shown = async (opencode, more) => {
  opencode.session("ses_a", "web", more);
  const web = await opencode.serve();
  await web.ready();
  await web.shows("w1", "ses_a", ["ses_a"]);
  await until("started", () => opencode.started().length);
  return web;
};

let number = 0;

/** One OpenCode, with bark's files in it. */
export class OpenCode {
  sessions = {};
  asked = [];
  told = [];
  toasts = [];
  refuses = false;
  rules = [];
  rulesCome = Promise.resolve();
  breaks = false;
  /** One whose plugins have no hook for a prompt. */
  isOld = false;
  takes = Promise.resolve();
  /** What a question for a session waits for, by its id. */
  finds = () => {};
  streams = new Set();
  copies = [];
  /** The ends of its windows. One that stays open would keep a test that failed from ending. */
  windows = [];

  constructor(times = {}) {
    // The names of folders are compared, and on a Mac the one for temporary files is a link.
    this.home = realpathSync(mkdtempSync(join(tmpdir(), "bark opencode ")));
    this.log = join(this.home, "log");
    this.times = { ...TIMES, ...times };
    mkdirSync(join(this.home, "bin"));
    this.program = join(this.home, "bin", "bark-opencode");
    writeFileSync(join(this.home, "bin", "package.json"), '{"type":"module"}');
    writeFileSync(this.program, PROGRAM.replace("THE_LOG", this.log));
    chmodSync(this.program, 0o755);
    delete globalThis[Symbol.for("bark.opencode.1")];
  }

  /** The file as OpenCode loads it: a copy of its own for each folder, with short times. */
  async load(name) {
    let text = readFileSync(new URL(name, SRC), "utf8");
    text = text.replace('"/the/path/of/bark"', JSON.stringify(join(this.home, "bin", "bark")));
    text = text.replace(/^const ([A-Z]+) = [\d_]+;$/gm, (line, its) => {
      if (its === "VERSION") return line;
      if (!(its in this.times)) throw new Error(`no time for ${its}`);
      return `const ${its} = ${this.times[its]};`;
    });
    const file = join(this.home, `${++number}.mjs`);
    writeFileSync(file, text);
    return (await import(pathToFileURL(file))).default;
  }

  is(name) {
    writeFileSync(`${this.log}.${name}`, "");
  }
  isNot(name) {
    rmSync(`${this.log}.${name}`);
  }
  mail(line) {
    writeFileSync(`${this.log}.mail`, line);
  }
  /** What bark says at each prompt from now on. */
  unread(line) {
    writeFileSync(`${this.log}.unread`, line);
  }
  /** The same, and what of it bark says only at the next prompt. */
  once(line, once) {
    this.unread(line);
    writeFileSync(`${this.log}.once`, once);
  }
  noUnread() {
    rmSync(`${this.log}.unread`);
  }

  lines() {
    if (!existsSync(this.log)) return [];
    return readFileSync(this.log, "utf8").split("\n").slice(0, -1).map((line) => JSON.parse(line));
  }
  /** The sessions that a process was started for, in this order. */
  started() {
    return this.lines().filter((it) => it.start?.[2] === "session").map((it) => it.id);
  }
  /** What the processes heard: all of it, or only the lines of one kind. */
  got(kind) {
    return this.lines().flatMap((it) => it.got ?? []).filter((it) => !kind || KINDS[kind](it));
  }
  ended() {
    return this.lines().filter((it) => it.end).length;
  }

  folder(name) {
    const folder = join(this.home, name);
    mkdirSync(folder, { recursive: true });
    return folder;
  }

  session(id, folder = "web", more = {}) {
    this.sessions[id] = { id, location: { directory: this.folder(folder) }, time: { created: 1, updated: 1 }, ...more };
  }

  emit(type, sessionID) {
    for (const stream of this.streams) if (stream.types.includes(type)) stream.put({ type, data: { sessionID } });
  }
  begins(id) {
    this.sessions[id].time.busy = Date.now();
    this.emit("session.execution.started", id);
  }
  settles(id, how = "succeeded") {
    this.sessions[id].time.idle = Date.now() + 1;
    this.emit(`session.execution.${how}`, id);
  }

  subscribe({ types, signal }) {
    const events = [];
    let wake = () => {};
    const stream = { types, put: (it) => (events.push(it), wake()), fail: false };
    this.streams.add(stream);
    signal.addEventListener("abort", () => wake());
    const { streams } = this;
    return (async function* () {
      try {
        while (!signal.aborted) {
          if (stream.fail) throw new Error("too slow");
          if (events.length) yield events.shift();
          else await new Promise((ready) => { wake = ready; });
        }
      } finally {
        streams.delete(stream);
      }
    })();
  }

  /** Loads bark's part of the service for this folder. */
  async serve(folder = "web") {
    const tools = new Map(), groups = [];
    const copy = { tools, groups, rpc: undefined, hook: undefined };
    const plugin = await this.load("server.js");
    const ctx = {
      location: { directory: this.folder(folder) },
      session: {
        get: async ({ sessionID }) => {
          await this.finds(sessionID);
          const its = this.sessions[sessionID];
          if (!its) throw new Error("Session not found");
          return structuredClone(its);
        },
        synthetic: async (it) => {
          if (this.breaks) throw new Error("breaks");
          this.told.push(it);
          await this.takes;
        },
        hook: async (name, does) => {
          if (this.isOld) throw new Error(`no hook ${name}`);
          equal(name, "prompt");
          copy.hook = does;
        },
      },
      agent: {
        get: async ({ agentID }) => {
          if (agentID !== "build") throw new Error("no such agent");
          await this.rulesCome;
          return { location: {}, data: { id: agentID, permissions: this.rules } };
        },
      },
      permission: {
        assert: async (it) => {
          this.asked.push(it);
          if (this.refuses) throw new Error("The user said no");
        },
      },
      tool: { transform: async (change) => change({ namespace: (it) => groups.push(it), add: (it) => tools.set(it.name, it) }) },
      event: { subscribe: (options) => this.subscribe(options) },
      rpc: { register: async (contract, does) => { copy.rpc = { contract, does }; } },
    };
    copy.id = plugin.id;
    copy.returned = plugin.setup(ctx);
    copy.call = (name, sessionID, input = {}, more = {}) =>
      tools.get(name).execute(input, { sessionID, agent: "build", messageID: "msg_1", id: "call_1", ...more });
    /** The user sends this. OpenCode takes it in once the hook has ended, and never when that throws. */
    copy.prompts = async (sessionID, text, delivery = "steer") => {
      await copy.hook({ sessionID, prompt: { text }, delivery });
      this.told.push({ sessionID, typed: text });
    };
    copy.shows = (window, on, tabs = []) => copy.rpc.does.shows({ window, on, tabs });
    copy.ready = () => until("the tools and the rpc are there", () => tools.size && copy.rpc);
    copy.stop = async () => (await copy.returned)?.();
    this.copies.push(copy);
    return copy;
  }

  async end() {
    rmSync(`${this.log}.stays`, { force: true });
    for (const close of this.windows) close();
    for (const copy of this.copies) await copy.stop();
    const starts = () => this.lines().filter((it) => it.start?.[2] === "session").map((it) => it.pid);
    await until("no process is left", () => starts().every((pid) => {
      try { process.kill(pid, 0); return false; } catch { return true; }
    }));
    rmSync(this.home, { recursive: true });
  }
}

/** A test with an OpenCode of its own, that leaves nothing behind. */
export const within = (does, times) => async () => {
  const opencode = new OpenCode(times);
  try {
    await does(opencode);
  } finally {
    await opencode.end();
  }
};
