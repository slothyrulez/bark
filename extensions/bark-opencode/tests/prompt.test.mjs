// What bark says before a prompt of the user in OpenCode, and that it never keeps one back. Run with `node --test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { pause, until, within } from "./opencode.mjs";

const { deepEqual, equal, ok } = assert;
const later = () => pause(120);

const LINE = "bark: 1 unread";
const TYPED = { sessionID: "ses_a", typed: "go on" };
// Without `resume: false` OpenCode would start a turn with it.
const SAID = { sessionID: "ses_a", text: LINE, description: "bark: mail", resume: false };
const OPEN = { GONE: 60_000, KEPT: 60_000 };

const shown = async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await web.shows("w1", "ses_a", ["ses_a"]);
  await until("waits", () => opencode.got("wait").length);
  return web;
};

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

test("nothing is started for a session that has no process", within(async (opencode) => {
  opencode.session("ses_a");
  opencode.unread(LINE);
  const web = await opencode.serve();
  await web.ready();
  await web.prompts("ses_a", "go on");
  deepEqual([opencode.told, opencode.started()], [[TYPED], []]);
}, OPEN));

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

const never = new Promise(() => {});
const breaks = () => {
  throw new Error("breaks");
};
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
    goesWrong(opencode);
    const begun = Date.now();
    await web.prompts("ses_a", "go on");
    ok(Date.now() - begun < 3_000);
    deepEqual(opencode.told.filter((it) => it.typed), [TYPED]);
    opencode.finds = () => {};
  }, { ...OPEN, PROMPT: 150 }));
}

// bark counts it as said by then, and a new name it says only once.
test("a line that comes too late for the prompt is not lost, and starts no turn", within(async (opencode) => {
  const web = await shown(opencode);
  opencode.unread(LINE);
  opencode.is("slow");
  await web.prompts("ses_a", "go on");
  deepEqual(opencode.told, [TYPED]);
  await until("the line", () => opencode.told.length === 2);
  deepEqual(opencode.told, [TYPED, SAID]);
}, { ...OPEN, PROMPT: 60 }));

test("an OpenCode without the hook has all the rest", within(async (opencode) => {
  opencode.isOld = true;
  const web = await shown(opencode);
  deepEqual(await web.call("who", "ses_a"), { content: "you are ses_a" });
  opencode.mail("bark: 1 new");
  await until("woken", () => opencode.told.length);
  await later();
}, OPEN));
