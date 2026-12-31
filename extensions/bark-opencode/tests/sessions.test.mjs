// bark's part in OpenCode's service. Run with `node --test`.
import assert from "node:assert/strict";
import { rmSync } from "node:fs";
import { test } from "node:test";
import { pause, until, within } from "./opencode.mjs";

const { deepEqual, equal, match, ok, rejects } = assert;
const later = () => pause(120);

test("the tools of bark are there, with the rule about messages", within(async (opencode) => {
  const web = await opencode.serve();
  await web.ready();
  deepEqual([...web.tools.keys()], ["send", "inbox", "ack", "who", "rename"]);
  deepEqual(web.groups, [{ name: "bark", description: "The rule." }]);
  const who = web.tools.get("who");
  deepEqual([who.description, who.input], ["Does who", { type: "object", properties: {} }]);
  for (const [name, tool] of web.tools) {
    deepEqual(tool.options, { namespace: "bark", codemode: !["send", "inbox", "ack"].includes(name) });
  }
  deepEqual(opencode.started(), []);
}));

test("OpenCode does not wait for bark, also when that hangs", within(async (opencode) => {
  opencode.is("hangs");
  const web = await opencode.serve();
  equal(typeof web.returned, "function");
  await until("rpc", () => web.rpc);
  match(await until("why", async () => (await web.shows("w1", null)).why), /^bark /);
  equal(web.tools.size, 0);
}));

test("when bark is broken a window hears why, and the tools come once it works", within(async (opencode) => {
  opencode.is("broken");
  const web = await opencode.serve();
  await until("rpc", () => web.rpc);
  match(await until("why", async () => (await web.shows("w1", null)).why), /bark report/);
  opencode.isNot("broken");
  await web.ready();
  equal((await web.shows("w1", null)).why, undefined);
}));

test("when bark says something else than it should nothing breaks", within(async (opencode) => {
  opencode.is("garbage");
  const web = await opencode.serve();
  await until("rpc", () => web.rpc);
  match(await until("why", async () => (await web.shows("w1", null)).why), /bark report/);
}));

test("when bark is gone nothing breaks", within(async (opencode) => {
  rmSync(opencode.program);
  const web = await opencode.serve();
  await until("rpc", () => web.rpc);
  match(await until("why", async () => (await web.shows("w1", null)).why), /^bark /);
}));

test("each session has a process of its own, in its folder", within(async (opencode) => {
  opencode.session("ses_a");
  opencode.session("ses_b");
  const web = await opencode.serve();
  await web.ready();
  const both = await Promise.all([web.call("who", "ses_a"), web.call("who", "ses_b"), web.call("who", "ses_a")]);
  deepEqual(both, ["ses_a", "ses_b", "ses_a"].map((id) => ({ content: `you are ${id}` })));
  deepEqual(opencode.started().sort(), ["ses_a", "ses_b"]);
  const start = opencode.lines().find((it) => it.id === "ses_a");
  deepEqual(start.start, ["--bark", `${opencode.home}/bin/bark`, "session"]);
  equal(start.window, undefined);
  equal(start.cwd, opencode.folder("web"));
}));

test("a subagent uses the mailbox of the session that the user started, and a fork has its own", within(async (opencode) => {
  opencode.session("ses_root");
  opencode.session("ses_child", "web", { parentID: "ses_root" });
  opencode.session("ses_grandchild", "web", { parentID: "ses_child" });
  opencode.session("ses_fork", "web", { fork: { sessionID: "ses_root" } });
  const web = await opencode.serve();
  await web.ready();
  deepEqual(await web.call("who", "ses_grandchild"), { content: "you are ses_root" });
  deepEqual(await web.call("who", "ses_fork"), { content: "you are ses_fork" });
}));

test("a rule of the user about a tool of bark holds, by the name that it has over MCP", within(async (opencode) => {
  opencode.session("ses_root");
  opencode.session("ses_child", "web", { parentID: "ses_root" });
  const web = await opencode.serve();
  await web.ready();
  await web.call("who", "ses_child");
  deepEqual(opencode.asked, [{
    sessionID: "ses_child", agent: "build", source: { type: "tool", messageID: "msg_1", id: "call_1" },
    action: "bark_who", resources: ["*"], save: ["*"], metadata: { input: {} },
  }]);
  opencode.refuses = true;
  for (const name of web.tools.keys()) await rejects(web.call(name, "ses_root"), /The user said no/);
  equal(opencode.asked.length, 6);
  deepEqual(opencode.got().map((it) => it.tool), ["who"]);
}));

