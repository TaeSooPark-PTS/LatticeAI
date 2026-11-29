from __future__ import annotations

from typing import Any, Dict

from latticeai.core.quiet import quiet
from latticeai.tools._shared import ToolError

_CU_AVAILABLE = False
_pyautogui: Any = None


def _init_computer_use():
    global _CU_AVAILABLE, _pyautogui
    try:
        import pyautogui as _pag

        _pag.FAILSAFE = True
        _pag.PAUSE = 0.25
        _pyautogui = _pag
        _CU_AVAILABLE = True
    except (
        ImportError,
        OSError,
        RuntimeError,
        ValueError,
        TypeError,
        AttributeError,
        KeyError,
    ):
        quiet()


_init_computer_use()


def computer_click(
    x: int, y: int, button: str = "left", double: bool = False
) -> Dict[str, Any]:
    if not _CU_AVAILABLE:
        raise ToolError("pyautogui를 사용할 수 없습니다.")
    x, y = int(x), int(y)
    if double:
        _pyautogui.doubleClick(x, y)
    elif button == "right":
        _pyautogui.rightClick(x, y)
    elif button == "middle":
        _pyautogui.middleClick(x, y)
    else:
        _pyautogui.click(x, y)
    return {"action": "click", "x": x, "y": y, "button": button, "double": double}


def computer_type(text: str, interval: float = 0.04) -> Dict[str, Any]:
    if not _CU_AVAILABLE:
        raise ToolError("pyautogui를 사용할 수 없습니다.")
    _pyautogui.write(str(text), interval=float(interval))
    return {
        "action": "type",
        "text": (text[:60] + "...") if len(text) > 60 else text,
        "chars": len(text),
    }


def computer_key(key: str) -> Dict[str, Any]:
    if not _CU_AVAILABLE:
        raise ToolError("pyautogui를 사용할 수 없습니다.")
    key = str(key)
    if "+" in key:
        _pyautogui.hotkey(*key.split("+"))
    else:
        _pyautogui.press(key)
    return {"action": "key", "key": key}


def computer_scroll(
    x: int, y: int, direction: str = "down", clicks: int = 3
) -> Dict[str, Any]:
    if not _CU_AVAILABLE:
        raise ToolError("pyautogui를 사용할 수 없습니다.")
    x, y, clicks = int(x), int(y), int(clicks)
    _pyautogui.moveTo(x, y)
    amount = -clicks if direction == "down" else clicks
    _pyautogui.scroll(amount)
    return {
        "action": "scroll",
        "x": x,
        "y": y,
        "direction": direction,
        "clicks": clicks,
    }


def computer_move(x: int, y: int) -> Dict[str, Any]:
    if not _CU_AVAILABLE:
        raise ToolError("pyautogui를 사용할 수 없습니다.")
    _pyautogui.moveTo(int(x), int(y), duration=0.2)
    return {"action": "move", "x": int(x), "y": int(y)}


def computer_drag(x1: int, y1: int, x2: int, y2: int) -> Dict[str, Any]:
    if not _CU_AVAILABLE:
        raise ToolError("pyautogui를 사용할 수 없습니다.")
    _pyautogui.moveTo(int(x1), int(y1))
    _pyautogui.dragTo(int(x2), int(y2), duration=0.35, button="left")
    return {"action": "drag", "from": [int(x1), int(y1)], "to": [int(x2), int(y2)]}
