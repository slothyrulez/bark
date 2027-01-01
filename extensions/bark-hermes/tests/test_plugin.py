"""bark's part in Hermes. `plugin.rs` runs these. By hand: `python3 -m unittest test_plugin` in this folder."""

import json
import os
import shutil
import subprocess
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from unittest.mock import patch

from hermes import PLUGIN, Hermes, stopped, until


def later(times=12):
    time.sleep(0.01 * times)


class Tools(unittest.TestCase):
    # `bark-hermes` says what they are called in Hermes, and a call has the short name.
    def test_the_tools_of_bark_are_there_with_the_rule_about_messages(self):
        with Hermes().load().ready() as hermes:
            self.assertEqual(list(hermes.tools), [f"full_{it}" for it in ["send", "inbox", "ack", "who", "rename"]])
            who = hermes.tools["full_who"]
            schema = {"name": "full_who", "description": "Does who", "parameters": {"type": "object"}}
            self.assertEqual((who["toolset"], who["schema"]), ("bark", schema))
            self.assertEqual(hermes.sections, {"bark": "The rule."})
            self.assertEqual(hermes.started(), [])

    def test_hermes_does_not_wait_for_bark_also_when_that_hangs(self):
        with Hermes(LIST=2, PAUSE=60) as hermes, self.assertLogs(level="WARNING") as logs:
            hermes.set("hangs")
            begun = time.monotonic()
            hermes.load()
            self.assertLess(time.monotonic() - begun, 1.5)
            until("the end of the try", lambda: logs.output)
            self.assertIn("timed out", logs.output[0])
            self.assertEqual(hermes.tools, {})

    def test_the_tools_come_once_bark_works(self):
        with Hermes() as hermes:
            hermes.set("broken")
            hermes.load()
            until("a try", lambda: hermes.lines())
            later(5)
            self.assertEqual(hermes.tools, {})
            hermes.unset("broken")
            hermes.ready()

    def test_it_says_once_in_the_log_that_bark_is_missing(self):
        with Hermes(PAUSE=0.02) as hermes, self.assertLogs(level="WARNING") as logs:
            program = hermes.program.rename(hermes.home / "aside")
            hermes.load()
            until("the word", lambda: logs.output)
            later(30)
            self.assertEqual(len(logs.output), 1, logs.output)
            hermes.set("broken")
            program.rename(hermes.program)
            until("another word", lambda: len(logs.output) == 2)
            hermes.unset("broken")
            hermes.ready()

    def test_those_of_another_release_are_not_offered(self):
        for release in ["newer", "older"]:
            with self.subTest(release), Hermes() as hermes, self.assertLogs(level="WARNING") as logs:
                hermes.set(release)
                hermes.load()
                until("the word", lambda: logs.output)
                self.assertIn("different releases", logs.output[0])
                self.assertEqual(hermes.tools, {})

    def test_when_bark_is_gone_nothing_breaks(self):
        with Hermes() as hermes:
            hermes.program.unlink()
            hermes.load().open("a")
            hermes.turn("a").begin().end()
            self.assertEqual(hermes.tools, {})

    def test_the_program_is_found_beside_the_real_file_when_bark_is_a_link(self):
        with Hermes() as hermes:
            (hermes.home / "bin" / "bark").write_text("")
            link = hermes.folder("links") / "bark"
            link.symlink_to(hermes.home / "bin" / "bark")
            hermes.load(link).ready()


