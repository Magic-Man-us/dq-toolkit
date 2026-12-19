"""Build native executables for the host without binding to a Python ABI."""

import os
from pathlib import Path
import subprocess
import sys
import sysconfig

from hatchling.builders.hooks.plugin.interface import BuildHookInterface


class NativeCommands(BuildHookInterface):
    def initialize(self, version, build_data):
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
            # An Apple universal2 Python can build a single-architecture Rust binary.
            deployment = os.environ.get("MACOSX_DEPLOYMENT_TARGET", "13.0")
            platform = f"macosx_{deployment.replace('.', '_')}_{os.uname().machine}"
        build_data["pure_python"] = False
        build_data["tag"] = f"py3-none-{platform}"
        files = build_data["force_include"]
        for name in ("dq-sql", "dq-mcp", "dq-ingest", "dq-scan"):
            files[str(target / "release" / name)] = f"dq_toolkit/bin/{name}"
        files[str(root / "config/doc_sets.toml")] = "dq_toolkit/config/doc_sets.toml"
        for source in sorted((root / "data").glob("*.jsonl")):
            files[str(source)] = f"dq_toolkit/data/{source.name}"