test("what bark refuses is an error, in its words", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await rejects(web.call("ack", "ses_a"), /^Error: no such message$/);
}));

test("a long answer comes whole", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  equal((await web.call("inbox", "ses_a", { size: 3_000_000 })).content.length, 3_000_000);
}));

test("tools of another version of bark are not offered, and a window hears why", within(async (opencode) => {
  opencode.is("other");
  const web = await opencode.serve();
  await until("rpc", () => web.rpc);
  match(await until("why", async () => (await web.shows("w1", null)).why), /another version.*setup opencode --write/);
  equal(web.tools.size, 0);
}));

test("when bark is replaced while OpenCode runs a call says so, and nothing is done", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await web.call("who", "ses_a");
  deepEqual(opencode.lines().flatMap((it) => it.version ?? []), [1]);
  await rejects(web.call("rename", "ses_a"));
  opencode.is("other");
  await rejects(web.call("who", "ses_a"), /another version.*Nothing was done/);
  match((await web.shows("w1", null)).why, /another version/);
  // The end of that process does not touch the one after it.
  opencode.isNot("other");
  deepEqual(await web.call("who", "ses_a"), { content: "you are ses_a" });
}));

test("a process that ends in a call says that it is not certain, and the next call has another", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await rejects(web.call("rename", "ses_a"), /not certain/);
  deepEqual(await web.call("who", "ses_a"), { content: "you are ses_a" });
  deepEqual(opencode.started(), ["ses_a", "ses_a"]);
}));

// bark may have listed the mail by then, and announces only what is new.
test("an inbox without an answer is to be listed again", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await rejects(web.call("inbox", "ses_a", { ends: true }), /not certain.* List again\.$/);
  const its = new AbortController();
  const call = web.call("inbox", "ses_a", {}, { signal: its.signal });
  await until("the call", () => opencode.got().length === 2);
  its.abort();
  await rejects(call, /not certain.* List again\.$/);
  // Neither another tool nor what is certain.
  await rejects(web.call("rename", "ses_a"), /not certain whether this was done\.$/);
  await rejects(web.call("inbox", "ses_a", {}, { signal: AbortSignal.abort() }), /Nothing was done\.$/);
}));

test("a cancelled call ends, and bark hears of it", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  const its = new AbortController();
  const call = web.call("send", "ses_a", { to: "x" }, { signal: its.signal });
  await until("sent", () => opencode.got().length);
  its.abort();
  await rejects(call, /cancelled/);
  const [sent, cancelled] = await until("both", () => opencode.got().length === 2 && opencode.got());
  deepEqual([sent.input, cancelled], [{ to: "x" }, { cancel: sent.call }]);
}));

test("an id that is not a plain one starts nothing", within(async (opencode) => {
  for (const id of ["--bark", "a b", "a/b", "", "x".repeat(101)]) {
    opencode.session(id);
    const web = await opencode.serve();
    await web.ready();
    await rejects(web.call("who", id), /bark/);
  }
  deepEqual(opencode.started(), []);
}));

test("a window gives its session a mailbox at once, but an old tab does not", within(async (opencode) => {
  for (const id of ["ses_a", "ses_tab"]) opencode.session(id);
  const web = await opencode.serve();
  await web.ready();
  await web.shows("w1", "ses_a", ["ses_tab", "ses_a"]);
  const start = await until("a", () => opencode.lines().find((it) => it.start?.[2] === "session"));
  deepEqual([start.id, start.window], ["ses_a", "true"]);
  await later();
  deepEqual(opencode.started(), ["ses_a"]);
}));

test("only the copy of its folder starts a session, whichever hears the window", within(async (opencode) => {
  opencode.session("ses_a", "web");
  const [api, web] = [await opencode.serve("api"), await opencode.serve("web")];
  await Promise.all([api.ready(), web.ready()]);
  await api.shows("w1", "ses_a");
  await until("a", () => opencode.started().length);
  await later();
  equal(opencode.lines().filter((it) => it.start?.[2] === "session").length, 1);
  equal(opencode.lines().find((it) => it.start?.[2] === "session").cwd, opencode.folder("web"));
}));