class Conversations(unittest.TestCase):
    def test_each_conversation_has_a_process_of_its_own_in_its_folder(self):
        with Hermes().load().ready() as hermes:
            a, b = hermes.turn("a", cwd="one").begin(), hermes.turn("b", cwd="two").begin()
            self.assertEqual([a.call("who"), b.call("who"), a.call("who")], ["you are a", "you are b", "you are a"])
            self.assertEqual(hermes.started(), ["a", "b"])
            start = next(it for it in hermes.lines() if it.get("env", {}).get("BARK_CONVERSATION") == "a")
            self.assertEqual(start["start"], ["--bark", str(hermes.home / "bin" / "bark"), "session"])
            self.assertEqual(start["cwd"], str(hermes.folder("one")))

    def test_one_that_a_window_shows_has_its_mailbox_with_its_first_turn(self):
        with Hermes().load().ready() as hermes:
            hermes.open("a")
            hermes.turn("a").begin()
            until("the start", hermes.started)
            self.assertEqual(hermes.lines()[1]["env"]["BARK_WINDOW"], "true")

    def test_one_without_a_window_has_it_with_its_first_call(self):
        with Hermes().load().ready() as hermes:
            turn = hermes.turn("a", surface="telegram").begin()
            later()
            self.assertEqual(hermes.started(), [])
            turn.call("who")
            self.assertEqual(hermes.lines()[1]["env"]["BARK_WINDOW"], "false")

    def test_a_plugin_that_came_in_the_middle_of_a_turn_knows_the_folder_too(self):
        with Hermes().load().ready() as hermes:
            hermes.turn("a", cwd="one").call("who")
            self.assertEqual(hermes.lines()[1]["cwd"], str(hermes.folder("one")))

    def test_a_subagent_uses_the_mailbox_of_its_conversation(self):
        with Hermes().load().ready() as hermes:
            hermes.open("a")
            hermes.turn("a").begin()
            child = hermes.turn("child", root="a", child=True).begin()
            self.assertEqual(child.call("who"), "you are a")
            child.end()
            self.assertEqual(hermes.started(), ["a"])

    def test_after_a_compression_it_is_the_same_mailbox(self):
        with Hermes().load().ready() as hermes:
            hermes.open("a2")
            turn = hermes.turn("a2", root="a", first=False).begin()
            later()
            self.assertEqual(hermes.started(), [])
            turn.end()
            until("the start", hermes.started)
            self.assertEqual(hermes.turn("a2", root="a", first=False).begin().call("who"), "you are a")
            self.assertEqual(hermes.started(), ["a"])

    # `setup` writes there whether bark may wake. The gateway names its folder in a variable, or follows a profile.
    def test_bark_hears_in_which_folder_of_hermes_the_plugin_lies(self):
        with patch.dict(os.environ, HERMES_HOME="/of/another/profile"), Hermes().load().ready() as hermes:
            hermes.open("a")
            hermes.turn("a").begin().call("who")
            for start in (it["env"] for it in hermes.lines() if "start" in it):
                self.assertEqual(start["HERMES_HOME"], str(hermes.home / "hermes"))

    # `setup` writes a sign that a terminal would not show as JSON does, in two halves.
    def test_it_finds_a_bark_whose_path_is_written_in_halves(self):
        with Hermes() as hermes:
            folder = hermes.folder("a\U000e0041b")
            shutil.copy2(hermes.program, folder / "bark-hermes")
            hermes.load(bark=folder / "bark", written=json.dumps)
            hermes.ready()

    def test_keys_and_other_secrets_of_hermes_are_not_handed_on(self):
        import os

        os.environ["OPENAI_API_KEY"] = "secret"
        os.environ["BARK_DATA"] = "kept"
        try:
            with Hermes().load().ready() as hermes:
                hermes.turn("a").call("who")
                for start in (it["env"] for it in hermes.lines() if "start" in it):
                    self.assertNotIn("OPENAI_API_KEY", start)
                    self.assertEqual((start["BARK_DATA"], start["PATH"]), ("kept", os.environ["PATH"]))
        finally:
            del os.environ["OPENAI_API_KEY"], os.environ["BARK_DATA"]

    def test_an_id_that_is_not_plain_starts_nothing(self):
        with Hermes().load().ready() as hermes:
            for id in ["-a", "a b", "a\nb", "a/b", "", "a" * 101]:
                self.assertIn("the id", json.loads(hermes.turn(id).call("who"))["error"])
            self.assertEqual(hermes.started(), [])


