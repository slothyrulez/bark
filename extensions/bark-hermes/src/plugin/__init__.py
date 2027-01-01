"""bark's part in Hermes. It gives Hermes the tools of bark, and each conversation a process of bark's own, which has the
mailbox. While somebody looks at a conversation that is idle, that process waits for mail, and a turn starts when some comes.
A prompt of the user takes along what waits by then.
`bark-hermes setup --write --no-wake` turns that off. `bark setup hermes --write` wrote this file, and
`bark setup hermes --remove` takes it out again.

Hermes loads it in the gateway, where all turns run, and in each window, where none does. It waits for a hook, and a hook may
come from any thread. So nothing here waits for bark but a call of a tool, and a prompt for a second.

Whatever raises in here may cost one call or one wake, but never the conversation, nor another one.
"""

import contextvars
import json
import logging
import os
import queue
import re
import subprocess
import sys
import threading
import time
import types


def _whole(text):
    """Puts the two halves of a character together, as JSON may write one. Half of one alone is replaced: bark could not read
    a line with that."""
    return text.encode("utf-16-le", "surrogatepass").decode("utf-16-le", "replace")


# Setup writes the path as JSON. Python reads that as the same text, but for a character that JSON writes in two halves.
BARK = _whole("/the/path/of/bark")
# The folder of Hermes that this lies in, also when that is the one of a profile. `setup` keeps there whether bark may wake.
HERMES = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

# Of the lines between this file and `bark-hermes`. Each side says it first.
VERSION = 1

# In seconds. How often it looks what has changed.
LOOK = 1
# How long a conversation that nobody looks at keeps its process after its last turn.
KEPT = 600
# Before it tries again what failed, so that nothing that is wrong becomes a loop.
PAUSE = 60
# How long bark may take to say which tools it has.
LIST = 10
# How long a call may take, and how often it looks whether the user has stopped it.
CALL = 120
STOPS = 0.5
# How long a prompt of the user waits for what bark has to say before it.
PROMPT = 1
# How long the next process of a conversation waits for the end of the last one. That takes up to 10 seconds, unless it hangs.
ENDS = 12

# Which conversations are woken: a turn costs, and `hermes chat` would not show it, nor a question for permission in it.
WOKEN = ("tui", "acp")

# It becomes a part of the environment of a program, and names a mailbox.
PLAIN = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,99}")

NOT_PLAIN = "bark cannot use the id of this conversation. Nothing was done."
NOT_DONE = "bark does not start. Nothing was done. Ask your user to run `bark report`."
NOT_CERTAIN = "bark has ended. It is not certain whether this was done."
OTHER_VERSION = (
    "bark and its plugin in Hermes are of different releases. Nothing was done. "
    "Ask your user to run `bark setup hermes --write` and then to start Hermes again."
)
LATE = "bark did not answer in time. It is not certain whether this was done."
# After these, a tool may have a sentence of its own.
UNSURE = (NOT_CERTAIN, LATE)
NOT_BEGUN = "bark was not ready in time. Nothing was done."
NO_FOLDER = "bark does not start: {} is not there, or is no folder, and this conversation works in it. Nothing was done."

# The environment of the gateway holds the keys of the user. bark needs none of them.
HANDED_ON = ("HOME", "USER", "LOGNAME", "PATH", "TMPDIR", "LANG")
HANDED_ON_ALL = ("BARK_", "XDG_", "LC_")


def register(ctx):
    bark = Bark(ctx)
    ctx.on_unload(bark.end)
    ctx.register_hook("pre_llm_call", bark.turn_begins)
    ctx.register_hook("pre_tool_call", bark.tool_is_called)
    ctx.register_hook("on_session_end", bark.turn_ends)
    ctx.register_hook("on_session_finalize", bark.is_finalized)
    _thread(bark.offers)
    _thread(bark.looks)


def _thread(run, *its):
    threading.Thread(target=run, args=its, name="bark", daemon=True).start()


def _processes():
    """The last process of each conversation, by its id. It may run on for a while after its conversation has ended, also when
    Hermes has loaded this file anew meanwhile: then it throws away all that was in the old copy. So they are not in here, and
    another release of this file may find them. It uses of each only `ended`."""
    its = types.ModuleType("bark_processes")
    its.lock, its.last = threading.Lock(), {}
    return sys.modules.setdefault(its.__name__, its)


