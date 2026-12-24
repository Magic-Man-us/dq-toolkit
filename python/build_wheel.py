"""Build native executables for the host without binding to a Python ABI."""

import os
from pathlib import Path
import subprocess
import sys
import sysconfig
from typing import Any

if sys.version_info >= (3, 11):
    import tomllib
else:
    import tomli as tomllib

from hatchling.builders.hooks.plugin.interface import BuildHookInterface


class NativeCommands(BuildHookInterface):
    """Bundle the native commands and explicitly declared datasets."""

    def initialize(self, version: str, build_data: dict[str, Any]) -> None:
        """Use the same public dataset list for the wheel and sdist."""
        if sys.platform not in {"linux", "darwin"}:
            raise RuntimeError("DQ supports Linux and macOS")
        root = Path(self.root)
        target = root / "target"
        subprocess.run(
            [
                "cargo",
                "build",
                "--workspace",
                "--bins",
                "--release",
                "--locked",
                "--target-dir",
                str(target),
            ],
            cwd=root,
            check=True,
        )
        platform = sysconfig.get_platform().replace("-", "_").replace(".", "_")
        if sys.platform == "darwin":
            # A universal2 Python can build a single-architecture binary.
            deployment = os.environ.get("MACOSX_DEPLOYMENT_TARGET", "13.0")
            tag = deployment.replace(".", "_")
            platform = f"macosx_{tag}_{os.uname().machine}"
        build_data["pure_python"] = False
        build_data["tag"] = f"py3-none-{platform}"
        files = build_data["force_include"]
        for name in ("dq-sql", "dq-mcp", "dq-ingest", "dq-scan"):
            files[str(target / "release" / name)] = f"dq_toolkit/bin/{name}"
        registry = "config/doc_sets.toml"
        files[str(root / registry)] = f"dq_toolkit/{registry}"
        config = tomllib.loads((root / "pyproject.toml").read_text())
        targets = config["tool"]["hatch"]["build"]["targets"]
        for entry in targets["sdist"]["include"]:
            if not entry.startswith("/data/"):
                continue
            source = root / entry[1:]
            if (
                source.parent != root / "data"
                or source.is_symlink()
                or not source.is_file()
                or source.suffix != ".jsonl"
            ):
                raise ValueError(f"Invalid public dataset {entry}")
            files[str(source)] = f"dq_toolkit/data/{source.name}"