class Calls(unittest.TestCase):
    def test_a_call_that_bark_refuses_is_an_error(self):
        with Hermes().load().ready() as hermes:
            self.assertEqual(json.loads(hermes.turn("a").call("ack")), {"error": "no such message"})

    def test_lines_that_it_does_not_know_are_ignored(self):
        with Hermes().load().ready() as hermes:
            self.assertEqual(hermes.turn("a").call("inbox", after=3), "empty")
            self.assertEqual(hermes.got("call"), [{"call": 1, "tool": "inbox", "input": {"after": 3}}])

    def test_when_bark_ends_in_a_call_it_says_that_it_is_not_certain_and_the_next_one_works(self):
        with Hermes().load().ready() as hermes:
            turn = hermes.turn("a")
            self.assertIn("not certain", json.loads(turn.call("rename"))["error"])
            self.assertEqual(turn.call("who"), "you are a")

    def test_each_side_says_its_version_first(self):
        with Hermes().load().ready() as hermes:
            hermes.turn("a").call("who")
            got = [it["got"] for it in hermes.lines() if "got" in it]
            self.assertEqual(got[0]["version"], 1)

    def test_half_a_character_does_not_make_the_call_unreadable(self):
        with Hermes().load().ready() as hermes:
            said = hermes.turn("a").call("send", text="half \ud83d, whole \U0001f600, in two \ud83d\ude00, line\u2028end\n")
            self.assertEqual(said, "sent half \ufffd, whole \U0001f600, in two \U0001f600, line\u2028end\n")

    def test_with_bark_of_another_release_it_says_so_and_does_nothing(self):
        with Hermes().load().ready() as hermes:
            hermes.set("newer")
            self.assertIn("different releases", json.loads(hermes.turn("a").call("inbox"))["error"])

    def test_a_long_answer_comes_whole(self):
        with Hermes().load().ready() as hermes:
            self.assertEqual(len(hermes.turn("a").call("send", long=True)), 3_000_000)

    def test_when_bark_does_not_start_nothing_was_done(self):
        with Hermes().load().ready() as hermes:
            hermes.program.unlink()
            self.assertIn("Nothing was done", json.loads(hermes.turn("a").call("who"))["error"])

    def test_a_call_without_an_answer_ends_and_is_cancelled(self):
        with Hermes().load().ready() as hermes:
            hermes.turn("a").call("who")
            hermes.plugin.CALL = 0.4
            self.assertIn("not certain", json.loads(hermes.turn("a").call("send"))["error"])
            self.assertEqual(until("the cancel", lambda: hermes.got("cancel")), [{"cancel": 2}])

    def test_a_call_that_the_user_stops_ends_and_is_cancelled(self):
        with Hermes().load().ready() as hermes:
            hermes.turn("a").call("who")
            self.addCleanup(stopped.clear)

            def stops():
                until("the call", lambda: len(hermes.got("call")) == 2)
                stopped.set()

            threading.Thread(target=stops).start()
            self.assertIn("not certain", json.loads(hermes.turn("a").call("send"))["error"])
            self.assertEqual(until("the cancel", lambda: hermes.got("cancel")), [{"cancel": 2}])

    # Otherwise it would be sent long after the user has stopped it.
    def test_a_call_that_ends_before_bark_got_it_is_never_done(self):
        for what, limit in [("the user", 20), ("the limit", 0.4)]:
            with self.subTest(what), Hermes().load().ready() as hermes:
                self.addCleanup(stopped.clear)
                hermes.set("lingers", "60")
                hermes.turn("a").call("who")
                hermes.finalize("a")
                hermes.plugin.CALL = limit
                if what == "the user":
                    threading.Timer(0.3, stopped.set).start()
                said = json.loads(hermes.turn("a").call("send", text="hello"))["error"]
                self.assertEqual((hermes.ended(), "Nothing was done" in said), (0, True), said)
                stopped.clear()
                hermes.plugin.CALL = 20
                hermes.unset("lingers")
                self.assertEqual(hermes.turn("a").call("who"), "you are a")
                self.assertEqual([it["tool"] for it in hermes.got("call")], ["who", "who"])
                self.assertEqual(hermes.got("cancel"), [])

    # bark may have listed the mail by then, and announces only what is new.
    def test_an_inbox_without_an_answer_is_to_be_listed_again(self):
        with Hermes().load().ready() as hermes:
            turn = hermes.turn("a")
            for what, why in [("hangs", "in time"), ("dies", "has ended")]:
                with self.subTest(what):
                    turn.call("who")
                    hermes.set("inbox", what)
                    hermes.plugin.CALL = 0.4 if what == "hangs" else 20
                    said = json.loads(turn.call("inbox"))["error"]
                    self.assertIn(why, said)
                    self.assertTrue(said.endswith(" List again."), said)
                    hermes.unset("inbox")
            self.assertEqual(turn.call("inbox"), "empty")
            # Neither what is certain nor another tool.
            hermes.plugin.CALL = 0.4
            self.assertNotIn("List again", json.loads(turn.call("rename"))["error"])
            hermes.plugin.CALL = 20
            other = hermes.turn("b", cwd="gone")
            hermes.folder("gone").rmdir()
            said = json.loads(other.call("inbox"))["error"]
            self.assertIn("Nothing was done", said)
            self.assertNotIn("List again", said)

    # The folder decides about the mailbox, so no other one takes its place.
    def test_when_the_folder_of_the_conversation_is_missing_it_says_so(self):
        with Hermes().load().ready() as hermes:
            turn = hermes.turn("a", cwd="gone")
            hermes.folder("gone").rmdir()
            said = json.loads(turn.call("who"))["error"]
            self.assertIn(str(hermes.home / "gone"), said)
            self.assertIn("Nothing was done", said)
            self.assertNotIn("bark report", said)
            self.assertEqual(hermes.started(), [])
            hermes.folder("gone")
            self.assertEqual(turn.call("who"), "you are a")

    # A fault of this file that nobody knows of. It costs that call, and not the conversation.
    def test_a_fault_while_it_reads_ends_the_process_and_the_next_call_works(self):
        with Hermes(CALL=5).load().ready() as hermes, patch("threading.excepthook") as seen:
            turn = hermes.turn("a")
            with patch.object(hermes.plugin.Bark, "_hears", side_effect=ValueError):
                self.assertIn("not certain", json.loads(turn.call("who"))["error"])
            self.assertEqual(turn.call("who"), "you are a")
            until("the word about it", lambda: seen.call_count == 1)
            self.assertEqual(hermes.started(), ["a", "a"])


