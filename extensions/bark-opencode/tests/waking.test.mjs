// When bark's part in OpenCode's service wakes a session. Run with `node --test`.
import assert from "node:assert/strict";
import { test } from "node:test";
import { pause, until, within } from "./opencode.mjs";

const { deepEqual, equal, rejects } = assert;
const later = () => pause(120);

const shown = async (opencode, more) => {
  opencode.session("ses_a", "web", more);
  const web = await opencode.serve();
  await web.ready();
  await web.shows("w1", "ses_a", ["ses_a"]);
  await until("started", () => opencode.started().length);
  return web;
};
const OPEN = { GONE: 60_000, KEPT: 60_000 };

test("mail wakes an idle session in a window, and bark hears that it did", within(async (opencode) => {
  await shown(opencode);
  opencode.mail("bark: 1 new");
  await until("taken", () => opencode.got("taken").length);
  deepEqual(opencode.told, [{ sessionID: "ses_a", text: "bark: 1 new", description: "bark: mail", delivery: "queue" }]);
  // Its turn comes, and after that bark waits again.
  opencode.begins("ses_a");
  opencode.settles("ses_a");
  opencode.mail("bark: 2 new");
  await until("again", () => opencode.told.length === 2);
}, { ...OPEN, PAUSE: 60_000 }));

test("mail that crosses with the word to stop starts no turn, and bark hears nothing of it", within(async (opencode) => {
  opencode.is("late");
  await shown(opencode);
  await until("waits", () => opencode.got("wait").length);
  opencode.begins("ses_a");
  await until("stops", () => opencode.got("stop").length);
  await later();
  deepEqual([opencode.told, opencode.got("taken"), opencode.got("refused")], [[], [], []]);
}, OPEN));

test("mail that comes in a turn waits for its end, however it ends", within(async (opencode) => {
  await shown(opencode);
  await until("waits", () => opencode.got("wait").length);
  const last = (word) => until(word, () => JSON.stringify(opencode.got().at(-1)) === JSON.stringify(opencode.got(word).at(-1) ?? null));
  for (const [number, how] of ["succeeded", "failed", "interrupted"].entries()) {
    await last("wait");
    opencode.begins("ses_a");
    await last("stop");
    opencode.mail("bark: 1 new");
    await later();
    equal(opencode.told.length, number);
    opencode.settles("ses_a", how);
    await last("taken");
    equal(opencode.told.length, number + 1);
    opencode.begins("ses_a");
    opencode.settles("ses_a");
  }
}, OPEN));

test("a session that works already when bark comes is not woken", within(async (opencode) => {
  await shown(opencode, { time: { created: 1, updated: 1, busy: Date.now(), idle: 5 } });
  opencode.mail("bark: 1 new");
  await later();
  equal(opencode.told.length, 0);
  opencode.settles("ses_a");
  await until("told", () => opencode.told.length);
}, OPEN));

test("a turn that a killed service left open does not count", within(async (opencode) => {
  await shown(opencode, { time: { created: 1, updated: 1, busy: 2 } });
  opencode.mail("bark: 1 new");
  await until("told", () => opencode.told.length);
}, OPEN));

test("a session without a window, or only in a tab, is not woken", within(async (opencode) => {
  opencode.session("ses_b");
  const web = await shown(opencode);
  await web.call("who", "ses_b");
  await until("waits", () => opencode.got("wait").length);
  await web.shows("w1", "ses_b", ["ses_a", "ses_b"]);
  await until("stops", () => opencode.got("stop").length);
  await until("the other waits", () => opencode.got("wait").length === 2);
  await web.shows("w1", null, ["ses_a", "ses_b"]);
  await until("both stopped", () => opencode.got("stop").length === 2);
  opencode.mail("bark: 1 new");
  await later();
  equal(opencode.told.length, 0);
}, OPEN));

const rule = (action, effect, resource = "*") => ({ action, resource, effect });
for (const [what, rules, wakes] of [
  ["denies all tools of bark", [rule("*", "allow"), rule("bark_*", "deny")], false],
  ["denies `inbox` alone", [rule("bark_inbox", "deny")], false],
  ["denies all tools", [rule("*", "deny")], false],
  ["asks for them", [rule("bark_*", "deny"), rule("bark_*", "ask")], true],
  ["denies another tool", [rule("bark_send", "deny"), rule("bark?", "deny"), rule("*_inbox.", "deny")], true],
  ["denies one resource", [rule("*", "deny", "/etc/*")], true],
]) {
  test(`a user who ${what} ${wakes ? "is" : "is not"} woken`, within(async (opencode) => {
    opencode.rules = rules;
    await shown(opencode);
    opencode.mail("bark: 1 new");
    if (wakes) await until("told", () => opencode.told.length);
    else await later();
    equal(opencode.got("wait").length, wakes ? 1 : 0);
  }, OPEN));
}

test("a turn that begins while bark looks at the rules is seen", within(async (opencode) => {
  let come;
  opencode.rulesCome = new Promise((ready) => { come = ready; });
  await shown(opencode);
  await later();
  opencode.begins("ses_a");
  await later();
  come();
  await later();
  deepEqual(opencode.got(), []);
  opencode.settles("ses_a");
  await until("waits", () => opencode.got("wait").length);
}, OPEN));

test("a window that shows a subagent shows its root", within(async (opencode) => {
  opencode.session("ses_child", "web", { parentID: "ses_a" });
  const web = await shown(opencode);
  await web.shows("w1", "ses_child");
  opencode.mail("bark: 1 new");
  await until("told", () => opencode.told.length);
  equal(opencode.told[0].sessionID, "ses_a");
}, OPEN));

