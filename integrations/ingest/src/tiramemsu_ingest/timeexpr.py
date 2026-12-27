"""Relative time expressions resolved against the time of the message that holds them.

The grammar is small and deterministic: an optional ``since``/``from``,
``until``/``till``/``before`` or ``in``/``during``, then a period - ``today``,
``yesterday``, ``this``/``last`` ``week``/``month``/``year``, ``last <month>``, ``<month>``,
``<month> <year>``, ``<year>``, or ``<n> days|weeks|months|years ago``.
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from typing import Optional

MONTHS = {
    name: i + 1
    for i, names in enumerate(
        [
            ("january", "jan"), ("february", "feb"), ("march", "mar"), ("april", "apr"),
            ("may",), ("june", "jun"), ("july", "jul"), ("august", "aug"),
            ("september", "sep", "sept"), ("october", "oct"), ("november", "nov"),
            ("december", "dec"),
        ]
    )
    for name in names
}
NUMBERS = {"a": 1, "an": 1, "one": 1, "two": 2, "three": 3, "four": 4, "five": 5, "six": 6}


@dataclass(frozen=True)
class Resolved:
    """A valid interval ``[start, end)``; ``None`` is unbounded on that side."""

    start: Optional[datetime]
    end: Optional[datetime]


def _month(year: int, month: int) -> datetime:
    year += (month - 1) // 12
    month = (month - 1) % 12 + 1
    return datetime(year, month, 1, tzinfo=timezone.utc)


def _day(t: datetime) -> datetime:
    return datetime(t.year, t.month, t.day, tzinfo=timezone.utc)


def _period(text: str, now: datetime) -> Optional[tuple[datetime, datetime]]:
    today = _day(now)
    if text == "today":
        return today, today + timedelta(days=1)
    if text == "yesterday":
        return today - timedelta(days=1), today
    m = re.fullmatch(r"(this|last) (week|month|year)", text)
    if m:
        back = 1 if m.group(1) == "last" else 0
        if m.group(2) == "week":
            monday = today - timedelta(days=today.weekday()) - timedelta(weeks=back)
            return monday, monday + timedelta(weeks=1)
        if m.group(2) == "month":
            start = _month(now.year, now.month - back)
            return start, _month(start.year, start.month + 1)
        start = datetime(now.year - back, 1, 1, tzinfo=timezone.utc)
        return start, datetime(start.year + 1, 1, 1, tzinfo=timezone.utc)
    m = re.fullmatch(r"(last |this )?([a-z]+)(?: (\d{4}))?", text)
    if m and m.group(2) in MONTHS:
        month = MONTHS[m.group(2)]
        if m.group(3):
            year = int(m.group(3))
        elif m.group(1) == "last ":
            year = now.year if month < now.month else now.year - 1
        elif m.group(1) == "this ":
            year = now.year
        else:
            year = now.year if month <= now.month else now.year - 1
        start = _month(year, month)
        return start, _month(year, month + 1)
    m = re.fullmatch(r"(\d{4})", text)
    if m:
        y = int(m.group(1))
        return datetime(y, 1, 1, tzinfo=timezone.utc), datetime(y + 1, 1, 1, tzinfo=timezone.utc)
    m = re.fullmatch(r"(\d+|a|an|one|two|three|four|five|six) (day|week|month|year)s? ago", text)
    if m:
        n = int(m.group(1)) if m.group(1).isdigit() else NUMBERS[m.group(1)]
        unit = m.group(2)
        if unit == "day":
            start = today - timedelta(days=n)
            return start, start + timedelta(days=1)
        if unit == "week":
            start = today - timedelta(weeks=n)
            return start, start + timedelta(days=1)
        if unit == "month":
            start = _month(now.year, now.month - n)
            return start, _month(start.year, start.month + 1)
        start = datetime(now.year - n, 1, 1, tzinfo=timezone.utc)
        return start, datetime(start.year + 1, 1, 1, tzinfo=timezone.utc)
    return None


def resolve(expression: str, now: datetime) -> Optional[Resolved]:
    """The interval *expression* names, read at *now*; ``None`` when it is not understood.

    ``since X`` starts at the start of X and stays open, ``until X`` ends where X
    starts, and a bare or ``in X`` period is X itself.
    """
    text = " ".join(expression.casefold().replace(",", " ").split())
    if now.tzinfo is None:
        now = now.replace(tzinfo=timezone.utc)
    now = now.astimezone(timezone.utc)
    for prefix, mode in (
        ("since ", "from"), ("from ", "from"), ("starting ", "from"),
        ("until ", "to"), ("till ", "to"), ("before ", "to"),
        ("in ", "in"), ("during ", "in"),
    ):
        if text.startswith(prefix):
            period = _period(text[len(prefix) :], now)
            if period is None:
                return None
            if mode == "from":
                return Resolved(period[0], None)
            if mode == "to":
                return Resolved(None, period[0])
            return Resolved(*period)
    period = _period(text, now)
    return None if period is None else Resolved(*period)
