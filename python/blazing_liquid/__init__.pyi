from typing import Any, TypedDict, final

class LiquidError(Exception): ...

class Limits(TypedDict, total=False):
    render_length: int
    render_score: int
    assign_score: int
    cumulative_render_score: int
    cumulative_assign_score: int
    filter_score: int

@final
class Partials:
    """Precompiled partials, shareable between templates."""
    def __new__(cls, sources: dict[str, str]) -> Partials: ...

@final
class Template:
    """Raises `LiquidError` if `source` is invalid."""
    def __new__(cls, source: str, partials: Partials | None = None) -> Template: ...
    def variables(self) -> list[str]:
        """The variables that the template may read from its data, each once, in order of appearance.

        Those it always sets before it reads them are left out, and partials are not looked into.
        `self` stands for any variable, as in `{{ self[name] }}`.
        """
    def render(
        self,
        data: dict[str, Any] | None = None,
        *,
        strict: bool = False,
        now: float | None = None,
        utc_offset: int = 0,
        limits: Limits | None = None,
    ) -> str:
        """Renders with `data`, of which only what the template uses is read.

        dict, list, tuple, str, int, float, bool and None are understood directly. Other objects
        are replaced by the result of their `__liquid__()` method, or else by `str(object)`.

        strict: raise the first render error instead of writing it into the output.
        now: Unix time used by `'now' | date`.
        utc_offset: local time zone, in seconds east of UTC.
        """