// Else `bark-opencode session` would take the line for one without an answer, and say the same mail again: another turn.
test("bark hears of a line before it waits again, also when the turn was faster than the answer of OpenCode", within(async (opencode) => {
  await shown(opencode);
  let takes;
  opencode.takes = new Promise((ready) => { takes = ready; });
  opencode.mail("bark: 1 new");
  await until("told", () => opencode.told.length);
  opencode.begins("ses_a");
  opencode.settles("ses_a");
  await pause(450);
  takes();
  await until("waits again", () => opencode.got("wait").length === 2);
  deepEqual(opencode.got(), [{ wait: true }, { told: 1 }, { wait: true }]);
}, OPEN));

test("a process that was started meanwhile hears nothing of a line of the one before it", within(async (opencode) => {
  const web = await shown(opencode);
  let takes;
  opencode.takes = new Promise((ready) => { takes = ready; });
  opencode.mail("bark: 1 new");
  await until("told", () => opencode.told.length);
  await rejects(web.call("rename", "ses_a"));
  await until("another one", () => opencode.started().length === 2);
  takes();
  await until("waits again", () => opencode.got("wait").length === 2);
  equal(opencode.got("taken").length, 0);
}, OPEN));

test("when OpenCode does not take the line bark is not told so, and tries again later", within(async (opencode) => {
  opencode.breaks = true;
  await shown(opencode);
  opencode.mail("bark: 1 new");
  await until("refused", () => opencode.got("refused").length);
  equal(opencode.got("taken").length, 0);
  opencode.breaks = false;
  await until("waits again", () => opencode.got("wait").length === 2);
  opencode.mail("bark: 1 new");
  await until("told", () => opencode.told.length);
}, OPEN));

test("no turn after a wake: bark waits again, but not at once", within(async (opencode) => {
  await shown(opencode);
  opencode.mail("bark: 1 new");
  await until("taken", () => opencode.got("taken").length);
  await later();
  equal(opencode.got("wait").length, 1);
  await until("waits again", () => opencode.got("wait").length === 2);
}, OPEN));

test("with waking turned off bark is asked again only after a turn", within(async (opencode) => {
  opencode.is("off");
  await shown(opencode);
  await until("asked", () => opencode.got("wait").length);
  await pause(450);
  equal(opencode.got("wait").length, 1);
  opencode.begins("ses_a");
  await later();
  equal(opencode.got("wait").length, 1);
  opencode.settles("ses_a");
  await until("asked again", () => opencode.got("wait").length === 2);
  await pause(450);
  equal(opencode.got("wait").length, 2);
}, OPEN));

test("a process that dies in a window is started again, but not at once", within(async (opencode) => {
  opencode.is("dies");
  await shown(opencode);
  await later();
  equal(opencode.started().length, 1);
  await until("again", () => opencode.started().length === 2);
}, OPEN));

test("a call that starts the process says whether a window shows the session", within(async (opencode) => {
  opencode.is("dies");
  const web = await shown(opencode);
  await later();
  opencode.isNot("dies");
  await web.call("who", "ses_a");
  opencode.session("ses_b");
  await web.call("who", "ses_b");
  const windows = opencode.lines().filter((it) => it.id).map(({ id, window }) => [id, window]);
  deepEqual(windows, [["ses_a", "true"], ["ses_a", "true"], ["ses_b", undefined]]);
  const wakes = opencode.lines().filter((it) => it.version).map((it) => it.wakes);
  deepEqual(wakes, [true, false]);
}, { ...OPEN, PAUSE: 60_000 }));

test("when the events break off bark listens again, and knows what it missed", within(async (opencode) => {
  await shown(opencode);
  await until("waits", () => opencode.got("wait").length);
  opencode.begins("ses_a");
  await until("stops", () => opencode.got("stop").length);
  for (const stream of opencode.streams) stream.fail = true;
  opencode.sessions.ses_a.time.idle = Date.now() + 1;
  opencode.emit("nothing");
  for (const stream of opencode.streams) stream.put({});
  await until("waits again", () => opencode.got("wait").length === 2);
}, OPEN));

// With both alive, the second one would get another mailbox, and the mail in that would stay there.
test("a session is started again only when its last process has ended", within(async (opencode) => {
  opencode.is("lingers");
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await web.call("who", "ses_a");
  opencode.emit("session.archived", "ses_a");
  await pause(30);
  await web.call("who", "ses_a");
  const lines = opencode.lines().filter((it) => it.end || it.start?.[2] === "session");
  deepEqual(lines.map((it) => (it.end ? "end" : "start")), ["start", "end", "start"]);
}, OPEN));

// `JSON.stringify` writes half of a pair so that bark cannot read the line, and nobody would answer the call.
test("a text with half of a character reaches bark all the same", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await web.call("who", "ses_a", { text: "a\ud83d", more: ["\ude00b"] });
  deepEqual(opencode.got()[0].input, { text: "a\ufffd", more: ["\ufffdb"] });
}, OPEN));

// A window may say nothing for a while with nobody there. What bark counts must not begin anew with that.
test("bark hears whether it was a turn that ended the waiting, or only the window", within(async (opencode) => {
  const web = await shown(opencode);
  await until("waits", () => opencode.got("wait").length);
  await web.shows("w1", null);
  await until("stops", () => opencode.got("stop").length);
  await web.shows("w1", "ses_a");
  await until("waits again", () => opencode.got("wait").length === 2);
  opencode.begins("ses_a");
  await until("stops again", () => opencode.got("stop").length === 2);
  deepEqual(opencode.got("stop"), [{ wait: false }, { wait: false, turn: true }]);
}, OPEN));
