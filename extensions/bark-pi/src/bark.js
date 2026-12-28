// bark's part in pi: it gives each session bark's server, and tells the server which session it is for. It shows the model
// what the server says about its tools, which pi itself does not. Before a prompt of the user it says what mail waits. In a window
// that is idle it also waits for mail, and starts a turn when some comes. `bark-pi setup --write --no-wake` turns
// that off. `bark setup pi --write` wrote this file, and `bark setup pi --remove` takes it out again. bark knows its
// file by the whole text, so it leaves one alone that somebody changed.
import { spawn } from "node:child_process";
import { existsSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

const BARK = "/the/path/of/bark";

// How `bark-pi wait` ends when waking is turned off.
const OFF = 3;
// In milliseconds. pi may still be about to send a prompt that it was started with, or that somebody has just typed.
// It refuses that one if a turn of bark's comes before it, so bark waits.
const FIRST = 1_000;
const TYPED = 10_000;
// Until it looks again whether the window is idle.
const LOOK = 1_000;
// Before it waits again when no turn came of the last time, so that nothing that is wrong becomes a loop.
const PAUSE = 60_000;
// How long a prompt of the user waits for what bark has to say before it. pi itself would wait as long as that takes.
const LIMIT = 1_000;
// So many lines in a row of which bark has not said that it knows pi has them. The same mail comes with each, and each
// is a turn that somebody pays for. Then `bark-pi wait` only says to bark that nothing wakes this window any more.
const MOST = 3;
// An Enter, as terminals send it, also with Alt or from the number pad.
const ENTER = /^(\x1b?\r|\n|\x1bOM|\x1b\[(13|57414)[;:\d]*u|\x1b\[27;\d+;13~)$/;

// Starts `bark-pi`, for this session of pi. It lies next to bark, or next to the real file when bark is a link. An extension
// may open more sessions in this process, and then only the id tells them apart.
const run = (command, id, stdin, ...more) => {
  const beside = (bark) => join(dirname(bark), "bark-pi");
  const program = existsSync(beside(BARK)) ? beside(BARK) : beside(realpathSync(BARK));
  const args = ["--bark", BARK, command, "--session", String(process.pid)];
  if (id) args.push("--conversation", id);
  return spawn(program, [...args, ...more], { stdio: [stdin, "pipe", "ignore"] });
};

// What `bark-pi unread` prints: a line of JSON, or nothing.
const unread = (id) =>
  new Promise((done) => {
    const own = run("unread", id, "ignore");
    // pi may want to end before it does.
    own.unref();
    own.stdout.unref();
    let said = "";
    own.stdout.setEncoding("utf8").on("data", (more) => (said += more));
    own.on("error", () => done("")).on("close", (code) => done(code === 0 ? said : ""));
  });

export default function (pi) {
  // The session, and its id if that is a plain one.
  let ctx, id;
  // `bark-pi wait`, while the window is idle. It ends when its input does, so also with pi, however pi ends.
  let waiter, timer;
  // Whether one has been started. It tells bark that this file runs in the window, also when it ends at once.
  let ran = false;
  // The lines that pi has got since bark last said so.
  let unsure = 0;
  // When somebody sent a prompt of which no turn has come yet, or may have.
  let typed = 0;
  // Ends the look at the keys.
  let unlook;

  const end = () => {
    clearTimeout(timer);
    waiter?.stdin.end();
    waiter = undefined;
  };

  const isIdle = () => {
    try {
      return ctx.isIdle();
    } catch {
      // The session is over.
      return false;
    }
  };

  const later = () => {
    end();
    timer = setTimeout(wait, PAUSE);
  };

  // Starts a turn with what bark says. bark hears by a word that pi has it. Without that word it says it again to the
  // next one that waits.
  const tell = (line) => {
    try {
      if (!ctx.isIdle() || Date.now() - typed < TYPED) {
        timer = setTimeout(tell, LOOK, line);
        return;
      }
      pi.sendMessage({ customType: "bark", content: line, display: true }, { triggerTurn: true });
      // Only now: a line that pi refuses is no turn.
      unsure += 1;
      waiter.stdin.write("taken\n");
    } catch {
      later();
    }
  };

  const wait = () => {
    end();
    if (ctx?.mode !== "tui") return;
    try {
      const own = run("wait", id, "pipe", ...(unsure >= MOST ? ["--gave-up"] : []));
      waiter = own;
      ran = true;
      // It says one line, and maybe only when it has been ended already.
      createInterface({ input: own.stdout }).once("line", (line) => {
        if (own === waiter) tell(line);
      });
      const ended = (code) => {
        // Only when bark knows it. The window may be in a turn by then.
        const was = unsure;
        if (code === 0) unsure = 0;
        if (own !== waiter) {
          // A slow node says so late, when bark pauses already, or tells it that it gave up.
          if (code === 0 && (was >= MOST || (was && !waiter)) && isIdle()) wait();
          return;
        }
        if (code === OFF) end();
        else later();
      };
      // It may be gone when the word comes, or never have started.
      own.stdin.on("error", () => {});
      own.on("error", ended).on("close", ended);
    } catch {
      later();
    }
  };

  // Another extension may ask the user something about a prompt, or take its time over it, before bark hears of that. So
  // an Enter counts too. bark only looks: it changes no key and keeps none.
  const look = (key) => {
    try {
      if (ENTER.test(key) && ctx.isIdle()) typed = Date.now();
    } catch {
      // The session is over.
    }
  };

  // What bark's server says about its tools. Nothing where the model does not have them.
  const instructions = () => {
    try {
      const active = pi.getActiveTools();
      const its = pi.getAllTools().find((it) => it.namespace?.name === "mcp__bark" && active.includes(it.name));
      return its?.namespace.instructions;
    } catch {
      // The tools explain themselves well enough.
    }
  };

  // Without `triggerTurn: false` pi would make a request to its model for this line alone, if the session is at work by then.
  // With it, pi keeps the line for the next request that it makes anyway. Before the prompt has gone, the line stands before that.
  // Too late, only what bark says once is still worth it: the rest is asked anew at the next prompt.
  const saysUnread = async (prompt) => {
    const { text, once } = JSON.parse(await unread(id));
    const line = prompt.isGone ? once : text;
    // pi ends when it has to show anything else.
    if (typeof line !== "string" || !line) return;
    // After a `/new` or a `/reload` pi refuses it. Then the name is lost, and only bark's `who` still shows it.
    pi.sendMessage({ customType: "bark", content: line, display: true }, { triggerTurn: false });
  };

  // pi waits for this with the prompt, and shows its user every error.
  const beforePrompt = async () => {
    const prompt = { isGone: false };
    let limit;
    const pause = new Promise((done) => (limit = setTimeout(done, LIMIT)));
    await Promise.race([saysUnread(prompt).catch(() => {}), pause]);
    clearTimeout(limit);
    prompt.isGone = true;
  };

  // A section of the prompt has one text, however often this runs, and goes when nobody gives it any more. pi reads it
  // when it writes the prompt. Now would be too early: before the first turn, pi waits for bark's server after this.
  pi.on("before_agent_start", (event) => {
    const { sections } = event.systemPromptOptions;
    Object.defineProperty(sections, "bark", { configurable: true, enumerable: true, get: instructions });
    // Not for a message that starts a turn, such as bark's own.
    if (event.messageType === "user") return beforePrompt();
  });
  pi.on("session_start", (_event, now) => {
    ctx = now;
    unsure = 0;
    // pi runs a value of `env` that starts with `!`, and puts variables into one with `$`. The id can come from the
    // file of a session that somebody else wrote. Without a plain one, bark takes this for a session of its own.
    const its = ctx.sessionManager.getSessionId();
    const isPlain = typeof its === "string" && /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/.test(its);
    id = isPlain ? its : "";
    pi.registerMcpServer("bark", {
      command: BARK,
      args: ["mcp"],
      env: {
        BARK_CONVERSATION: id,
        BARK_WINDOW: ctx.mode === "tui" ? "true" : "false",
      },
      exposure: "direct",
    });
    if (ctx.mode === "tui") unlook = ctx.ui?.onTerminalInput?.(look);
    end();
    timer = setTimeout(wait, FIRST);
  });
  pi.on("input", (event, now) => {
    if (now.isIdle()) typed = Date.now();
    // Somebody is there, so bark begins anew. An extension that sends a prompt is nobody.
    if (event.source !== "interactive") return;
    // Maybe no turn comes of it, such as when the model has no key.
    if (unsure >= MOST && now.isIdle()) later();
    unsure = 0;
  });
  // While it works nobody waits: what comes then is told when the turn has ended.
  pi.on("agent_start", () => {
    typed = 0;
    // pi may have been started with a prompt. Without a word in a long turn, bark would say that nothing wakes the window.
    if (!ran) wait();
    end();
  });
  // If bark does not know yet that pi had the line, it would say the same again.
  pi.on("agent_settled", () => (unsure && unsure < MOST ? later() : wait()));
  pi.on("session_shutdown", () => {
    ctx = undefined;
    unlook?.();
    end();
  });
}
