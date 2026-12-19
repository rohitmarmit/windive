"""An agent's observe can wait for the screen to change (an opponent's move, a
page that loads) instead of guessing a fixed wait, optionally only for changes
in one area, so a chess clock ticking beside the board does not end the wait."""

import asyncio

import pytest
from test_server import client, frame, send

from windive.mcp import build


def test_observe_returns_as_soon_as_the_screen_changes():
    async def run():
        async with client() as (ws, s):
            loop = asyncio.get_running_loop()
            start = loop.time()
            work = asyncio.create_task(s.call("observe", wait_change_s=5))
            await asyncio.sleep(0.2)
            assert not work.done()  # nothing changed yet
            await ws.send(frame(18, "black"))
            result = await asyncio.wait_for(work, 3)
            assert result["changed"] is True and result["seq"] == 18
            assert loop.time() - start < 2, "returned soon after the change, not at the end of the wait"

    asyncio.run(run())


def test_observe_says_when_nothing_changed_in_time():
    async def run():
        async with client() as (ws, s):
            result = await s.call("observe", wait_change_s=0.3)
            assert result["changed"] is False and result["seq"] == 17

    asyncio.run(run())


def test_without_a_wait_observe_is_unchanged():
    async def run():
        async with client() as (ws, s):
            result = await s.call("observe")
            assert "changed" not in result and result["seq"] == 17

    asyncio.run(run())


def test_only_changes_touching_the_region_end_the_wait():
    async def run():
        async with client() as (ws, s):
            work = asyncio.create_task(s.call("observe", wait_change_s=5, region=[0, 0, 50, 50]))
            # The clock ticks outside the board: not the move we wait for.
            await ws.send(frame(18, "black"))
            await send(ws, "media.frame.meta", seq=18, display=7, changed_rect=[100, 0, 20, 20])
            await asyncio.sleep(0.3)
            assert not work.done()
            # A heartbeat (the same picture) does not count either.
            await ws.send(frame(19, "gray"))
            await send(ws, "media.frame.meta", seq=19, display=7, changed_rect=[])
            await asyncio.sleep(0.3)
            assert not work.done()
            # The opponent moves on the board.
            await ws.send(frame(20, "white"))
            await send(ws, "media.frame.meta", seq=20, display=7, changed_rect=[10, 10, 5, 5])
            result = await asyncio.wait_for(work, 3)
            assert result["changed"] is True and result["seq"] == 20

    asyncio.run(run())


def test_a_client_frame_counts_for_a_region_only_once_its_metadata_says_where():
    async def run():
        async with client() as (ws, s):
            work = asyncio.create_task(s.call("observe", wait_change_s=5, region=[0, 0, 50, 50]))
            await ws.send(frame(18, "black"))  # pixels first: where it changed is not known yet
            await asyncio.sleep(0.3)
            assert not work.done()
            await send(ws, "media.frame.meta", seq=18, display=7, changed_rect=[0, 0, 128, 96])
            assert (await asyncio.wait_for(work, 3))["seq"] == 18

    asyncio.run(run())


@pytest.mark.parametrize(
    ("args", "message"),
    [
        (dict(wait_change_s=-1), "wait_change_s"),
        (dict(wait_change_s="soon"), "wait_change_s"),
        (dict(wait_change_s=1, region=[0, 0, 10]), "region"),
        (dict(wait_change_s=1, region=[10, 0, 5, 10]), "region"),
    ],
)
def test_bad_wait_arguments_are_refused(args, message):
    async def run():
        async with client() as (ws, s):
            with pytest.raises(ValueError, match=message):
                await s.call("observe", **args)

    asyncio.run(run())


def test_the_mcp_tool_takes_the_wait_and_the_region():
    calls = []

    class Bridge:
        async def call(self, op, **args):
            calls.append((op, args))
            return dict(jpeg="", seq=1, label="", mode="drive", tasks=[], changed=True)

        async def close(self):
            pass

    async def run():
        m = build(Bridge())
        await m.call_tool("windive_observe", dict(wait_change_s=8, region=[1, 2, 30, 40]))
        await m.call_tool("windive_observe", {})

    asyncio.run(run())
    assert calls == [("observe", dict(wait_change_s=8, region=[1, 2, 30, 40])), ("observe", {})]
