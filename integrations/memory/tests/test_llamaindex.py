from __future__ import annotations

from typing import Any, List

import pytest
from llama_index.core.base.llms.types import ChatMessage, ImageBlock, TextBlock
from llama_index.core.llms import MockLLM
from llama_index.core.memory import Memory
from llama_index.core.storage.chat_store.base_db import MessageStatus
from tiramemsu import Database, Stmt

from tiramemsu_memory.llamaindex import (
    P_STATUS,
    TiramemsuChatStore,
    TiramemsuMemoryBlock,
    message_iri,
)
from tiramemsu_memory.records import LAYER, P_CONTENT, Record, scope_graph

from .conftest import latest, topic_embed


def split(text: str) -> List[str]:
    return text.split()


@pytest.fixture
def chat(db: Database) -> TiramemsuChatStore:
    return TiramemsuChatStore(db, author="agent")


def user(text: str, **kw: Any) -> ChatMessage:
    return ChatMessage(role="user", content=text, additional_kwargs=kw)


def bot(text: str) -> ChatMessage:
    return ChatMessage(role="assistant", content=text)


def retraction_reasons(db: Database, node: Any) -> set:
    rows = db.history().sparql(
        f"""SELECT ?why WHERE {{ <{node.value}> ?p ?o ~ ?r . ?r tm:txRetracted ?tr . ?tr sys:reason ?why }}"""
    )
    return {str(r["why"]) for r in rows}


# @tg: verifies:: [[openspec:llamaindex-memory#Chat store keeps every message#Ordered history]]
async def test_ordered_history(chat: TiramemsuChatStore) -> None:
    await chat.add_message("s1", user("hello"))
    await chat.add_messages("s1", [bot("hi, how can I help?"), user("book Lisbon", ticket=7)])
    msgs = await chat.get_messages("s1")
    assert [(m.role.value, m.content) for m in msgs] == [
        ("user", "hello"),
        ("assistant", "hi, how can I help?"),
        ("user", "book Lisbon"),
    ]
    assert msgs[2].additional_kwargs == {"ticket": 7}
    assert [m.content for m in await chat.get_messages("s1", limit=1, offset=1)] == ["hi, how can I help?"]
    assert await chat.get_keys() == ["s1"]
    assert await chat.count_messages("s1") == 3


async def test_non_text_blocks_round_trip(chat: TiramemsuChatStore) -> None:
    msg = ChatMessage(role="user", blocks=[TextBlock(text="look"), ImageBlock(url="https://example.com/a.png")])
    await chat.add_message("s1", msg)
    [back] = await chat.get_messages("s1")
    assert back.blocks[0] == TextBlock(text="look") and isinstance(back.blocks[1], ImageBlock)
    assert str(back.blocks[1].url) == "https://example.com/a.png"


# @tg: verifies:: [[openspec:llamaindex-memory#Chat store keeps every message#Deleted message in history]]
async def test_deleted_message_in_history(db: Database, chat: TiramemsuChatStore) -> None:
    await chat.add_messages("s1", [user("first"), bot("second"), user("third")])
    removed = await chat.delete_oldest_messages("s1", 1)
    assert [m.content for m in removed] == ["first"]
    assert [m.content for m in await chat.get_messages("s1")] == ["second", "third"]
    node = message_iri("s1", 1)
    assert [str(st.o) for st in db.history().triples(s=node) if st.p.value.endswith("chat/content")] == ["first"]
    assert retraction_reasons(db, node) == {"delete_oldest_messages s1 n=1"}
    # delete by id (the position), by status, and replace all
    gone = await chat.delete_message("s1", 2)
    assert gone is not None and gone.content == "second"
    assert await chat.delete_message("s1", 2) is None
    assert retraction_reasons(db, message_iri("s1", 2)) == {"delete_message s1 2"}
    await chat.set_messages("s1", [user("fresh")])
    assert [m.content for m in await chat.get_messages("s1")] == ["fresh"]
    assert retraction_reasons(db, message_iri("s1", 3)) == {"set_messages s1"}
    await chat.delete_messages("s1")
    assert await chat.count_messages("s1", status=None) == 0
    assert len(db.history().triples(p=P_STATUS)) == 4  # nothing was deleted


# @tg: verifies:: [[openspec:llamaindex-memory#Archive is a status change#Archived messages]]
async def test_archived_messages(db: Database, chat: TiramemsuChatStore) -> None:
    await chat.add_messages("k", [user(f"m{i}") for i in range(5)])
    archived = await chat.archive_oldest_messages("k", 2)
    assert [m.content for m in archived] == ["m0", "m1"]
    assert await chat.count_messages("k") == 3
    assert await chat.count_messages("k", status=MessageStatus.ARCHIVED) == 2
    assert await chat.count_messages("k", status=None) == 5
    for pos in (1, 2):
        statuses = db.history().triples(s=message_iri("k", pos), p=P_STATUS)
        by_kind = {(str(st.o), st.ret_kind) for st in statuses}
        assert by_kind == {("active", "supersede"), ("archived", None)}
    assert [m.content for m in await chat.get_messages("k", status=MessageStatus.ARCHIVED)] == ["m0", "m1"]


