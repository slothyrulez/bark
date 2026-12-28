// bark's part in a window of OpenCode. Run with `node --test`.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { pause, until, within } from "./opencode.mjs";

const { deepEqual, equal } = assert;

const open = async (opencode, answer = async () => ({})) => {
  const its = { route: { type: "home" }, tabs: [], hasTabs: true, said: [], options: [], toasts: [] };
  const plugin = await opencode.load("tui.js");
  its.close = plugin.setup({
    location: { directory: "/a/web" },
    client: { rpc: (contract) => ({ shows: async (it, options) => {
      equal(contract.id, "bark");
      its.said.push(it);
      its.options.push(options);
      return answer(it);
    } }) },
    ui: {
      router: { current: () => its.route },
      tabs: { enabled: () => its.hasTabs, list: () => its.hasTabs ? its.tabs : assert.fail("tabs are off") },
      toast: { show: (it) => its.toasts.push(it) },
    },
  });
  opencode.windows.push(its.close);
  return its;
};
const says = (its) => its.said.map(({ on, tabs }) => [on, tabs]);

test("it says what the window shows, at once when that changes, and only the ids", within(async (opencode) => {
  const its = await open(opencode);
  await until("home", () => its.said.length);
  its.route = { type: "session", sessionID: "ses_a" };
  its.tabs = [{ sessionID: "ses_a", title: "a secret" }, { sessionID: "ses_b", title: "b" }];
  await until("a", () => its.said.length === 2);
  its.hasTabs = false;
  await until("no tabs", () => its.said.length === 3);
  its.close();
  deepEqual(says(its), [[null, []], ["ses_a", ["ses_a", "ses_b"]], ["ses_a", []], [null, []]]);
  equal(new Set(its.said.map((it) => it.window)).size, 1);
  for (const options of its.options) deepEqual(options, { location: { directory: "/a/web" } });
}, { SAY: 60_000 }));

test("it says the same again now and then, and nothing after its end", within(async (opencode) => {
  const its = await open(opencode);
  await until("three", () => its.said.length === 3);
  its.close();
  const { length } = its.said;
  await pause(150);
  equal(its.said.length, length);
}));

test("two windows are told apart", within(async (opencode) => {
  const both = [await open(opencode), await open(opencode)];
  await until("both", () => both.every((it) => it.said.length));
  for (const it of both) it.close();
  equal(new Set(both.map((it) => it.said[0].window)).size, 2);
}));

test("it tells the user once why bark is missing, and again only after it was there", within(async (opencode) => {
  let why = "bark does not start.";
  const its = await open(opencode, async () => ({ why }));
  await until("three", () => its.said.length >= 3);
  deepEqual(its.toasts, [{ title: "bark", message: "bark does not start.", variant: "warning" }]);
  why = undefined;
  let { length } = its.said;
  await until("fine", () => its.said.length > length + 1);
  equal(its.toasts.length, 1);
  why = "bark does not start.";
  await until("again", () => its.toasts.length === 2);
  its.close();
}));

test("without bark in the service it goes on and tries again", within(async (opencode) => {
  let fails = true;
  const its = await open(opencode, async () => { if (fails) throw { type: "rpc.unavailable" }; return {}; });
  await until("tries", () => its.said.length > 2);
  fails = false;
  its.close();
  equal(its.toasts.length, 0);
}));

test("a service that does not answer is not asked again meanwhile", within(async (opencode) => {
  const its = await open(opencode, () => new Promise(() => {}));
  await pause(150);
  equal(its.said.length, 1);
  its.close();
}));

test("both files have the same words for what a window says", () => {
  const words = (name) => {
    const text = readFileSync(new URL(`../src/${name}`, import.meta.url), "utf8");
    return text.split("\n").filter((line) => /^const (OBJECT|WINDOWS) /.test(line));
  };
  equal(words("tui.js").length, 2);
  deepEqual(words("tui.js"), words("server.js"));
});
