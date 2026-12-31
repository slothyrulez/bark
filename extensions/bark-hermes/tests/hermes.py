"""A stand-in for what Hermes 1.0.8 gives a plugin, as far as bark's uses it, and for the program `bark-hermes`."""

import contextvars
import importlib.util
import json
import os
import re
import shutil
import sys
import tempfile
import threading
import time
import types
from pathlib import Path

PLUGIN = Path(__file__).parent.parent / "src" / "plugin" / "__init__.py"
# Short is only what a test waits for. What ends something is long, as a slow computer needs its time: a test that is about such an end
# makes it short itself, once all before it has happened.
TIMES = {"VERSION": 1, "LOOK": 0.01, "KEPT": 60, "PAUSE": 0.3, "LIST": 2, "CALL": 20, "ENDS": 5, "PROMPT": 5}

# It writes down how it was started and each line that it got. Files beside its log say what it does. A copy of it also stands
# in for bark when the plugin is tried in the real Hermes.
PROGRAM = r"""#!THE_PYTHON -IS
import json, os, sys, threading, time
LOG = "THE_LOG"
lock = threading.Lock()
has = lambda it: os.path.exists(LOG + "." + it)
def log(**it):
    # At once, as others write there too.
    with lock, open(LOG, "ab", 0) as file: file.write(json.dumps({"pid": os.getpid(), **it}).encode() + b"\n")
def say(**it):
    with lock: print(json.dumps(it), flush=True)
log(start=sys.argv[1:], cwd=os.getcwd(), env=dict(os.environ))
print("a complaint that nobody may see", file=sys.stderr)
version = 2 if has("newer") else 1
if sys.argv[3] == "tools":
    if has("hangs"): time.sleep(60)
    if has("broken"): sys.exit(1)
    names = ["send", "inbox", "ack", "who", "rename"]
    if has("older"):
        say(version=version, instructions="The rule.", tools=[{"name": it, "description": "Does " + it, "input": {"type": "object"}} for it in names])
        sys.exit()
    say(version=version, instructions="The rule.", tools=[{"name": it, "full_name": "full_" + it, "description": "Does " + it, "input": {"type": "object"}, **({"if_unsure": "List again."} if it == "inbox" else {})} for it in names])
    sys.exit()
if has("dies"): sys.exit(1)
say(version=version)
waits, last = False, 0
def mail():
    global waits, last
    while True:
        time.sleep(0.005)
        if waits and has("mail"):
            waits, last = False, last + 1
            line = open(LOG + ".mail").read()
            os.remove(LOG + ".mail")
            say(mail=last, line=line)
threading.Thread(target=mail, daemon=True).start()
def prompt(number):
    # What waits when it is asked. It may take a while to say so.
    its = json.load(open(LOG + ".unread")) if has("unread") else {}
    while has("slow"): time.sleep(0.005)
    say(answer=number, **its)
for line in open(0, encoding="utf-8"):
    got = json.loads(line)
    # As in Rust, where half a character makes the whole line unreadable. bark passes over such a line.
    try: json.dumps(got, ensure_ascii=False).encode()
    except UnicodeEncodeError: continue
    log(got=got)
    if "wait" in got:
        waits = got["wait"] and not has("off")
        if not waits and has("crosses"): say(mail=7, line="crossed")
        if got["wait"] and has("off"): say(off=True)
    if "prompt" in got: threading.Thread(target=prompt, args=(got["prompt"],), daemon=True).start()
    tool = got.get("tool")
    if tool == "who": say(answer=got["call"], text="you are " + os.environ["BARK_CONVERSATION"], news="unknown")
    if tool == "send" and "long" in got["input"]: say(answer=got["call"], text="x" * 3_000_000)
    if tool == "send" and "text" in got["input"]: say(answer=got["call"], text="sent " + got["input"]["text"])
    if tool == "ack": say(answer=got["call"], text="no such message", failed=True)
    if tool == "rename" and has("renames"): say(answer=got["call"], text="renamed")
    elif tool == "rename": sys.exit(1)
    if tool == "inbox" and has("inbox"):
        if open(LOG + ".inbox").read() == "dies": sys.exit(1)
        continue
    if tool == "inbox": print("no JSON"); say(unknown=1); say(answer=99, text="nobody asked"); say(answer=got["call"], text="empty")
# For so long, or until the test takes that away.
if has("lingers"):
    end = time.monotonic() + float(open(LOG + ".lingers").read())
    while has("lingers") and time.monotonic() < end: time.sleep(0.005)
log(end=True)
"""