class Waking(unittest.TestCase):
    def idle(self, hermes, session="a", **more):
        hermes.open(session)
        turn = hermes.turn(session, **more).begin()
        until("the start", hermes.started)
        return turn.end()

    def test_mail_starts_a_turn_in_the_idle_conversation_and_bark_hears_of_it(self):
        with Hermes().load().ready() as hermes:
            self.idle(hermes)
            until("the wait", lambda: {"wait": True} in hermes.got("wait"))
            hermes.set("mail", "bark: mail")
            self.assertEqual(until("the word", lambda: hermes.got("told")), [{"told": 1}])
            self.assertEqual(hermes.injected, [("agent:main:a", "bark: mail")])

    def test_a_line_that_hermes_does_not_take_was_not_told(self):
        with Hermes(PAUSE=60).load().ready() as hermes:
            hermes.accepts = False
            self.idle(hermes)
            hermes.set("mail", "bark: mail")
            self.assertEqual(until("the word", lambda: hermes.got("told")), [{"told": 1, "failed": True}])
            later()
            self.assertEqual(len(hermes.got("wait")), 1)
            hermes.plugin.PAUSE = 0
            until("the next try", lambda: len(hermes.got("wait")) == 2)

    def test_when_hermes_fails_over_a_line_it_was_not_told_either(self):
        def fails():
            raise RuntimeError

        with Hermes(PAUSE=60).load().ready() as hermes:
            hermes.meanwhile = fails
            self.idle(hermes)
            hermes.set("mail", "bark: mail")
            self.assertEqual(until("the word", lambda: hermes.got("told")), [{"told": 1, "failed": True}])
            self.assertEqual(hermes.turn("a").begin().call("who"), "you are a")
            self.assertEqual(hermes.started(), ["a"])

    def test_it_waits_only_between_turns(self):
        with Hermes().load().ready() as hermes:
            self.idle(hermes)
            until("the wait", lambda: hermes.got("wait") == [{"wait": True}])
            turn = hermes.turn("a").begin()
            until("the stop", lambda: hermes.got("wait") == [{"wait": True}, {"wait": False, "turn": True}])
            hermes.set("mail", "bark: mail")
            later()
            self.assertEqual(hermes.injected, [])
            turn.end()
            until("the wake", lambda: hermes.injected)

    def test_after_a_wake_it_waits_again_once_that_turn_has_ended(self):
        with Hermes(PAUSE=60).load().ready() as hermes:
            self.idle(hermes)
            for number in (1, 2):
                hermes.set("mail", f"bark: {number}")
                until("the wake", lambda count=number: len(hermes.got("told")) == count)
                hermes.turn("a").begin().end()

    # bark counts how often a line has failed, and gives up. A turn that it did not start lets it begin anew.
    def test_it_says_when_somebody_else_begins_a_turn_also_when_nothing_waits(self):
        with Hermes(PAUSE=60).load().ready() as hermes:
            hermes.accepts = False
            self.idle(hermes)
            hermes.set("mail", "bark: mail")
            until("the word", lambda: hermes.got("told"))
            hermes.turn("a").begin()
            until("the word to stop", lambda: hermes.got("wait") == [{"wait": True}, {"wait": False, "turn": True}])

    # It has waited again meanwhile, so it has to stop. But that turn is no reason to begin anew.
    def test_of_a_turn_that_came_late_from_a_line_it_says_only_the_stop(self):
        with Hermes().load().ready() as hermes:
            hermes.accepts = False
            self.idle(hermes)
            hermes.set("mail", "bark: mail")
            until("the next try", lambda: len(hermes.got("wait")) == 2)
            hermes.turn("a", text="bark: mail").begin()
            until("the stop", lambda: hermes.got("wait") == [{"wait": True}, {"wait": True}, {"wait": False}])

    # Also when Hermes has said that it does not take the line, and when it comes with something else.
    def test_it_does_not_say_so_of_a_turn_that_came_from_a_line(self):
        for accepts, text in [(True, "bark: mail"), (False, "bark: mail"), (True, [{"text": "Two at once\n\nbark: mail"}])]:
            with self.subTest(accepts=accepts, text=text), Hermes(PAUSE=60).load().ready() as hermes:
                hermes.accepts = accepts
                self.idle(hermes)
                hermes.set("mail", "bark: mail")
                until("the word", lambda its=hermes: its.got("told"))
                hermes.turn("a", text=text).begin().call("who")
                self.assertEqual(hermes.got("wait"), [{"wait": True}])

    def test_a_subagent_that_ends_does_not_end_the_turn(self):
        with Hermes().load().ready() as hermes:
            hermes.open("a")
            hermes.turn("a").begin()
            hermes.turn("child", root="a", child=True).begin().end()
            later()
            self.assertEqual(hermes.got("wait"), [])

    def test_a_subagent_is_not_taken_for_the_conversation_itself(self):
        with Hermes().load().ready() as hermes:
            hermes.open("a")
            turn = hermes.turn("a").begin()
            hermes.turn("child", root="a", first=False, child=True).begin().call("who")
            turn.end()
            until("the wait", lambda: {"wait": True} in hermes.got("wait"))

    def test_two_turns_at_once_have_to_end_both(self):
        with Hermes().load().ready() as hermes:
            hermes.open("a")
            first, second = hermes.turn("a").begin(), hermes.turn("a").begin()
            second.end()
            later()
            self.assertNotIn({"wait": True}, hermes.got("wait"))
            first.end()
            until("the wait", lambda: {"wait": True} in hermes.got("wait"))

    def test_mail_that_crosses_with_the_word_to_stop_is_not_told(self):
        with Hermes().load().ready() as hermes:
            hermes.set("crosses")
            self.idle(hermes)
            until("the wait", lambda: {"wait": True} in hermes.got("wait"))
            hermes.turn("a").begin()
            until("the stop", lambda: {"wait": False, "turn": True} in hermes.got("wait"))
            later()
            self.assertEqual((hermes.injected, hermes.got("told")), ([], []))

    def test_the_plain_chat_is_not_woken_because_it_would_not_show_it(self):
        with Hermes().load().ready() as hermes:
            self.idle(hermes, surface="cli")
            later()
            self.assertEqual(hermes.got("wait"), [])

    def test_it_says_at_once_whether_the_conversation_can_be_woken(self):
        for surface, viewers, wakes in [("tui", 1, True), ("acp", 1, True), ("cli", 1, False), ("tui", 0, False)]:
            with self.subTest(surface=surface, viewers=viewers), Hermes().load().ready() as hermes:
                hermes.open("a", viewers=viewers)
                hermes.turn("a", surface=surface).begin().call("who")
                self.assertEqual(hermes.got("version"), [{"version": 1, "wakes": wakes}])

    # Hermes may start the turn before it comes back. bark would say the same mail again to one that waits too early.
    def test_it_does_not_wait_again_before_bark_has_heard_of_the_last_line(self):
        with Hermes().load().ready() as hermes:

            def meanwhile():
                hermes.turn("a", text="bark: mail").begin().end()
                later(20)

            hermes.meanwhile = meanwhile
            self.idle(hermes)
            hermes.set("mail", "bark: mail")
            until("the next wait", lambda: len(hermes.got("wait")) == 2)
            got = [it["got"] for it in hermes.lines() if "got" in it]
            self.assertEqual(got[1:], [{"wait": True}, {"told": 1}, {"wait": True}])

    def test_one_that_nobody_looks_at_is_not_woken(self):
        with Hermes(KEPT=60).load().ready() as hermes:
            self.idle(hermes)
            until("the wait", lambda: {"wait": True} in hermes.got("wait"))
            hermes.open("a", viewers=0)
            until("the stop", lambda: hermes.got("wait")[-1] == {"wait": False})
            hermes.open("a")
            until("the wait", lambda: hermes.got("wait")[-1] == {"wait": True})

    def test_when_the_user_turned_waking_off_it_asks_again_only_after_a_turn(self):
        with Hermes().load().ready() as hermes:
            hermes.set("off")
            self.idle(hermes)
            until("the wait", lambda: {"wait": True} in hermes.got("wait"))
            later(40)
            self.assertEqual(hermes.got("wait"), [{"wait": True}])
            hermes.unset("off")
            hermes.set("mail", "bark: mail")
            hermes.turn("a").begin().end()
            until("the wake", lambda: hermes.injected)


