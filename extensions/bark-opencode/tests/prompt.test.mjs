// What bark says before a prompt of the user in OpenCode, and that it never keeps one back. Run with `node --test`.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { OPEN, pause, shown, until, within } from "./opencode.mjs";

const { deepEqual, equal, match, ok, rejects } = assert;

const never = new Promise(() => {});
const breaks = () => {
  throw new Error("breaks");
};
const LINE = "bark: 1 unread";
const TYPED = { sessionID: "ses_a", typed: "go on" };
// Without `resume: false` OpenCode would start a turn with it.
const SAID = { sessionID: "ses_a", text: LINE, description: "bark: mail", resume: false };

test("what bark has to say stands before the prompt, and starts no turn", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.unread(LINE);
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [SAID, TYPED]);
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [SAID, TYPED, SAID, TYPED]);
}, OPEN));

test("a prompt goes alone when bark has nothing to say", within(async (opencode) => {
  const web = await shown(opencode);
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED]);
  equal(opencode.got("prompt").length, 1);
}, OPEN));

test("a session in a turn hears it too", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.unread(LINE);
  opencode.begins("ses_a");
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [SAID, TYPED]);
}, OPEN));

// OpenCode takes such a prompt in by itself, after the turn that runs. A line beside it would be a request of its own before that.
test("a prompt that is queued goes alone, and the next one has the line", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.unread(LINE);
  await web.prompts("ses_a", "go on", "queue");
  deepEqual(opencode.told, [TYPED]);
  equal(opencode.got("prompt").length, 0);
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED, SAID, TYPED]);
}, OPEN));

test("nothing is started for a session that has no process", within(async (opencode) => {
  opencode.session("ses_a");
  opencode.unread(LINE);
  const web = await opencode.serve();
  await web.ready();
  await web.prompts("ses_a", "go on");
  deepEqual([opencode.told, opencode.started()], [[TYPED], []]);
}, OPEN));

test("a prompt does not wait for a process that has ended", within(async (opencode) => {
  const web = await shown(opencode);
  await rejects(web.call("rename", "ses_a"));
  const begun = Date.now();
  await web.prompts("ses_a", "go on");
  ok(Date.now() - begun < 2_000);
  deepEqual(opencode.told, [TYPED]);
}, { ...OPEN, PAUSE: 60_000 }));

// The others have times of their own.
test("a prompt waits for a second at the most", () => {
  const its = readFileSync(new URL("../src/server.js", import.meta.url), "utf8");
  match(its, /^const PROMPT = 1_000;$/m);
});

test("the line is there also when OpenCode does not say what the agent may do", within(async (opencode) => {
  const web = await shown(opencode);
  await until("waits", () => opencode.got("wait").length);
  opencode.unread(LINE);
  opencode.finds = breaks;
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [SAID, TYPED]);
}, OPEN));

// bark would count what it says then as said, and the prompt is gone.
test("bark is not asked any more once the prompt is gone", within(async (opencode) => {
  const web = await shown(opencode);
  await until("waits", () => opencode.got("wait").length);
  opencode.unread(LINE);
  opencode.rulesCome = pause(300);
  await web.prompts("ses_a", "go on");
  await pause(400);
  deepEqual([opencode.told, opencode.got("prompt")], [[TYPED], []]);
}, { ...OPEN, PROMPT: 150 }));

test("a subagent hears nothing", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.session("ses_child", "web", { parentID: "ses_a" });
  opencode.unread(LINE);
  await web.call("who", "ses_child");
  await web.prompts("ses_child", "your task");
  deepEqual(opencode.told, [{ sessionID: "ses_child", typed: "your task" }]);
  equal(opencode.got("prompt").length, 0);
}, OPEN));

test("an agent that may not read its mail hears nothing", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.unread(LINE);
  opencode.rules = [{ action: "bark_*", resource: "*", effect: "deny" }];
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED]);
  equal(opencode.got("prompt").length, 0);
}, OPEN));

test("with two folders only the one of the session says it", within(async (opencode) => {
  const web = await shown(opencode);
  const api = await opencode.serve("api");
  await api.ready();
  opencode.unread(LINE);
  await api.prompts("ses_a", "go on");
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED, SAID, TYPED]);
}, OPEN));

const WRONG = {
  "the process says nothing": (it) => it.is("mute"),
  "the process ends": (it) => it.is("dumb"),
  "the process says nonsense": (it) => it.is("odd"),
  "OpenCode does not find the session": (it) => { it.finds = breaks; },
  "OpenCode hangs over the session": (it) => { it.finds = () => never; },
  "OpenCode hangs over the rules": (it) => { it.rulesCome = never; },
  "OpenCode refuses the line": (it) => { it.breaks = true; },
  "OpenCode hangs over the line": (it) => { it.takes = never; },
};
for (const [what, goesWrong] of Object.entries(WRONG)) {
  test(`the prompt goes when ${what}`, within(async (opencode) => {
    const web = await shown(opencode);
    opencode.unread(LINE);
    // Before that `look` asks for the session too.
    await until("waits", () => opencode.got("wait").length);
    goesWrong(opencode);
    const begun = Date.now();
    await web.prompts("ses_a", "go on");
    ok(Date.now() - begun < 3_000);
    deepEqual(opencode.told.filter((it) => it.typed), [TYPED]);
  }, { ...OPEN, PROMPT: 150 }));
}