_key = contextvars.ContextVar("key", default="")
_child = contextvars.ContextVar("child", default=False)
_turn = contextvars.ContextVar("turn", default=None)


def _module(name, **its):
    module = types.ModuleType(name)
    module.__dict__.update(its)
    sys.modules[name] = module


_module("gateway")
_module(
    "gateway.session_context", get_session_env=lambda name, default="": _key.get() if name == "HERMES_SESSION_KEY" else default
)
# Set while the user has stopped what runs.
stopped = threading.Event()
_module("tools")
_module("tools.context", is_interrupted=stopped.is_set)


def until(what, check, limit=10):
    begun = time.monotonic()
    while not (its := check()):
        if time.monotonic() - begun > limit:
            raise AssertionError(f"never: {what}")
        time.sleep(0.005)
    return its


class Hermes:
    """One gateway with bark's plugin in it. It is also the `ctx` that the plugin gets."""

    def __init__(self, **times):
        self.home = Path(os.path.realpath(tempfile.mkdtemp(prefix="bark hermes ")))
        self.log = self.home / "log"
        self.hooks, self.tools, self.sections, self.unloads = {}, {}, {}, []
        self.viewers, self.injected, self.accepts, self.turns = {}, [], True, 0
        self.refuses = None
        # The messages of each session, as its model sees them in each later turn too.
        self.history = {}
        # What happens before `inject_message` comes back.
        self.meanwhile = lambda: None
        (self.home / "bin").mkdir()
        self.program = self.home / "bin" / "bark-hermes"
        self.program.write_text(PROGRAM.replace("THE_PYTHON", sys.executable).replace("THE_LOG", str(self.log)))
        self.program.chmod(0o755)
        self.times = {**TIMES, **times}

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.unload()
        until("the end of all processes", lambda: all(not _runs(it["pid"]) for it in self.lines() if "start" in it))
        shutil.rmtree(self.home)

    def load(self, bark=None, written=repr):
        """The plugin as Hermes loads it, with short times."""
        text = PLUGIN.read_text().replace('"/the/path/of/bark"', written(str(bark or self.home / "bin" / "bark")))
        text = re.sub(r"^([A-Z]+) = [\d_]+(?=  #|$)", lambda it: f"{it[1]} = {self.times[it[1]]}", text, flags=re.M)
        file = self.home / "hermes" / "plugins" / "bark" / "__init__.py"
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text)
        spec = importlib.util.spec_from_file_location("bark_plugin", file)
        self.plugin = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.plugin)
        self.plugin.register(self)
        return self

    def unload(self):
        for unload in self.unloads:
            unload()
        self.hooks, self.tools, self.sections, self.unloads = {}, {}, {}, []

    def ready(self):
        until("the tools", lambda: len(self.tools) == 5)
        return self

    # What Hermes gives a plugin.

    def register_hook(self, name, callback):
        self.hooks[name] = callback

    def register_tool(self, name, toolset, schema, handler):
        if name == self.refuses:
            raise ValueError(name)
        self.tools[name] = {"toolset": toolset, "schema": schema, "handler": handler}

    def register_system_prompt_section(self, id, content):
        self.sections[id] = content

    def on_unload(self, callback):
        self.unloads.append(callback)

    def in_delegated_child(self):
        return _child.get()

    def session_viewers(self):
        turn = _turn.get()
        return self.viewers.get(turn["session"], []) if turn else []

    def session_surface(self):
        return _turn.get()["surface"] if _turn.get() else ""

    def session_cwd(self):
        return str(_turn.get()["cwd"]) if _turn.get() else str(self.home)

    def inject_message(self, content, *, session_key):
        self.injected.append((session_key, content))
        self.meanwhile()
        return self.accepts

    # What happens in it.

    def open(self, session, viewers=1):
        self.viewers[session] = [{"connection_id": str(it)} for it in range(viewers)]

    def turn(self, session, **more):
        return Turn(self, session, **more)

    def finalize(self, session):
        self.hooks["on_session_finalize"](session_id=session, platform="local", reason="new_session")

    def bark(self):
        """What the plugin has made of itself."""
        return self.hooks["pre_llm_call"].__self__

    def folder(self, name):
        (self.home / name).mkdir(exist_ok=True)
        return self.home / name

    # What the stand-in for `bark-hermes` was asked.

    def set(self, name, text=""):
        (self.home / "new").write_text(text)
        (self.home / "new").rename(f"{self.log}.{name}")

    def unset(self, name):
        os.remove(f"{self.log}.{name}")

    def has(self, name):
        return os.path.exists(f"{self.log}.{name}")

    def lines(self):
        # The last one may not be whole yet.
        whole = self.log.read_bytes().split(b"\n")[:-1] if self.log.exists() else []
        return [json.loads(it) for it in whole]

    def started(self):
        return [it["env"]["BARK_CONVERSATION"] for it in self.lines() if "start" in it and it["start"][2] == "session"]

    def got(self, key):
        return [it["got"] for it in self.lines() if key in it.get("got", {})]

    def ended(self):
        return sum("end" in it for it in self.lines())