# What bark has to say goes along with the prompt of the user.
class Prompts(unittest.TestCase):
    def has_one(self, hermes, session="a", **more):
        """A conversation that has its mailbox, between two turns."""
        turn = hermes.turn(session, **more).begin()
        turn.call("who")
        turn.end()

    def says(self, hermes, text, once=None):
        hermes.set("unread", json.dumps({"text": text, **({"once": once} if once else {})}))

    def test_a_prompt_takes_along_what_waits(self):
        for surface, viewers in [("tui", 1), ("cli", 1), ("telegram", 0)]:
            with self.subTest(surface), Hermes().load().ready() as hermes:
                hermes.open("a", viewers=viewers)
                self.has_one(hermes, surface=surface)
                self.says(hermes, "bark: 2 unread")
                hermes.turn("a", surface=surface, text="Go on").begin().end()
                hermes.unset("unread")
                hermes.turn("a", surface=surface, text="And on").begin().end()
                self.assertEqual(hermes.history["a"], ["a secret", "Go on\n\nbark: 2 unread", "And on"])
                self.assertEqual((hermes.injected, hermes.started()), ([], ["a"]))

    def test_each_conversation_hears_only_its_own(self):
        with Hermes().load().ready() as hermes:
            self.has_one(hermes, "a")
            self.has_one(hermes, "b")
            self.says(hermes, "bark: 1 unread")
            hermes.turn("b").begin()
            pids = {it["env"]["BARK_CONVERSATION"]: it["pid"] for it in hermes.lines() if it.get("env", {}).get("BARK_CONVERSATION")}
            self.assertEqual([it["pid"] for it in hermes.lines() if "prompt" in it.get("got", {})], [pids["b"]])

    # It gets no mailbox by this. The first prompt starts the process for one that a window shows, and does not wait for that.
    def test_one_without_a_mailbox_is_not_asked_about(self):
        for viewers in (0, 1):
            with self.subTest(viewers=viewers), Hermes().load().ready() as hermes:
                hermes.open("a", viewers=viewers)
                self.says(hermes, "bark: 1 unread")
                self.assertIsNone(hermes.turn("a").begin().context_given)
                later()
                self.assertEqual((len(hermes.started()), hermes.got("prompt")), (viewers, []))

    # Its process is there, and waits for the end of the one before it.
    def test_a_prompt_does_not_wait_for_a_process_that_has_not_begun(self):
        with Hermes(ENDS=60, PROMPT=60).load().ready() as hermes:
            hermes.set("lingers", "60")
            hermes.open("a")
            self.has_one(hermes)
            hermes.finalize("a")
            hermes.turn("a").begin().end()
            self.assertIsNone(hermes.turn("a").begin().context_given)
            hermes.unset("lingers")

    def test_a_subagent_hears_nothing(self):
        with Hermes().load().ready() as hermes:
            self.has_one(hermes)
            self.says(hermes, "bark: 1 unread")
            self.assertIsNone(hermes.turn("child", root="a", child=True).begin().context_given)
            self.assertEqual(hermes.got("prompt"), [])

    def test_a_turn_that_came_from_a_line_hears_nothing_and_the_next_one_does(self):
        with Hermes(PAUSE=60).load().ready() as hermes:
            hermes.open("a")
            self.has_one(hermes)
            hermes.set("mail", "bark: mail")
            until("the word", lambda: hermes.got("told"))
            self.says(hermes, "bark: 1 unread")
            self.assertIsNone(hermes.turn("a", text="bark: mail").begin().end().context_given)
            self.assertEqual(hermes.got("prompt"), [])
            self.assertEqual(hermes.turn("a").begin().context_given, "bark: 1 unread")

    # It may have been compressed. Nobody knows yet whose mail that would be.
    def test_one_whose_conversation_is_not_known_yet_hears_nothing(self):
        with Hermes().load().ready() as hermes:
            self.has_one(hermes)
            self.says(hermes, "bark: 1 unread")
            turn = hermes.turn("a2", root="a", first=False).begin()
            self.assertEqual((turn.context_given, hermes.got("prompt")), (None, []))
            turn.end()
            self.assertEqual(hermes.turn("a2", root="a", first=False).begin().context_given, "bark: 1 unread")

    def test_of_what_comes_too_late_only_what_is_said_once_waits_for_the_next_prompt(self):
        with Hermes().load().ready() as hermes:
            self.has_one(hermes)
            hermes.plugin.PROMPT = 0.2
            hermes.set("slow")
            self.says(hermes, "bark: you are b. 1 unread", once="bark: you are b.")
            begun = time.monotonic()
            self.assertIsNone(hermes.turn("a").begin().end().context_given)
            self.assertLess(time.monotonic() - begun, 5)
            self.says(hermes, "bark: 2 unread")
            its = hermes.bark().conversations["a"]
            hermes.unset("slow")
            until("the late answer", lambda: its.unsaid)
            hermes.plugin.PROMPT = 5
            self.assertEqual(hermes.turn("a").begin().end().context_given, "bark: you are b.\nbark: 2 unread")
            self.assertEqual(hermes.turn("a").begin().context_given, "bark: 2 unread")

    def test_what_waited_is_said_also_when_bark_is_slow_again(self):
        with Hermes().load().ready() as hermes:
            self.has_one(hermes)
            hermes.bark().conversations["a"].unsaid.append("bark: you are b.")
            hermes.plugin.PROMPT = 0.2
            hermes.set("slow")
            self.assertEqual(hermes.turn("a").begin().context_given, "bark: you are b.")
            hermes.unset("slow")

    # It would name the session wrongly.
    def test_what_was_kept_goes_when_the_name_may_be_another_one(self):
        for how in ["renamed", "still asked", "started again"]:
            with self.subTest(how), Hermes(PAUSE=0).load().ready() as hermes:
                self.has_one(hermes)
                hermes.plugin.PROMPT = 0.2
                hermes.set("slow")
                self.says(hermes, "bark: you are b.", once="bark: you are b.")
                turn = hermes.turn("a").begin()
                its = hermes.bark().conversations["a"]
                asked = its.prompts.copy()
                if how == "still asked":
                    hermes.set("renames")
                    turn.call("rename")
                hermes.unset("slow")
                until("the late answer", lambda: all(it.ended.is_set() for it in asked.values()))
                if how == "renamed":
                    hermes.set("renames")
                    turn.call("rename")
                if how == "started again":
                    self.assertTrue(its.unsaid)
                    hermes.set("inbox", "dies")
                    turn.call("inbox")
                    turn.call("who")
                turn.end()
                hermes.unset("unread")
                hermes.plugin.PROMPT = 5
                self.assertIsNone(hermes.turn("a").begin().context_given)

    def test_when_bark_ends_the_prompt_goes_at_once(self):
        with Hermes(PROMPT=60).load().ready() as hermes, ThreadPoolExecutor(1) as turns:
            self.has_one(hermes)
            hermes.set("slow")
            begins = turns.submit(hermes.turn("a").begin)
            until("the question", lambda: hermes.got("prompt"))
            hermes.finalize("a")
            self.assertIsNone(begins.result(20).context_given)
            hermes.unset("slow")

    # Nobody else waits for a prompt that waits for bark.
    def test_while_a_prompt_waits_other_conversations_go_on(self):
        with Hermes(PROMPT=60).load().ready() as hermes, ThreadPoolExecutor(1) as turns:
            self.has_one(hermes)
            hermes.set("slow")
            begins = turns.submit(hermes.turn("a").begin)
            until("the question", lambda: hermes.got("prompt"))
            self.assertEqual(hermes.turn("b").begin().call("who"), "you are b")
            self.assertFalse(begins.done())
            hermes.unset("slow")
            begins.result(20)

    def test_an_answer_without_words_adds_nothing(self):
        with Hermes().load().ready() as hermes:
            self.has_one(hermes)
            for its in [{}, {"text": ""}, {"text": 7, "once": 7}, {"text": None}]:
                hermes.set("unread", json.dumps(its))
                self.assertIsNone(hermes.turn("a").begin().end().context_given, its)

    # The user waits for it.
    def test_a_prompt_waits_one_second_at_most(self):
        self.assertTrue("\nPROMPT = 1\n" in PLUGIN.read_text())


