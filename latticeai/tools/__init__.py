from typing import Any, Callable, Dict

from latticeai.core.tool_registry import ToolRegistry
from latticeai.tools._shared import AGENT_ROOT, ToolError, ensure_agent_root
from latticeai.tools.computer import (
    computer_click,
    computer_drag,
    computer_key,
    computer_move,
    computer_scroll,
    computer_type,
)
from latticeai.tools.documents import document_output_target

TOOL_HANDLERS: Dict[str, Callable[[Dict[str, Any]], Dict[str, Any]]] = {
    "computer_click": lambda a: computer_click(
        a.get("x", 0), a.get("y", 0), a.get("button", "left"), a.get("double", False)
    ),
    "computer_type": lambda a: computer_type(a["text"], a.get("interval", 0.04)),
    "computer_key": lambda a: computer_key(a["key"]),
    "computer_scroll": lambda a: computer_scroll(
        a.get("x", 0), a.get("y", 0), a.get("direction", "down"), a.get("clicks", 3)
    ),
    "computer_move": lambda a: computer_move(a.get("x", 0), a.get("y", 0)),
    "computer_drag": lambda a: computer_drag(
        a.get("x1", 0), a.get("y1", 0), a.get("x2", 0), a.get("y2", 0)
    ),
}


DEFAULT_TOOL_REGISTRY = ToolRegistry(TOOL_HANDLERS)


def registered_tools() -> frozenset:
    return DEFAULT_TOOL_REGISTRY.registered_tools()


def execute_tool(action: str, args: Dict[str, Any]) -> Dict[str, Any]:
    return DEFAULT_TOOL_REGISTRY.execute(action, args, error_cls=ToolError)


__all__ = [
    "AGENT_ROOT",
    "DEFAULT_TOOL_REGISTRY",
    "ToolError",
    "document_output_target",
    "ensure_agent_root",
    "execute_tool",
    "registered_tools",
]
