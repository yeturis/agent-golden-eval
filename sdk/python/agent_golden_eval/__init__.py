"""Thin Python wrapper for the agent-golden-eval Rust CLI."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path
from typing import Any


class GoldenEval:
    def __init__(self, executable: str | Path = "agent-golden-eval") -> None:
        self.executable = str(executable)

    def _run(self, *arguments: str) -> str:
        completed = subprocess.run(
            [self.executable, *arguments],
            check=True,
            capture_output=True,
            text=True,
        )
        return completed.stdout

    def evaluate(self, store: str | Path, kit: str | Path | None = None, judge_command: str | Path | None = None) -> list[Any]:
        args = ["evaluate", "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        if judge_command is not None:
            args.extend(["--judge-command", str(judge_command)])
        return json.loads(self._run(*args))

    def ingest(self, input_file: str | Path, store: str | Path) -> str:
        return self._run("ingest", "--input", str(input_file), "--store", str(store))

    def bundle(self, store: str | Path) -> dict[str, Any]:
        return json.loads(self._run("bundle", "--store", str(store)))

    def cluster(self, store: str | Path) -> list[Any]:
        return json.loads(self._run("cluster", "--store", str(store)))

    def snapshot(self, store: str | Path) -> str:
        return self._run("snapshot", "--store", str(store))

    def daily(self, store: str | Path) -> dict[str, Any]:
        return json.loads(self._run("daily", "--store", str(store)))

    def graduate(self, store: str | Path) -> dict[str, Any]:
        return json.loads(self._run("graduate", "--store", str(store)))

    def export_dag(self, store: str | Path) -> str:
        return self._run("export-dag", "--store", str(store))


__all__ = ["GoldenEval"]
