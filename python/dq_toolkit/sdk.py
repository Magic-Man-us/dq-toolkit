"""One-shot searches against the index shared with the DQ commands."""

from pathlib import Path
import subprocess
import sys
from typing import Annotated

from pydantic import BaseModel, ConfigDict, Field, StringConstraints, ValidationError

if sys.version_info >= (3, 11):
    from enum import StrEnum
else:
    from strenum import StrEnum


__all__ = (
    "Kind",
    "Mode",
    "SearchError",
    "SearchHit",
    "SearchPage",
    "SearchRequest",
    "search",
)


class Mode(StrEnum):
    """Search by keywords, vector similarity or a combination of both."""

    HYBRID = "hybrid"
    LEXICAL = "lexical"
    VECTOR = "vector"


class Kind(StrEnum):
    """The source of a record, either documentation or code."""

    DOC = "doc"
    CODE = "code"


_Query = Annotated[
    str, StringConstraints(strip_whitespace=True, min_length=1, pattern=r"^[^\x00]+$")
]
_Filter = Annotated[
    str, StringConstraints(strip_whitespace=True, pattern=r"^[^-\x00][^\x00]*$")
]
_Limit = Annotated[int, Field(strict=True, ge=1, le=50)]


class SearchRequest(BaseModel):
    """Immutable query and optional source filters. Limit results to 1–50 per call."""

    model_config = ConfigDict(extra="forbid", frozen=True)

    query: _Query
    site: _Filter | None = None
    category: _Filter | None = None
    kind: Kind | None = None
    mode: Mode | None = None
    limit: _Limit = 5


class SearchHit(BaseModel):
    """A matching record with its citation URL, revision and retrieval command."""

    id: str
    revision: str
    kind: Kind
    repo: str
    path: str
    lang: str
    signature: str
    url: str
    snippet: str
    truncated: bool
    retrieve: str


class SearchPage(BaseModel):
    """Ranked hits, result count, effective search mode and optional engine message."""

    results: list[SearchHit]
    total: int
    mode: Mode
    note: str | None = None


class SearchError(RuntimeError):
    """The local engine could not return a valid search result."""


def search(request: SearchRequest) -> SearchPage:
    """Search the local index once and return a page, possibly with no hits.

    Each call starts the bundled dq-sql process. Raises SearchError if the
    command fails, exceeds 30 seconds or returns an invalid response.
    """
    binary = Path(__file__).resolve().parent / "bin" / "dq-sql"
    args = [str(binary), "search", "--json", "-k", str(request.limit)]
    for name, value in request.model_dump(
        mode="json", exclude={"query", "limit"}, exclude_none=True
    ).items():
        args.extend([f"--{name}", value])
    args.extend(["--", request.query])
    try:
        result = subprocess.run(args, capture_output=True, timeout=30, check=True)
        page = SearchPage.model_validate_json(result.stdout)
    except subprocess.CalledProcessError as exc:
        raise SearchError(
            exc.stderr.decode(errors="replace").strip() or "DQ search failed"
        ) from exc
    except subprocess.TimeoutExpired as exc:
        raise SearchError("DQ search exceeded 30 seconds") from exc
    except OSError as exc:
        raise SearchError(
            "Cannot launch dq-sql. Install a built dq-toolkit wheel."
        ) from exc
    except ValidationError as exc:
        raise SearchError("Invalid response from dq-sql") from exc
    page.note = result.stderr.decode(errors="replace").strip() or None
    return page