def _program():
    """Next to bark, or next to the real file when bark is a link."""
    beside = os.path.join(os.path.dirname(BARK), "bark-hermes")
    return beside if os.path.exists(beside) else os.path.join(os.path.dirname(os.path.realpath(BARK)), "bark-hermes")


def _is_stopped():
    """Whether the user has stopped the call that runs in this thread."""
    try:
        # From the inside of Hermes, as it is in 1.0.8. `ctx` has `tool_interrupted` for it only in what comes after that.
        from tools.context import is_interrupted

        return bool(is_interrupted())
    except Exception:
        return False


def _environment(**more):
    # Hermes changes them meanwhile, in other threads. One that is gone by now is left out.
    names = [name for name in list(os.environ) if name in HANDED_ON or name.startswith(HANDED_ON_ALL)]
    its = {name: value for name in names if (value := os.environ.get(name)) is not None}
    return {**its, "HERMES_HOME": HERMES, **more}


def _line(its):
    return _whole(json.dumps(its, ensure_ascii=False) + "\n")


class Turn:
    """What only a turn knows of its session. Its context stays good for asking who looks at the session."""

    def __init__(self, ctx, id):
        # `ctx` does not have the key. Hermes 1.0.8 names this among what a plugin may import. Without it nothing could be
        # woken: then this raises, Hermes says so in its log, and `who` says that nothing wakes the session.
        from gateway.session_context import get_session_env

        self.id = id
        self.context = contextvars.copy_context()
        self.key = get_session_env("HERMES_SESSION_KEY", "")
        # Not whether bark may: its user can turn that off.
        self.can_be_woken = ctx.session_surface() in WOKEN
        # Whether a line of bark's began it, or may have.
        self.is_barks = False
        self.folder = ctx.session_cwd()


class Child:
    """A process of a conversation, from before it runs until it has ended."""

    def __init__(self):
        self.lines = queue.SimpleQueue()
        self.ended = threading.Event()
        self.runs = None
        # The calls that it got.
        self.got = set()


class Prompt:
    """What bark was asked before a prompt, and says to that."""

    def __init__(self, unsaid):
        self.ended = threading.Event()
        self.text = None
        # It did not wait any longer. What is said only once then goes to the others of its kind.
        self.is_gone = False
        self.unsaid = unsaid


class Conversation:
    """One mailbox. Hermes gives a session a new id when it compresses it, and one to each subagent. The conversation stays."""

    def __init__(self, id):
        self.id = id
        self.turn = None
        self.turns = set()
        self.child = None
        self.calls = {}
        self.prompts = {}
        # What bark says only once and what came too late for its prompt.
        self.unsaid = []
        # Of a call or a prompt.
        self.last = 0
        # Whether Hermes is getting a line of which bark has not heard yet.
        self.tells = False
        self.waits = self.is_off = False
        self.used = time.monotonic()
        self.started = self.told = None

    def write(self, **line):
        # What cannot be written raises here, and not in the thread that writes for all calls.
        if self.child:
            self.child.lines.put((line.get("call"), _line(line)))

    def forgets(self):
        """What it kept, and what is still to come of the prompts until now: its name may be another one."""
        self.unsaid.clear()
        self.unsaid = []

    def is_paused(self, since):
        return since is not None and time.monotonic() - since < PAUSE