def fails_once(hermes, what, error, run=None):
    """The next time, in the plugin as it is loaded now. With `run`, only for the thread that runs this."""
    real = getattr(hermes.plugin, what)

    def fails(*its, **more):
        if run and its[0].__name__ != run:
            return real(*its, **more)
        setattr(hermes.plugin, what, real)
        raise error

    setattr(hermes.plugin, what, fails)
    return lambda: getattr(hermes.plugin, what) is real


# Of whatever raises in here: it may cost one call or one wake, but never the conversation, nor another one.
class Faults(unittest.TestCase):
    def test_one_that_cannot_start_holds_back_no_later_one(self):
        faults = [("_environment", KeyError("GONE"), None), ("_thread", RuntimeError(), "_runs"), ("_thread", RuntimeError(), "_writes")]
        for what, error, run in faults:
            for then in ["call", "finalize", "reload"]:
                with self.subTest(what=what, run=run, then=then), Hermes(CALL=3).load().ready() as hermes:
                    turn = hermes.turn("a")
                    has_failed = fails_once(hermes, what, error, run)
                    if what == "_thread":
                        self.assertIn("Nothing was done", json.loads(turn.call("who"))["error"])
                    else:
                        with self.assertRaises(KeyError):
                            hermes.plugin.Bark.call(hermes.bark(), "who", {}, "a")
                    self.assertTrue(has_failed())
                    if then == "finalize":
                        hermes.finalize("a")
                    if then == "reload":
                        hermes.unload()
                        hermes.load().ready()
                    self.assertEqual(hermes.turn("a").call("who"), "you are a")

    def test_one_that_cannot_start_leaves_the_old_one_in_its_place(self):
        with Hermes().load().ready() as hermes:
            hermes.set("lingers", "0.5")
            hermes.turn("a").call("who")
            hermes.finalize("a")
            fails_once(hermes, "_thread", RuntimeError(), "_runs")
            hermes.turn("a").call("who")
            self.assertEqual(hermes.turn("a").call("who"), "you are a")
            tools = {it["pid"] for it in hermes.lines() if it.get("start", [""] * 3)[2] == "tools"}
            its = [next(iter(it.keys() & {"start", "end"})) for it in hermes.lines() if it.keys() & {"start", "end"} and it["pid"] not in tools]
            self.assertEqual(its, ["start", "end", "start"])

    def test_a_fault_with_one_conversation_does_not_keep_others_from_being_woken(self):
        with Hermes(PAUSE=0.05, KEPT=60).load().ready() as hermes, self.assertLogs(level="WARNING") as logs:
            hermes.turn("a").begin().end()
            has_failed = fails_once(hermes, "_environment", KeyError("GONE"))
            hermes.open("a")
            until("the fault", has_failed)
            hermes.open("b")
            hermes.turn("b").begin().end()
            until("both wait", lambda: hermes.got("wait") == [{"wait": True}] * 2)
            self.assertEqual((len(logs.output), "KeyError" in logs.output[0]), (1, True), logs.output)

    # Hermes changes them while it runs.
    def test_a_variable_that_goes_meanwhile_is_left_out(self):
        class Goes(dict):
            def __getitem__(self, name):
                raise KeyError(name)

        with Hermes().load().ready() as hermes, patch.object(os.environ, "_data", Goes(os.environ._data)):
            self.assertEqual(set(hermes.plugin._environment()), {"HERMES_HOME"})

    def test_a_call_that_cannot_be_written_costs_no_other(self):
        with Hermes().load().ready() as hermes:
            turn = hermes.turn("a")
            self.assertEqual(turn.call("who"), "you are a")
            with self.assertRaises(TypeError):
                hermes.bark().call("send", {"text": object()}, "a")
            self.assertEqual(turn.call("who"), "you are a")
            self.assertEqual(hermes.started(), ["a"])

    def test_a_tool_that_hermes_refuses_costs_no_other(self):
        with Hermes() as hermes, self.assertLogs(level="WARNING"):
            hermes.refuses = "full_send"
            hermes.load()
            until("the others", lambda: len(hermes.tools) == 4)

    # The process that it came from is gone then.
    def test_a_fault_over_a_line_does_not_end_the_waking(self):
        with Hermes(PAUSE=0.05).load().ready() as hermes, patch("threading.excepthook"):
            hermes.open("a")
            hermes.turn("a").begin().end()
            hermes.bark().given = None
            hermes.set("mail", "bark: mail")
            until("the end", lambda: hermes.ended() == 1)
            hermes.bark().given = set()
            hermes.set("mail", "bark: mail")
            until("the wake", lambda: hermes.injected)


