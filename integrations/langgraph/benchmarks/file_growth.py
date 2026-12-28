"""File growth of a 100-turn chat graph: TiramemsuSaver against SqliteSaver.

Each turn appends a user message and a reply to a ``messages`` channel, so the
channel grows every step, the worst case for a saver that stores each version.

    python benchmarks/file_growth.py [turns]
"""

from __future__ import annotations

import os
import sqlite3
import sys
import tempfile
from typing import Annotated, Any, TypedDict

from langchain_core.messages import AIMessage, HumanMessage
from langgraph.checkpoint.sqlite import SqliteSaver
from langgraph.graph import END, START, StateGraph
from langgraph.graph.message import add_messages
from tiramemsu import Database

from tiramemsu_langgraph import TiramemsuSaver


class Chat(TypedDict):
    messages: Annotated[list[Any], add_messages]


def reply(state: Chat) -> Chat:
    last = state["messages"][-1].content
    return {"messages": [AIMessage(content=f"You said: {last}. " + "A typical reply sentence. " * 4)]}


def app(saver: Any) -> Any:
    g = StateGraph(Chat)
    g.add_node("reply", reply)
    g.add_edge(START, "reply")
    g.add_edge("reply", END)
    return g.compile(checkpointer=saver)


def size(path: str) -> int:
    return sum(os.path.getsize(p) for p in (path, path + "-wal", path + "-shm") if os.path.exists(p))


def run(saver: Any, turns: int) -> None:
    graph = app(saver)
    config = {"configurable": {"thread_id": "chat"}}
    for i in range(turns):
        graph.invoke({"messages": [HumanMessage(content=f"message number {i} about my day")]}, config)


def main() -> None:
    turns = int(sys.argv[1]) if len(sys.argv) > 1 else 100
    d = tempfile.mkdtemp()

    sqlite_path = os.path.join(d, "sqlite.db")
    conn = sqlite3.connect(sqlite_path, check_same_thread=False)
    run(SqliteSaver(conn), turns)
    conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    conn.close()

    tm_path = os.path.join(d, "tiramemsu.db")
    db = Database(tm_path, text_index=True)
    saver = TiramemsuSaver(db)
    run(saver, turns)
    checkpoints = len(list(saver.list({"configurable": {"thread_id": "chat"}})))
    transactions = db.resolve("now")
    del saver, db

    s, t = size(sqlite_path), size(tm_path)
    print(f"turns: {turns}, checkpoints: {checkpoints}, tiramemsu transactions: {transactions}")
    print(f"SqliteSaver:    {s / 1024:8.1f} KiB")
    print(f"TiramemsuSaver: {t / 1024:8.1f} KiB  ({t / s:.1f}x)")


if __name__ == "__main__":
    main()