class Turn:
    """A turn of a session. Hermes calls each hook and each tool in a thread, with the context of the turn."""

    def __init__(self, hermes, session, *, root=None, surface="tui", cwd="web", first=True, child=False, text="a secret"):
        self.hermes, self.session, self.root = hermes, session, root or session
        hermes.turns += 1
        self.id = f"{session}:{hermes.turns}"
        self.context = contextvars.copy_context()
        self.context.run(_key.set, f"agent:main:{session}")
        self.context.run(_child.set, child)
        self.context.run(_turn.set, {"session": session, "surface": surface, "cwd": hermes.folder(cwd)})
        self.first, self.text = first, text
        # What the plugin had to say before the prompt.
        self.context_given = None

    def _run(self, call):
        found = []
        thread = threading.Thread(target=lambda: found.append(self.context.copy().run(call)))
        thread.start()
        thread.join(10)
        return found[0]

    def begin(self):
        hook, history = self.hermes.hooks["pre_llm_call"], self.hermes.history.setdefault(self.session, [])
        said = self._run(
            lambda: hook(
                session_id=self.session,
                turn_id=self.id,
                is_first_turn=self.first,
                user_message=self.text,
                conversation_history=list(history),
            )
        )
        # Anything else that it gives back would do something else, such as end the turn.
        if said is not None:
            assert list(said) == ["context"] and said["context"], said
            self.context_given = said["context"]
        history.append(f"{self.text}\n\n{self.context_given}" if said else self.text)
        return self

    def call(self, tool, **input):
        def run():
            self.hermes.hooks["pre_tool_call"](
                session_id=self.session, conversation_id=self.root, turn_id=self.id, tool_name=tool
            )
            return self.hermes.tools[f"full_{tool}"]["handler"](input, session_id=self.session, task_id="t")

        return self._run(run)

    def end(self):
        hook = self.hermes.hooks["on_session_end"]
        self._run(lambda: hook(session_id=self.session, conversation_id=self.root, turn_id=self.id, interrupted=False))
        return self


def _runs(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    return True