class Ends(unittest.TestCase):
    def test_a_conversation_that_is_finalized_ends_and_can_come_back(self):
        with Hermes().load().ready() as hermes:
            hermes.turn("a").call("who")
            hermes.finalize("a")
            until("the end", lambda: hermes.ended() == 1)
            self.assertEqual(hermes.turn("a", first=False).call("who"), "you are a")

    # bark tells it again to the next one that waits.
    def test_mail_of_a_process_that_is_ending_starts_no_turn(self):
        with Hermes(PAUSE=60).load().ready() as hermes:
            hermes.set("lingers", "60")
            hermes.open("a")
            hermes.turn("a").begin().end()
            until("the wait", lambda: {"wait": True} in hermes.got("wait"))
            hermes.finalize("a")
            hermes.set("mail", "bark: mail")
            until("the mail", lambda: not hermes.has("mail"))
            hermes.unset("lingers")
            until("the end", lambda: hermes.ended() == 1)
            self.assertEqual((hermes.injected, hermes.got("told")), ([], []))

    # With both alive the new one may get another mailbox, and mail for that would stay there.
    def test_a_conversation_that_comes_back_waits_for_the_end_of_its_old_process(self):
        with Hermes(ENDS=60).load().ready() as hermes, ThreadPoolExecutor(1) as calls:
            hermes.set("lingers", "60")
            hermes.turn("a").call("who")
            hermes.finalize("a")
            said = calls.submit(hermes.turn("a").begin().call, "who")
            hermes.turn("b").begin().call("who")
            later()
            # Only the next one of `a` waits for the old one.
            self.assertEqual((hermes.started(), hermes.ended()), (["a", "b"], 0))
            hermes.unset("lingers")
            self.assertEqual(said.result(), "you are a")
            its = [next(iter(it.keys() - {"pid"})) for it in hermes.lines() if it.keys() & {"start", "end"}]
            # The tools, `a`, `b`, and `a` again.
            self.assertEqual((len(its), its[3]), (5, "end"), its)

    def test_one_that_comes_back_twice_meanwhile_starts_once(self):
        with Hermes(ENDS=0.2).load().ready() as hermes:
            hermes.set("lingers", "0.5")
            hermes.turn("a").call("who")
            for _ in range(2):
                hermes.finalize("a")
                turn = hermes.turn("a")
                hermes.open("a")
                turn.begin()
            self.assertEqual(turn.call("who"), "you are a")
            self.assertEqual(hermes.started(), ["a", "a"])

    # Hermes throws the old copy of the plugin away. A process of it may still wait for a slow node, and has the mailbox.
    def test_a_plugin_that_is_loaded_anew_waits_for_the_processes_of_the_old_one(self):
        with Hermes().load().ready() as hermes:
            hermes.set("lingers", "0.3")
            hermes.turn("a").call("who")
            for _ in range(2):
                hermes.unload()
                hermes.load().ready()
                hermes.open("a")
                turn = hermes.turn("a", first=False).begin()
            self.assertEqual(turn.call("who"), "you are a")
            its = [(next(iter(it.keys() & {"start", "end"})), it["pid"]) for it in hermes.lines() if it.keys() & {"start", "end"}]
            tools = {it["pid"] for it in hermes.lines() if it.get("start", [""] * 3)[2] == "tools"}
            self.assertEqual([what for what, pid in its if pid not in tools], ["start", "end", "start"], its)

    # bark gives the next one the mailbox of the last one then.
    def test_an_old_process_that_does_not_end_is_waited_for_only_for_some_time(self):
        with Hermes(ENDS=0.2, KEPT=60).load().ready() as hermes:
            hermes.set("lingers", "60")
            for _ in range(3):
                self.assertEqual(hermes.turn("a").call("who"), "you are a")
                hermes.finalize("a")
            self.assertEqual((hermes.started(), hermes.ended()), (["a"] * 3, 0))
            hermes.unset("lingers")
            # Nobody has killed them.
            until("the ends", lambda: hermes.ended() == 3)

    # It was started after the next one then, and would take the mailbox from that with its first line.
    def test_a_process_that_starts_only_after_its_end_hears_no_line(self):
        for how in ["finalized", "loaded anew"]:
            with self.subTest(how), Hermes(ENDS=0.2).load().ready() as hermes:
                may, start, late = threading.Event(), subprocess.Popen, []
                self.addCleanup(may.set)

                def starts(*its, **more):
                    if late:
                        return start(*its, **more)
                    late.append(None)
                    may.wait()
                    late[0] = start(*its, **more)
                    return late[0]

                with patch("subprocess.Popen", starts):
                    hermes.open("a")
                    hermes.turn("a").begin()
                    until("the first one", lambda: late)
                    if how == "finalized":
                        hermes.finalize("a")
                    else:
                        hermes.unload()
                        hermes.load().ready()
                    self.assertEqual(hermes.turn("a").call("who"), "you are a")
                    may.set()
                    until("its end", lambda: hermes.ended() == 1)
                heard = [it["got"] for it in hermes.lines() if "got" in it and it["pid"] == late[0].pid]
                self.assertEqual(heard, [])
                self.assertEqual(hermes.turn("a").call("who"), "you are a")

    def test_one_that_a_window_shows_stays(self):
        with Hermes(KEPT=0.1).load().ready() as hermes:
            hermes.open("a")
            hermes.turn("a").begin().end()
            until("the start", hermes.started)
            later(30)
            self.assertEqual(hermes.ended(), 0)

    def test_without_a_window_it_ends_some_time_after_its_last_turn(self):
        with Hermes(KEPT=0.1).load().ready() as hermes:
            turn = hermes.turn("a", surface="telegram").begin()
            turn.call("who")
            later(30)
            self.assertEqual(hermes.ended(), 0)
            turn.end()
            until("the end", lambda: hermes.ended() == 1)

    # Its turn may have come from elsewhere, or be over.
    def test_it_does_not_end_while_a_call_waits(self):
        with Hermes(KEPT=0.05, CALL=0.6).load().ready() as hermes:
            self.assertIn("in time", json.loads(hermes.turn("a").call("send"))["error"])

    def test_a_process_that_ends_at_once_is_not_started_in_a_loop(self):
        with Hermes(PAUSE=60).load().ready() as hermes:
            hermes.set("dies")
            hermes.open("a")
            hermes.turn("a").begin().end()
            until("the start", hermes.started)
            later()
            self.assertEqual(len(hermes.started()), 1)
            hermes.unset("dies")
            hermes.plugin.PAUSE = 0
            until("the next try", lambda: len(hermes.started()) == 2)

    def test_when_hermes_takes_the_plugin_out_all_of_it_ends(self):
        with Hermes().load().ready() as hermes:
            hermes.turn("a").call("who")
            hermes.turn("b").call("who")
            for unload in hermes.unloads:
                unload()
            until("the end", lambda: hermes.ended() == 2)
            hermes.open("a")
            hermes.turn("a").begin()
            later()
            self.assertEqual(len(hermes.started()), 2)


if __name__ == "__main__":
    unittest.main()
