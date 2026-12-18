"""Hands-free listening: an open microphone hears the whole room, so the
brain acts only on speech that starts with the wake word."""

import asyncio

import pytest

from windive.audio.utterance import addressed
from windive.server.session import HEADER, Session

from test_server import client, send, until

SPEECH = HEADER.pack(2, 0, 1) + b"\x00\x10\x00\xf0" * 40


async def until_next(ws, kind, **fields):
    """Like `until`, past the commands a started task sends (dry run)."""
    import json

    async with asyncio.timeout(3):
        while True:
            event = json.loads(await ws.recv())
            if event["type"] == kind and fields.items() <= event["data"].items():
                return event["data"]


@pytest.mark.parametrize(
    "heard, asked",
    [
        ("WinDive, open the settings.", "open the settings."),
        ("wind dive open notepad", "open notepad"),
        ("Hey WinDive: stop", "stop"),
        ("Okay, win-dive, close the window", "close the window"),
        ("windive", ""),
        ("I was telling him to open it", None),
        ("windiveen leaves everywhere", None),
        ("open windive settings", None),
        ("Window, open Chrome", None),
        ("[BLANK_AUDIO]", None),
    ],
)
def test_only_speech_that_starts_with_the_wake_word_is_a_request(heard, asked):
    assert addressed(heard) == asked


def test_hands_free_speech_starts_a_task_only_when_addressed(monkeypatch):
    heard = iter(["search for cats", "WinDive", "WinDive, search"])

    async def transcribe(self, pcm):
        return next(heard)

    monkeypatch.setattr(Session, "transcribe", transcribe)

    async def run():
        async with client() as (ws, s):
            # The room's talk is shown back to this client, never planned.
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            e = await until(ws, "error", code="audio_not_addressed")
            assert e["message"] == 'Not for WinDive: "search for cats"'
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            e = await until(ws, "error", code="audio_not_addressed")
            assert e["message"].startswith("Yes?")
            assert not s.tasks.list()
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            await until(ws, "task.updated", title="search")

    asyncio.run(run())


def test_push_to_talk_needs_no_wake_word_and_a_bad_flag_is_refused(monkeypatch):
    async def transcribe(self, pcm):
        return "search"

    monkeypatch.setattr(Session, "transcribe", transcribe)

    async def run():
        async with client() as (ws, s):
            await send(ws, "input.audio.end", hands_free="yes")
            await until(ws, "error")
            await ws.send(SPEECH)
            await send(ws, "input.audio.end")
            await until(ws, "task.updated", title="search")

    asyncio.run(run())


def test_with_the_clients_own_agent_requests_come_back_heard_not_planned(monkeypatch):
    heard = iter(["WinDive, open the settings", "stop"])

    async def transcribe(self, pcm):
        return next(heard)

    monkeypatch.setattr(Session, "transcribe", transcribe)

    async def run():
        async with client() as (ws, s):
            await send(ws, "input.audio.end", agent=True)
            await until(ws, "error")  # agent without hands_free is refused
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True, agent=True)
            e = await until(ws, "input.heard")
            assert e["text"] == "open the settings" and "stop" not in e
            assert not s.tasks.list()
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True, agent=True)
            e = await until(ws, "input.heard")
            assert e["stop"] is True

    asyncio.run(run())


def test_hands_free_does_not_stop_for_a_key_press_on_an_unknown_focus_but_risk_still_asks(monkeypatch):
    from brain_host import as_brain_host

    as_brain_host(monkeypatch, "windows")
    from windive.commands import parse_line
    from windive.decide.fake import FakeDecider
    from windive.safety.gate import SafetyGate

    def check(line, risk, hands_free):
        gate = SafetyGate(FakeDecider({"risk": risk}), platform="windows", hands_free=hands_free)
        return asyncio.run(gate.check(parse_line(line)))

    assert check("press return", 0, False).reason == "the focused element is unknown"
    assert check("press return", 0, True).action == "allow"
    assert check('type "Bob\\t x"', 0, True).action == "allow"
    assert check("press return", 4, True).action == "confirm"  # a risky Return still asks


@pytest.mark.parametrize(
    "heard, said",
    [("Yes.", True), ("WinDive, go ahead", True), ("allow it please", True), ("No!", False), ("Don't.", False),
     ("yes I think so", None), ("open notepad", None)],
)
def test_a_spoken_yes_or_no_is_an_answer(heard, said):
    from windive.audio.utterance import answer

    assert answer(heard) is said


@pytest.mark.parametrize("heard", ["Windiv. Now open Chrome", "Wynn dive, open Chrome", "win drive open Chrome"])
def test_common_mishearings_of_the_wake_word_still_count(heard):
    assert addressed(heard).lower().removeprefix("now ") == "open chrome"