async def test_past_chat_store_refuses_writes(db: Database, chat: TiramemsuChatStore) -> None:
    await chat.add_messages("s1", [user("one")])
    t = latest(db)
    await chat.add_messages("s1", [user("two")])
    past = chat.as_of(tx=t)
    assert [m.content for m in await past.get_messages("s1")] == ["one"]
    with pytest.raises(PermissionError):
        await past.add_message("s1", user("x"))
    with pytest.raises(PermissionError):
        await past.delete_messages("s1")
    assert latest(db) == t + 1


@pytest.fixture
def block(db: Database) -> TiramemsuMemoryBlock:
    return TiramemsuMemoryBlock(db, embed_fn=topic_embed, tokenizer_fn=split, scope="/agent", priority=1)


# @tg: verifies:: [[openspec:llamaindex-memory#Memory block recalls with evidence#Recall shows provenance]]
async def test_recall_shows_provenance(block: TiramemsuMemoryBlock) -> None:
    await block.aput(
        [user("Ana is vegetarian", confidence=0.9), bot("Noted: food preferences")],
        session_id="s7",
    )
    text = await block.aget([user("what does Ana eat?")])
    first = text.split("\n")[0]
    assert "Ana is vegetarian" in first
    assert "source: s7" in first and "confidence: 0.9" in first and "confirmations: 0" in first
    assert "recorded: 20" in first and first.endswith("Z)")
    assert await block.aget([]) == ""


# @tg: verifies:: [[openspec:llamaindex-memory#Memory block recalls with evidence#Truncate by rank]]
async def test_truncate_by_rank(block: TiramemsuMemoryBlock) -> None:
    await block.aput(
        [user("Ana likes Lisbon"), user("Ana wants a window seat"), user("Ana is on a budget")],
        session_id="s1",
    )
    text = await block.aget([user("Ana lisbon seat budget")])
    lines = text.split("\n")
    assert len(lines) == 3
    truncated = await block.atruncate(text, len(split(lines[-1])))
    assert truncated == "\n".join(lines[:2])
    assert await block.atruncate(text, 10_000) is None


# @tg: verifies:: [[openspec:llamaindex-memory#Memory block stores flushed messages#Flushed messages become records]]
async def test_flushed_messages_become_records(db: Database, chat: TiramemsuChatStore, block: TiramemsuMemoryBlock) -> None:
    memory = Memory.from_defaults(
        session_id="s9",
        chat_store=chat,
        memory_blocks=[block],
        token_limit=40,
        chat_history_token_ratio=0.5,
        token_flush_size=8,
        tokenizer_fn=split,
    )
    llm = MockLLM(max_tokens=6)
    for question in ("Ana flies to Lisbon in May please", "Ana prefers a window seat near the front"):
        await memory.aput(user(question))
        reply = await llm.achat(await memory.aget())
        await memory.aput(ChatMessage(role="assistant", content=reply.message.content or "ok"))
    records = block.records.records("/agent")
    assert len(records) == 2
    assert [m.content for m in await chat.get_messages("s9", status=MessageStatus.ARCHIVED)] == [
        r.content for r in sorted(records, key=lambda r: r.eid or 0)
    ]
    for r in records:
        full = block.records.get(r.id, layers=True)
        assert full is not None and full.layers["session"] == "s9" and full.source == "s9"
        assert full.layers["role"] in ("user", "assistant")
    assert block.records.unembedded() == []
    # the block's recall is part of what Memory hands the model next
    context = await memory.aget()
    assert any("Lisbon" in (m.content or "") and "source: s9" in (m.content or "") for m in context)
    # records are in the block's scope graph, with role layers on the content
    members = set(db.now().graph_members(scope_graph("/agent")))
    content = [st for st in db.now().triples(p=P_CONTENT) if st.eid in members]
    assert len(content) == 2
    roles = {str(st.o) for c in content for st in db.now().triples(s=Stmt(c.eid)) if st.p.value == LAYER + "role"}
    assert roles <= {"user", "assistant"} and roles


# @tg: verifies:: [[openspec:llamaindex-memory#Memory block stores flushed messages#Writer hook]]
async def test_writer_hook(db: Database) -> None:
    received: List[List[ChatMessage]] = []

    async def writer(messages: List[ChatMessage]) -> None:
        received.append(messages)

    block = TiramemsuMemoryBlock(db, writer=writer, embed_fn=topic_embed)
    before = latest(db)
    await block.aput([user("Ana is vegetarian")], session_id="s7")
    assert [[m.content for m in batch] for batch in received] == [["Ana is vegetarian"]]
    assert latest(db) == before and db.now().triples(p=P_CONTENT) == []


async def test_past_block_refuses_writes(db: Database, block: TiramemsuMemoryBlock) -> None:
    await block.aput([user("Ana is vegetarian")], session_id="s7")
    past = block.as_of(tx=latest(db))
    assert "Ana is vegetarian" in await past.aget([user("Ana food")])
    with pytest.raises(PermissionError):
        await past.aput([user("x")])


async def test_block_with_llamaindex_embedding(db: Database) -> None:
    from llama_index.core.embeddings import MockEmbedding

    block = TiramemsuMemoryBlock(db, embed_fn=MockEmbedding(embed_dim=8), scope="/m")
    await block.aput([user("Ana is vegetarian")], session_id="s1")
    assert block.records.unembedded() == []
    assert "Ana is vegetarian" in await block.aget([user("Ana")])
    assert isinstance(block.records.records("/m")[0], Record)
