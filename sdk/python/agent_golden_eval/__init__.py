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

    def evaluate(
        self,
        store: str | Path,
        kit: str | Path | None = None,
        judge_command: str | Path | None = None,
    ) -> list[Any]:
        args = ["evaluate", "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        if judge_command is not None:
            args.extend(["--judge-command", str(judge_command)])
        return json.loads(self._run(*args))

    def init(
        self,
        agent_id: str,
        output: str | Path = "eval-kit.yaml",
        *,
        endpoint: str | None = None,
        service_name: str | None = None,
        store: str | Path = ".golden-store",
    ) -> dict[str, Any]:
        args = ["init", "--agent-id", agent_id, "--out", str(output), "--store", str(store)]
        if endpoint is not None:
            args.extend(["--endpoint", endpoint])
        if service_name is not None:
            args.extend(["--service-name", service_name])
        return json.loads(self._run(*args))

    def health(self, url: str = "http://127.0.0.1:4318/health") -> dict[str, Any]:
        return json.loads(self._run("health", "--url", url))

    def ingest(
        self,
        input_file: str | Path,
        store: str | Path,
        kit: str | Path | None = None,
    ) -> str:
        args = ["ingest", "--input", str(input_file), "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        return self._run(*args)

    def bundle(self, store: str | Path, kit: str | Path | None = None) -> dict[str, Any]:
        args = ["bundle", "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        return json.loads(self._run(*args))

    def cluster(self, store: str | Path, kit: str | Path | None = None) -> list[Any]:
        args = ["cluster", "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        return json.loads(self._run(*args))

    def snapshot(self, store: str | Path, kit: str | Path | None = None) -> str:
        args = ["snapshot", "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        return self._run(*args)

    def daily(self, store: str | Path, kit: str | Path | None = None) -> dict[str, Any]:
        args = ["daily", "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        return json.loads(self._run(*args))

    def graduate(self, store: str | Path, kit: str | Path | None = None) -> dict[str, Any]:
        args = ["graduate", "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        return json.loads(self._run(*args))

    def export_dag(self, store: str | Path, kit: str | Path | None = None) -> str:
        args = ["export-dag", "--store", str(store)]
        if kit is not None:
            args.extend(["--kit", str(kit)])
        return self._run(*args)

    def purge(self, store: str | Path, before_days: int = 30) -> str:
        return self._run(
            "purge", "--store", str(store), "--before-days", str(before_days)
        )

    def benchmark(self, cases: int = 500) -> dict[str, Any]:
        return json.loads(self._run("benchmark", "--cases", str(cases)))


__all__ = ["GoldenEval"]
