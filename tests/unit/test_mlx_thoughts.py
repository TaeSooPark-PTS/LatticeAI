from __future__ import annotations

import pytest

from latticeai.mlx_thoughts import open_thought, until_cancelled, without_thoughts

CASES = [
    ("plain answer", "plain answer"),
    ("  indented", "  indented"),
    ("<table>rows</table>", "<table>rows</table>"),
    ("<|channel>thought\nlet me see<channel|>4825", "4825"),
    ("<|channel>thought\n<channel|>\n\n4825", "4825"),
    ("<think>one</think>\n<think>two</think>answer", "answer"),
    ("answer about <think> tags", "answer about <think> tags"),
    ("<|channel>thought\ncut off before an answer", ""),
    ("<", "<"),
    ("", ""),
]


@pytest.mark.parametrize("size", [1, 3, 1000])
@pytest.mark.parametrize("raw,expected", CASES)
def test_only_a_leading_thought_is_left_out(raw: str, expected: str, size: int) -> None:
    pieces = [raw[at : at + size] for at in range(0, len(raw), size)]
    assert "".join(without_thoughts(pieces)) == expected


def test_a_thought_that_the_prompt_opened_is_left_out() -> None:
    closing = open_thought("<user>hi<assistant><think>\n")
    assert closing == "</think>"
    assert (
        "".join(without_thoughts(["still think", "ing</thi", "nk>\n\nyes"], closing))
        == "yes"
    )
    assert open_thought("<user>hi<assistant>") is None


def test_a_plain_answer_is_not_held_back() -> None:
    stream = without_thoughts(iter(["The", " answer"]))
    assert next(stream) == "The"


def test_a_long_thought_can_be_cancelled() -> None:
    read = []

    def pieces():
        for index in range(1000):
            read.append(index)
            yield "<think>" if index == 0 else "more "

    answer = without_thoughts(until_cancelled(pieces(), lambda: len(read) > 5))
    assert list(answer) == []
    assert len(read) == 6
