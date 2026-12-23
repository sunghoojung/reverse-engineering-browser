"""A folder a solver can work in without the repository: its captures, the tools and the brief."""

from __future__ import annotations

from pathlib import Path
import shutil

from vmre_kit.mcp import TARGET

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BINARIES = ("reb-api", "origin-trace-backend")


def kit(cases: list[str], captures: Path, to: Path, binaries: Path = TARGET) -> None:
    if to.is_relative_to(ROOT):
        raise RuntimeError("choose a folder outside the repository, where the answers are")
    if to.exists() and any(to.iterdir()):
        raise RuntimeError(f"{to} is not empty")
    needed = [captures / "solver" / name / "session" for name in cases] + [binaries / name for name in BINARIES]
    missing = [str(path) for path in needed if not path.exists()]
    if missing:
        raise RuntimeError("missing: " + ", ".join(missing))
    for name in cases:
        shutil.copytree(captures / "solver" / name, to / name)
    # The tools find both at this place under their own root.
    target = to / "apps/origin-trace-backend/target/debug"
    target.mkdir(parents=True)
    for name in BINARIES:
        shutil.copy2(binaries / name, target / name)
    (to / "tools").mkdir()
    for name in ("vmre.py", "open-session.py"):
        shutil.copy(ROOT / "tools" / name, to / "tools")
    shutil.copytree(ROOT / "tools/vmre_kit", to / "tools/vmre_kit", ignore=shutil.ignore_patterns("__pycache__"))
    shutil.copy(ROOT / "docs/development/agent-swarm-playbook.md", to)
    shutil.copy(ROOT / "tools/vmre_kit/README.md", to / "vmre.md")
    brief = (HERE / "SOLVER.md").read_text().replace("{KIT}", str(to)).replace("{CASES}", ", ".join(cases))
    (to / "SOLVER.md").write_text(brief)