test("a session stays as long as a window has it, also as a tab, and ends some time after that", within(async (opencode) => {
  opencode.session("ses_a");
  opencode.session("ses_b");
  const web = await opencode.serve();
  await web.ready();
  await web.shows("w1", "ses_a", ["ses_a"]);
  await until("a", () => opencode.started().length === 1);
  for (let i = 0; i < 12; i++) {
    await web.shows("w1", "ses_b", ["ses_a", "ses_b"]);
    await pause(50);
  }
  equal(opencode.ended(), 0);
  // The window was killed: it says nothing more.
  await until("both end", () => opencode.ended() === 2);
}));

test("a window that says that it is closed counts no longer", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await web.shows("w1", "ses_a");
  await until("waits", () => opencode.got("wait").length);
  await web.shows("w1", null);
  await until("stops", () => opencode.got("stop").length);
}, { GONE: 60_000 }));

test("a session that works is not ended, and one without a window is, some time later", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  opencode.begins("ses_a");
  await web.call("who", "ses_a");
  await pause(600);
  equal(opencode.ended(), 0);
  opencode.settles("ses_a");
  await until("end", () => opencode.ended() === 1);
}));

for (const type of ["session.deleted", "session.archived", "session.moved"]) {
  test(`${type} ends the process of that session alone, at once`, within(async (opencode) => {
    for (const id of ["ses_a", "ses_b"]) opencode.session(id);
    opencode.session("ses_child", "web", { parentID: "ses_b" });
    const web = await opencode.serve();
    await web.ready();
    await Promise.all([web.call("who", "ses_a"), web.call("who", "ses_child")]);
    opencode.emit(type, "ses_a");
    opencode.emit(type, "ses_child");
    await until("one", () => opencode.ended() === 1);
    await later();
    equal(opencode.ended(), 1);
  }, { KEPT: 60_000 }));
}

test("a session that moves to another folder has its process there, and so has its subagent", within(async (opencode) => {
  opencode.session("ses_a");
  opencode.session("ses_child", "web", { parentID: "ses_a" });
  const [web, api] = [await opencode.serve("web"), await opencode.serve("api")];
  await Promise.all([web.ready(), api.ready()]);
  await web.shows("w1", "ses_child");
  await until("web", () => opencode.started().length === 1);
  opencode.session("ses_a", "api");
  opencode.emit("session.moved", "ses_a");
  await until("api", () => opencode.started().length === 2);
  await later();
  deepEqual(opencode.lines().filter((it) => it.id).map((it) => it.cwd), [opencode.folder("web"), opencode.folder("api")]);
}, { GONE: 60_000 }));

test("a reload ends them all, and a window has its session back after it", within(async (opencode) => {
  opencode.session("ses_a");
  const before = await opencode.serve();
  await before.ready();
  await before.shows("w1", "ses_a");
  await until("a", () => opencode.started().length === 1);
  await before.stop();
  await until("end", () => opencode.ended() === 1);
  await (await opencode.serve()).ready();
  await until("again", () => opencode.started().length === 2);
}, { GONE: 60_000 }));

// OpenCode loads bark's part again when any plugin changes. A process that waits for a slow node ends only later, and with both
// alive the second one would get another mailbox: what others send to the first one then reaches nobody.
for (const [how, comes] of [
  ["a window has its session", (web) => web.shows("w1", "ses_a")],
  ["a session is started by its call", (web) => web.call("who", "ses_a")],
]) {
  test(`after a reload in a call ${how} only when the last process has ended`, within(async (opencode) => {
    opencode.is("lingers");
    opencode.session("ses_a");
    const before = await opencode.serve();
    await before.ready();
    const waits = rejects(before.call("send", "ses_a"), /not certain/);
    await until("sent", () => opencode.got().length);
    const web = await opencode.serve();
    await web.ready();
    await before.stop();
    await waits;
    await comes(web);
    await until("again", () => opencode.started().length === 2);
    const lines = opencode.lines().filter((it) => it.end || it.start?.[2] === "session");
    deepEqual(lines.map((it) => (it.end ? "end" : "start")), ["start", "end", "start"]);
  }, { GONE: 60_000 }));
}