// The process says a new name only once, so that is kept when it comes too late. Counts are asked anew at each prompt: the agent may
// have dealt with that mail since. Given to a session at work, either would cost a request of its own.
const NAMED = "bark: you are web now";
const isLate = async (opencode) => {
  const web = await shown(opencode);
  opencode.once(`${NAMED}. bark: 3 unread`, NAMED);
  opencode.is("slow");
  await web.prompts("ses_a", "go on");
  await until("the answer", () => opencode.lines().some((it) => it.answered));
  await pause(60);
  deepEqual(opencode.told, [TYPED]);
  opencode.told.length = 0;
  opencode.isNot("slow");
  return web;
};

test("a new name that comes too late for the prompt stands before the next one, once and without old counts", within(async (opencode) => {
  const web = await isLate(opencode);
  opencode.unread(LINE);
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [{ ...SAID, text: `${NAMED}\n${LINE}` }, TYPED]);
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told.slice(2), [SAID, TYPED]);
}, { ...OPEN, PROMPT: 150 }));

test("a new name that was kept is not said after the agent has taken another one", within(async (opencode) => {
  const web = await isLate(opencode);
  opencode.noUnread();
  await web.call("rename", "ses_a", { name: "api" });
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED]);
}, { ...OPEN, PROMPT: 150 }));

test("a new name that was kept is said when the agent did not get another one", within(async (opencode) => {
  const web = await isLate(opencode);
  opencode.noUnread();
  await rejects(web.call("rename", "ses_a", { name: "taken" }));
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [{ ...SAID, text: NAMED }, TYPED]);
}, { ...OPEN, PROMPT: 150 }));

// While the node hangs both may be under way, and either answer can come first.
test("a new name that comes only after the agent has taken another one is not kept", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.once(`${NAMED}. bark: 3 unread`, NAMED);
  opencode.is("slow");
  await web.prompts("ses_a", "go on");
  await web.call("rename", "ses_a", { name: "api" });
  equal(opencode.lines().filter((it) => it.answered).length, 0);
  await until("the answer", () => opencode.lines().some((it) => it.answered));
  await pause(60);
  opencode.isNot("slow");
  opencode.noUnread();
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED, TYPED]);
}, { ...OPEN, PROMPT: 150 }));

test("a new name that comes too late is said also when bark has nothing else to say", within(async (opencode) => {
  const web = await isLate(opencode);
  opencode.noUnread();
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [{ ...SAID, text: NAMED }, TYPED]);
}, { ...OPEN, PROMPT: 150 }));

test("a count that comes too late is not said any more", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.unread("bark: 3 unread");
  opencode.is("slow");
  await web.prompts("ses_a", "go on");
  await until("the answer", () => opencode.lines().some((it) => it.answered));
  await pause(60);
  opencode.isNot("slow");
  opencode.noUnread();
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED, TYPED]);
}, { ...OPEN, PROMPT: 150 }));

test("a new name that OpenCode refused is said at the next prompt", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.once(`${NAMED}. bark: 3 unread`, NAMED);
  opencode.breaks = true;
  await web.prompts("ses_a", "go on");
  await web.prompts("ses_a", "go on");
  opencode.breaks = false;
  opencode.noUnread();
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED, TYPED, { ...SAID, text: NAMED }, TYPED]);
}, OPEN));

test("a line that OpenCode is slow to take is not said again", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.unread(LINE);
  opencode.takes = never;
  await web.prompts("ses_a", "go on");
  opencode.takes = Promise.resolve();
  opencode.noUnread();
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [SAID, TYPED, TYPED]);
}, { ...OPEN, PROMPT: 150 }));

test("two prompts at once do not both say a line that was kept", within(async (opencode) => {
  const web = await isLate(opencode);
  opencode.noUnread();
  opencode.takes = pause(50);
  await Promise.all([web.prompts("ses_a", "go on"), web.prompts("ses_a", "go on")]);
  deepEqual(opencode.told.filter((it) => it.text).length, 1);
}, { ...OPEN, PROMPT: 150 }));

test("an OpenCode without the hook has all the rest", within(async (opencode) => {
  opencode.isOld = true;
  const web = await shown(opencode);
  deepEqual(await web.call("who", "ses_a"), { content: "you are ses_a" });
  opencode.mail("bark: 1 new");
  await until("woken", () => opencode.told.length);
}, OPEN));