class Bark:
    def __init__(self, ctx):
        self.ctx = ctx
        self.over = threading.Event()
        # For all that is below, and for what is in a conversation. Nobody asks Hermes or waits for bark while holding it.
        self.lock = threading.Lock()
        self.conversations = {}
        self.processes = _processes()
        # By the id of a session: its conversation, and the last turn of one whose conversation is not known yet.
        self.roots = {}
        self.unknown = {}
        # The lines that Hermes has got from here. By them a turn is known that came from one: Hermes does not say so.
        self.given = set()
        # What the log of Hermes has from here.
        self.warned = set()

    # What Hermes says.

    def turn_begins(self, session_id="", turn_id="", is_first_turn=False, user_message="", **_):
        if self.ctx.in_delegated_child():
            return
        turn = Turn(self.ctx, turn_id)
        is_seen = bool(self.ctx.session_viewers())
        with self.lock:
            turn.is_barks = any(line in str(user_message) for line in self.given)
            # One that goes on may have been compressed. Hermes names its conversation with the first tool, or at the end.
            if is_first_turn:
                self.roots.setdefault(session_id, session_id)
            if session_id not in self.roots:
                self.unknown[session_id] = turn
                return
            its = self._goes_on(self.roots[session_id], turn)
            # Before it may get a process: one that has just begun has no mailbox yet.
            prompt = None if turn.is_barks else self._asks(its)
            self._starts_if_seen(its, is_seen)
        return self._says(prompt) if prompt else None

    def _asks(self, its):
        # One that still waits for the end of the last one would not answer in time.
        if not its.child or not its.child.runs:
            return None
        its.last += 1
        its.prompts[its.last] = prompt = Prompt(its.unsaid)
        its.write(prompt=its.last)
        return prompt

    def _says(self, prompt):
        """Hermes puts it below the prompt, for the model alone, and keeps it there. It starts no turn and no request."""
        prompt.ended.wait(PROMPT)
        with self.lock:
            prompt.is_gone = True
            lines = [*prompt.unsaid, *([prompt.text] if prompt.text else [])]
            prompt.unsaid.clear()
        return {"context": "\n".join(lines)} if lines else None

    def tool_is_called(self, session_id="", conversation_id="", **_):
        with self.lock:
            self._learns(session_id, conversation_id)

    def turn_ends(self, session_id="", conversation_id="", turn_id="", **_):
        with self.lock:
            self._learns(session_id, conversation_id)
            its = self.conversations.get(self.roots.get(session_id))
            if its and turn_id in its.turns:
                its.turns.discard(turn_id)
                its.used = time.monotonic()

    def is_finalized(self, session_id="", **_):
        with self.lock:
            self.unknown.pop(session_id, None)
            self._end(self.conversations.get(self.roots.pop(session_id, session_id)))

    def _learns(self, session, conversation):
        if conversation:
            self.roots[session] = conversation
            if turn := self.unknown.pop(session, None):
                self._goes_on(conversation, turn)

    def _goes_on(self, id, turn):
        its = self._conversation(id)
        its.turn = turn
        its.turns.add(turn.id)
        # The turn that bark started has come.
        its.told = None
        # Its user may have turned waking on again.
        its.is_off = False
        # Also when nothing waits: bark gives up on a session that does not take its lines, until it has a turn of another's.
        self._wait(its, False, is_turn=not turn.is_barks)
        return its

    def _conversation(self, id):
        if id not in self.conversations:
            self.conversations[id] = Conversation(id)
        return self.conversations[id]

    # The process of a conversation.

    def _starts_if_seen(self, its, is_seen):
        if is_seen and not its.child and not its.is_paused(its.started):
            self._start(its, True)

    def _start(self, its, is_seen, folder=None):
        if self.over.is_set() or not PLAIN.fullmatch(its.id):
            return
        its.started = time.monotonic()
        folder = its.turn.folder if its.turn else folder
        environment = _environment(BARK_CONVERSATION=its.id, BARK_WINDOW="true" if is_seen else "false")
        # What the one before was told, and did not answer, is over.
        its.waits = its.is_off = its.tells = False
        its.forgets()
        its.child = child = Child()
        # Others hear at once when nothing will wake this one. That holds until it waits for the first time.
        its.write(version=VERSION, wakes=bool(is_seen and its.turn and its.turn.can_be_woken))
        with self.processes.lock:
            old, self.processes.last[its.id] = self.processes.last.get(its.id), child
        try:
            _thread(self._runs, its, child, old, folder or None, environment)
        except RuntimeError:
            # There are too many. Nobody would ever say that this one has ended, and the old one may still run.
            with self.processes.lock:
                if old:
                    self.processes.last[its.id] = old
                else:
                    del self.processes.last[its.id]
            child.ended.set()
            self._gone(its, NOT_DONE)

    def _end(self, its):
        if not its:
            return
        self.conversations.pop(its.id, None)
        self._gone(its)

    def _gone(self, its, words=NOT_CERTAIN):
        if its.child:
            its.child.lines.put(None)
        its.child = None
        for answer in its.calls.values():
            answer.put((words, True))
        its.calls.clear()
        for prompt in its.prompts.values():
            prompt.ended.set()
        its.prompts.clear()

    def _runs(self, its, child, old, folder, environment):
        try:
            self._lives(its, child, old, folder, environment)
        finally:
            # Always, as each later process of this conversation waits for this one.
            with self.processes.lock:
                if self.processes.last.get(its.id) is child:
                    del self.processes.last[its.id]
            child.ended.set()

    def _lives(self, its, child, old, folder, environment):
        # For a fault in here.
        words = NOT_CERTAIN
        try:
            # While the old one has the mailbox, a new one may get another, and mail for that would never be read. bark gives the new one
            # the mailbox of one that hangs, but an older bark does not, nor one that runs outside of the container that Hermes is in.
            if old:
                old.ended.wait(ENDS)
            # It may have been ended before it began.
            if its.child is child:
                words = self._run(its, child, folder, environment)
        finally:
            with self.lock:
                if its.child is child:
                    self._gone(its, words)
            if child.runs:
                child.runs.wait()

    def _run(self, its, child, folder, environment):
        """Until it says no more. Gives the words for the calls that have no answer then."""
        # No other folder takes its place: the folder decides about the mailbox.
        if folder and not os.path.isdir(folder):
            return NO_FOLDER.format(folder)
        try:
            child.runs = subprocess.Popen(
                [_program(), "--bark", BARK, "session"],
                cwd=folder,
                env=environment,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                encoding="utf-8",
                errors="replace",
            )
        except OSError:
            return NOT_DONE
        try:
            _thread(self._writes, its, child)
        except RuntimeError:
            # It has not got a line, and ends without one.
            child.runs.stdin.close()
            return NOT_DONE
        return self._reads(its, child)

    def _writes(self, its, child):
        input = child.runs.stdin
        try:
            while (next := child.lines.get()) is not None:
                call, line = next
                with self.lock:
                    # After its end it hears nothing more, also not its first line, without which it asks for no mailbox. If it was
                    # slow to start, the next one may be there already, and bark would take this one for the newer of the two.
                    if its.child is not child:
                        continue
                    if call:
                        # It was taken back.
                        if call not in its.calls:
                            continue
                        child.got.add(call)
                input.write(line)
                input.flush()
        except OSError:
            pass
        finally:
            try:
                input.close()
            except OSError:
                pass

    def _reads(self, its, child):
        """Until it ends. Gives the words for the calls that have no answer then."""
        is_first = True
        with child.runs.stdout as lines:
            # Of any length: Hermes itself says so when it shortens what a tool gives back.
            for line in lines:
                try:
                    said = json.loads(line)
                except ValueError:
                    said = None
                if is_first and not (isinstance(said, dict) and said.get("version") == VERSION):
                    return OTHER_VERSION
                is_first = False
                if isinstance(said, dict):
                    self._hears(its, child, said)
        return NOT_CERTAIN

    def _hears(self, its, child, said):
        with self.lock:
            if its.child is not child:
                return
            if "off" in said:
                its.is_off = True
                its.waits = False
            if answer := its.calls.pop(said.get("answer"), None):
                answer.put((str(said.get("text", "")), bool(said.get("failed"))))
            if prompt := its.prompts.pop(said.get("answer"), None):
                # What waits is asked anew at the next prompt.
                text = said.get("once" if prompt.is_gone else "text")
                if text and isinstance(text, str):
                    if prompt.is_gone:
                        prompt.unsaid.append(text)
                    prompt.text = text
                prompt.ended.set()
            # Without `waits` the mail has crossed with the word to stop. Then nobody was told, and the next wait gets it again.
            if "mail" not in said or not its.waits:
                return
            its.waits = False
            its.tells = True
            its.told = time.monotonic()
            key, line = its.turn.key, str(said.get("line", ""))
            self.given.add(line)
        try:
            is_told = self.ctx.inject_message(line, session_key=key)
        except Exception:
            is_told = False
        with self.lock:
            its.tells = False
            its.write(told=said["mail"], **({} if is_told else {"failed": True}))

    def _wait(self, its, waits, is_turn=False):
        if its.child and (its.waits != waits or is_turn):
            its.waits = waits
            its.write(wait=waits, **({"turn": True} if is_turn else {}))

    # What it does by itself.

    def looks(self):
        while not self.over.wait(LOOK):
            with self.lock:
                all = [(its, its.turn) for its in self.conversations.values()]
            for its, turn in all:
                is_seen = self._is_seen(turn)
                try:
                    with self.lock:
                        if self.conversations.get(its.id) is its:
                            self._look(its, is_seen)
                except Exception as error:
                    self._warns("bark could not look after a conversation: %s", type(error).__name__)

    def _warns(self, text, what):
        """In the log of Hermes, but not each time anew."""
        if (text, what) not in self.warned:
            self.warned.add((text, what))
            logging.getLogger(__name__).warning(text, what)

    def _is_seen(self, turn):
        try:
            return bool(turn and turn.context.copy().run(self.ctx.session_viewers))
        except Exception:
            return False

    def _look(self, its, is_seen):
        if is_seen or its.turns or its.calls:
            its.used = time.monotonic()
        if time.monotonic() - its.used > KEPT:
            return self._end(its)
        self._starts_if_seen(its, is_seen)
        is_idle = not its.turns and not its.is_off and not its.tells and not its.is_paused(its.told)
        self._wait(its, is_seen and is_idle and its.turn.can_be_woken)

    def offers(self):
        while not self.over.is_set():
            try:
                its = subprocess.run(
                    [_program(), "--bark", BARK, "tools"],
                    cwd="/",
                    env=_environment(BARK_CONVERSATION=""),
                    stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.DEVNULL,
                    timeout=LIST,
                    check=True,
                )
                its = json.loads(its.stdout)
                if its["version"] != VERSION:
                    raise ValueError(OTHER_VERSION)
                instructions = its["instructions"]
                tools = [
                    (it["name"], it.get("if_unsure"), {"name": it["full_name"], "description": it["description"], "parameters": it["input"]})
                    for it in its["tools"]
                ]
            except Exception as error:
                # Of a word that is missing the error says only which.
                self._warns("bark's tools are missing: %s", OTHER_VERSION if isinstance(error, KeyError) else str(error))
                self.over.wait(PAUSE)
                continue
            try:
                self.ctx.register_system_prompt_section("bark", instructions)
            except Exception as error:
                self._warns("Hermes does not take bark's instructions: %s", str(error))
            for tool, if_unsure, schema in tools:
                try:
                    self.ctx.register_tool(name=schema["name"], toolset="bark", schema=schema, handler=self._handler(tool, if_unsure))
                except Exception as error:
                    self._warns("Hermes does not take a tool of bark: %s", str(error))
            return

    def _handler(self, tool, if_unsure):
        def call(args, session_id="", **_):
            text, is_failed = self.call(tool, args, session_id)
            if if_unsure and is_failed and text in UNSURE:
                text += f" {if_unsure}"
            return json.dumps({"error": text}, ensure_ascii=False) if is_failed else text

        return call

    def call(self, tool, input, session_id):
        answer = queue.SimpleQueue()
        # Only for a plugin that was loaded in the middle of a turn. Otherwise the turn has said it.
        folder = self.ctx.session_cwd()
        with self.lock:
            id = self.roots.get(session_id, session_id)
            if not PLAIN.fullmatch(id):
                return NOT_PLAIN, True
            its = self._conversation(id)
            its.used = time.monotonic()
            if not its.child:
                self._start(its, False, folder)
            if not its.child:
                return NOT_DONE, True
            its.last += 1
            number = its.last
            its.write(call=number, tool=tool, input=input)
            its.calls[number] = answer
            child = its.child
        text, is_failed = self._answer(its, child, number, answer)
        if tool == "rename" and (not is_failed or text in UNSURE):
            with self.lock:
                its.forgets()
        return text, is_failed

    def _answer(self, its, child, number, answer):
        end = time.monotonic() + CALL
        while (left := end - time.monotonic()) > 0 and not _is_stopped():
            try:
                return answer.get(timeout=min(left, STOPS))
            except queue.Empty:
                pass
        with self.lock:
            if its.calls.pop(number, None):
                if number not in child.got:
                    return NOT_BEGUN, True
                its.write(cancel=number)
                return LATE, True
        # It came just now.
        return answer.get()

    def end(self):
        self.over.set()
        with self.lock:
            for its in list(self.conversations.values()):
                self._end(its)
