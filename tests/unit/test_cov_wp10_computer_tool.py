from __future__ import annotations

import sys
import types
from pathlib import Path

import pytest

from latticeai.tools import ToolError, computer

PNG_BYTES = b"\x89PNG\r\n\x1a\nfake-capture"


def _fake_pyautogui(calls, *, size=(1920, 1080)):
    module = types.ModuleType("pyautogui")

    def _recorder(name):
        def _call(*args, **kwargs):
            calls.append((name, args, kwargs))

        return _call

    for name in (
        "click",
        "doubleClick",
        "rightClick",
        "middleClick",
        "write",
        "press",
        "hotkey",
        "moveTo",
        "dragTo",
        "scroll",
    ):
        setattr(module, name, _recorder(name))

    class _Screenshot:
        def save(self, path):
            calls.append(("save", (path,), {}))
            Path(path).write_bytes(PNG_BYTES)

    def screenshot():
        calls.append(("screenshot", (), {}))
        return _Screenshot()

    module.screenshot = screenshot
    module.size = lambda: size
    return module


def _enable_pyautogui(monkeypatch, calls, *, size=(1920, 1080)):
    module = _fake_pyautogui(calls, size=size)
    monkeypatch.setattr(computer, "_CU_AVAILABLE", False)
    monkeypatch.setattr(computer, "_pyautogui", None)
    monkeypatch.setitem(sys.modules, "pyautogui", module)
    computer._init_computer_use()
    return module


def _disable_pyautogui(monkeypatch):
    monkeypatch.setattr(computer, "_CU_AVAILABLE", False)
    monkeypatch.setattr(computer, "_pyautogui", None)


def test_init_computer_use_arms_failsafe_when_pyautogui_imports():
    calls = []
    with pytest.MonkeyPatch.context() as monkeypatch:
        module = _enable_pyautogui(monkeypatch, calls)

        assert computer._CU_AVAILABLE is True
        assert computer._pyautogui is module
        assert module.FAILSAFE is True
        assert module.PAUSE == 0.25

    assert computer._CU_AVAILABLE is False
    assert computer._pyautogui is None


def test_init_computer_use_stays_unavailable_when_the_backend_is_broken(monkeypatch):

    class _BrokenBackend:
        def __setattr__(self, name, value):
            raise RuntimeError("no DISPLAY available")

    monkeypatch.setattr(computer, "_CU_AVAILABLE", False)
    monkeypatch.setattr(computer, "_pyautogui", None)
    monkeypatch.setitem(sys.modules, "pyautogui", _BrokenBackend())

    computer._init_computer_use()

    assert computer._CU_AVAILABLE is False
    assert computer._pyautogui is None


@pytest.mark.parametrize(
    "action",
    [
        lambda: computer.computer_click(1, 2),
        lambda: computer.computer_type("hi"),
        lambda: computer.computer_key("return"),
        lambda: computer.computer_scroll(1, 2),
        lambda: computer.computer_move(1, 2),
        lambda: computer.computer_drag(1, 2, 3, 4),
    ],
)
def test_actions_refuse_to_run_without_pyautogui(monkeypatch, action):
    _disable_pyautogui(monkeypatch)

    with pytest.raises(ToolError) as excinfo:
        action()

    assert "pyautogui" in str(excinfo.value)


@pytest.mark.parametrize(
    ("kwargs", "expected_call"),
    [
        ({}, "click"),
        ({"double": True}, "doubleClick"),
        ({"button": "right"}, "rightClick"),
        ({"button": "middle"}, "middleClick"),
    ],
)
def test_click_maps_button_and_double_to_pyautogui(monkeypatch, kwargs, expected_call):
    calls = []
    _enable_pyautogui(monkeypatch, calls)

    result = computer.computer_click("10", "20", **kwargs)

    assert calls == [(expected_call, (10, 20), {})]
    assert result["x"] == 10
    assert result["y"] == 20
    assert result["button"] == kwargs.get("button", "left")
    assert result["double"] is kwargs.get("double", False)


def test_type_writes_text_and_reports_length(monkeypatch):
    calls = []
    _enable_pyautogui(monkeypatch, calls)

    result = computer.computer_type("hello", interval="0.5")

    assert calls == [("write", ("hello",), {"interval": 0.5})]
    assert result == {"action": "type", "text": "hello", "chars": 5}


def test_type_truncates_long_text_in_its_echo(monkeypatch):
    calls = []
    _enable_pyautogui(monkeypatch, calls)

    result = computer.computer_type("x" * 100)

    assert result["chars"] == 100
    assert result["text"] == "x" * 60 + "..."


def test_key_sends_hotkeys_and_single_presses(monkeypatch):
    calls = []
    _enable_pyautogui(monkeypatch, calls)

    assert computer.computer_key("command+c") == {"action": "key", "key": "command+c"}
    assert computer.computer_key("escape") == {"action": "key", "key": "escape"}
    assert calls == [
        ("hotkey", ("command", "c"), {}),
        ("press", ("escape",), {}),
    ]


@pytest.mark.parametrize(("direction", "amount"), [("down", -3), ("up", 3)])
def test_scroll_moves_then_scrolls_in_the_requested_direction(
    monkeypatch, direction, amount
):
    calls = []
    _enable_pyautogui(monkeypatch, calls)

    result = computer.computer_scroll(5, 6, direction, 3)

    assert calls == [("moveTo", (5, 6), {}), ("scroll", (amount,), {})]
    assert result == {
        "action": "scroll",
        "x": 5,
        "y": 6,
        "direction": direction,
        "clicks": 3,
    }


def test_move_uses_a_short_animation(monkeypatch):
    calls = []
    _enable_pyautogui(monkeypatch, calls)

    assert computer.computer_move(7, 8) == {"action": "move", "x": 7, "y": 8}
    assert calls == [("moveTo", (7, 8), {"duration": 0.2})]


def test_drag_moves_to_the_origin_before_dragging(monkeypatch):
    calls = []
    _enable_pyautogui(monkeypatch, calls)

    result = computer.computer_drag(1, 2, 3, 4)

    assert calls == [
        ("moveTo", (1, 2), {}),
        ("dragTo", (3, 4), {"duration": 0.35, "button": "left"}),
    ]
    assert result == {"action": "drag", "from": [1, 2], "to": [3, 4]}
