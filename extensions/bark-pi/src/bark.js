// bark's part in pi: it gives each session bark's server, and tells the server which session it is for.
// `bark setup pi --write` wrote this file, and `bark setup pi --remove` takes it out again. bark knows its file by
// the whole text, so it leaves one alone that somebody changed.
const BARK = "/the/path/of/bark";

export default function (pi) {
  pi.on("session_start", (_event, ctx) => {
    // pi runs a value of `env` that starts with `!`, and puts variables into one with `$`. The id can come from the
    // file of a session that somebody else wrote. Without a plain one, bark takes this for a session of its own.
    const id = ctx.sessionManager.getSessionId();
    const isPlain = typeof id === "string" && /^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$/.test(id);
    pi.registerMcpServer("bark", {
      command: BARK,
      args: ["mcp"],
      env: {
        BARK_CONVERSATION: isPlain ? id : "",
        BARK_WINDOW: ctx.mode === "tui" ? "true" : "false",
      },
      exposure: "direct",
    });
  });
}
