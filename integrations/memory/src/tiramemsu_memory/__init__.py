"""Framework memory on tiramemsu: CrewAI (``tiramemsu_memory.crewai``) and LlamaIndex
(``tiramemsu_memory.llamaindex``) over one shared record encoding
(``tiramemsu_memory.records``). Install the framework with its extra:
``pip install "tiramemsu-memory[crewai]"`` or ``"tiramemsu-memory[llamaindex]"``."""

from .records import (
    BASE,
    DEFAULT_MODEL,
    EVIDENCE_KEY,
    DimensionError,
    Evidence,
    Record,
    RecordStore,
    in_scope,
    norm_scope,
    record_iri,
    scope_graph,
)

__version__ = "0.16.0"

__all__ = [
    "BASE",
    "DEFAULT_MODEL",
    "EVIDENCE_KEY",
    "DimensionError",
    "Evidence",
    "Record",
    "RecordStore",
    "__version__",
    "in_scope",
    "norm_scope",
    "record_iri",
    "scope_graph",
]