def test_a_question_waiting_is_answered_out_loud_without_the_wake_word(monkeypatch):
    heard = iter(["yes", "search"])

    async def transcribe(self, pcm):
        return next(heard)

    monkeypatch.setattr(Session, "transcribe", transcribe)

    async def run():
        async with client() as (ws, s):
            s.question = "q1"
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            e = await until(ws, "input.heard")
            assert e["answer"] is True
            assert s.hands_free
            # With no question waiting, "search" without the wake word is room talk.
            s.question = None
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            await until(ws, "error", code="audio_not_addressed")

    asyncio.run(run())


def test_a_new_spoken_request_replaces_the_running_task(monkeypatch):
    async def transcribe(self, pcm):
        return "WinDive, search"

    monkeypatch.setattr(Session, "transcribe", transcribe)
    stopped = []

    async def run():
        async with client() as (ws, s):
            busy = iter([True, False, False, False, False, False])
            monkeypatch.setattr(Session, "turn_busy", lambda self: next(busy, False))
            original = Session.stop

            async def stop(self, notify=True):
                stopped.append(notify)
                await original(self, notify)

            monkeypatch.setattr(Session, "stop", stop)
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            await until(ws, "task.updated", title="search")
            assert stopped == [False]

    asyncio.run(run())


def test_once_called_by_name_the_conversation_needs_no_wake_word_until_it_ends(monkeypatch):
    heard = iter(["WinDive, search", "search news", "thanks", "search more", "WinDive search", "search late"])

    async def transcribe(self, pcm):
        return next(heard)

    monkeypatch.setattr(Session, "transcribe", transcribe)
    monkeypatch.setattr(Session, "turn_busy", lambda self: False)

    async def say(ws):
        await ws.send(SPEECH)
        await send(ws, "input.audio.end", hands_free=True)

    async def run():
        async with client() as (ws, s):
            await say(ws)
            await until_next(ws, "task.updated", title="search")
            await say(ws)  # no wake word: the conversation goes on
            await until_next(ws, "task.updated", title="search news")
            await say(ws)
            e = await until_next(ws, "say")
            assert "Say WinDive" in e["text"]
            await say(ws)  # the conversation ended: room talk again
            await until_next(ws, "error", code="audio_not_addressed")
            await say(ws)
            await until_next(ws, "task.updated", title="search")
            s.engaged_at -= 31  # 30 s of quiet
            await say(ws)
            await until_next(ws, "error", code="audio_not_addressed")

    asyncio.run(run())


def test_a_sentence_after_a_short_pause_continues_the_running_request(monkeypatch):
    heard = iter(["WinDive, search for", "cats"])

    async def transcribe(self, pcm):
        return next(heard)

    monkeypatch.setattr(Session, "transcribe", transcribe)

    async def run():
        async with client() as (ws, s):
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            await until_next(ws, "task.updated", title="search for")
            # The first request still runs until the second replaces it.
            busy = [True]
            original = Session.stop

            async def stop(self, notify=True):
                busy[0] = False
                await original(self, notify)

            monkeypatch.setattr(Session, "turn_busy", lambda self: busy[0])
            monkeypatch.setattr(Session, "stop", stop)
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            await until_next(ws, "task.updated", title="search for cats")

    asyncio.run(run())


@pytest.mark.parametrize("said, done", [("Thanks!", True), ("that's all for now", True), ("Okay, bye.", True),
                                        ("thanks, now open mail", False), ("open thanks.txt", False)])
def test_thanks_or_thats_all_ends_the_conversation(said, done):
    from windive.audio.utterance import ends_conversation

    assert ends_conversation(said) is done


def test_a_streamed_cough_is_dropped_unheard_and_the_next_sentence_waits_its_turn(monkeypatch):
    calls = []
    gate = asyncio.Event()

    async def transcribe(self, pcm):
        calls.append(len(pcm))
        if len(calls) == 1:
            await gate.wait()  # the first sentence is still transcribing
            return "WinDive, search"
        return "search news"

    monkeypatch.setattr(Session, "transcribe", transcribe)
    monkeypatch.setattr(Session, "turn_busy", lambda self: False)

    async def run():
        async with client() as (ws, s):
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", discard=True)
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)
            await ws.send(SPEECH)
            await send(ws, "input.audio.end", hands_free=True)  # not refused as busy
            gate.set()
            await until_next(ws, "task.updated", title="search")
            await until_next(ws, "task.updated", title="search news")
            assert calls == [len(SPEECH) - HEADER.size] * 2, "the cough was never transcribed"

    asyncio.run(run())