test("a session that moves in a call is started there only when its last process has ended", within(async (opencode) => {
  opencode.is("lingers");
  opencode.session("ses_a");
  const [web, api] = [await opencode.serve("web"), await opencode.serve("api")];
  await Promise.all([web.ready(), api.ready()]);
  await web.shows("w1", "ses_a");
  await until("web", () => opencode.started().length === 1);
  opencode.session("ses_a", "api");
  opencode.emit("session.moved", "ses_a");
  await until("api", () => opencode.started().length === 2);
  const lines = opencode.lines().filter((it) => it.end || it.start?.[2] === "session");
  deepEqual(lines.map((it) => (it.end ? "end" : "start")), ["start", "end", "start"]);
}, { GONE: 60_000 }));

const order = (opencode) =>
  opencode.lines().filter((it) => it.end || it.start?.[2] === "session").map((it) => (it.end ? "end" : "start"));

// A session whose last process does not end, and a call of it that waits for that.
const held = async (opencode, tool, more) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  await web.call("who", "ses_a");
  opencode.is("stays");
  opencode.emit("session.archived", "ses_a");
  await pause(30);
  return { web, waits: web.call(tool, "ses_a", {}, more) };
};

for (const [what, stops] of [
  ["that is cancelled", (_, its) => its.abort()],
  ["of a copy that a reload ends", (web) => web.stop()],
]) {
  test(`a call ${what} while it waits for the last process ends at once, and does nothing later`, within(async (opencode) => {
    const its = new AbortController();
    const { web, waits } = await held(opencode, "send", { signal: its.signal });
    const ends = rejects(waits, /cancelled.*Nothing was done/);
    await later();
    await stops(web, its);
    await ends;
    deepEqual(order(opencode), ["start"]);
    opencode.isNot("stays");
    await until("end", () => opencode.ended() === 1);
    await later();
    deepEqual(order(opencode), ["start", "end"]);
  }, { GONE: 60_000, KEPT: 60_000 }));
}

// bark gives the next one the mailbox of the last one then.
test("a last process that does not end holds a call up only for some time", within(async (opencode) => {
  const { web, waits } = await held(opencode, "who");
  deepEqual(await waits, { content: "you are ses_a" });
  deepEqual(order(opencode), ["start", "start"]);
  // The end of the first one is not taken for that of the second one, which stays too.
  opencode.emit("session.archived", "ses_a");
  await pause(30);
  await web.call("who", "ses_a");
  deepEqual(order(opencode), ["start", "start", "start"]);
  opencode.isNot("stays");
  await until("the ends", () => opencode.ended() === 2);
}, { GONE: 60_000, KEPT: 60_000, LEFT: 100 }));

test("a process that begins to end while a call looks for its session is waited for too", within(async (opencode) => {
  opencode.is("lingers");
  opencode.session("ses_a");
  const [web, api] = [await opencode.serve("web"), await opencode.serve("api")];
  await Promise.all([web.ready(), api.ready()]);
  await web.call("who", "ses_a");
  let asked = 0, found;
  // The first question is for its root.
  opencode.finds = () => (++asked === 2 ? new Promise((ready) => { found = ready; }) : undefined);
  const call = api.call("who", "ses_a");
  await until("asked", () => found);
  await web.stop();
  found();
  await call;
  deepEqual(order(opencode), ["start", "end", "start"]);
}, { GONE: 60_000, KEPT: 60_000 }));

test("bark listens to no event that holds a text", within(async (opencode) => {
  await (await opencode.serve()).ready();
  const types = [...opencode.streams].flatMap((it) => it.types);
  deepEqual(types.sort(), ["session.archived", "session.deleted", "session.execution.failed", "session.execution.interrupted",
    "session.execution.started", "session.execution.succeeded", "session.moved"]);
}));

test("what a window says that has not the right form is left out", within(async (opencode) => {
  opencode.session("ses_a");
  const web = await opencode.serve();
  await web.ready();
  for (const it of [{}, null, { window: 1, on: "ses_a" }, { window: "w", on: 5, tabs: 7 }, { window: "w", on: ["ses_a"], tabs: [["ses_a"]] }]) {
    deepEqual(await web.rpc.does.shows(it), {});
  }
  await later();
  deepEqual(opencode.started(), []);
  ok(web.rpc.contract.id === "bark");
}));
