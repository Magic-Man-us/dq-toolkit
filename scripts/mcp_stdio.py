"""Synchronous stdio probe shared by DQ's benchmarks and integration checks."""

import contextlib
import json
import os
import select
import subprocess
import sys
import time
from collections.abc import Callable, Iterator, Mapping
from pathlib import Path
from typing import Any

Json = dict[str, Any]
Rpc = Callable[[str, Json], Json]


@contextlib.contextmanager
def connect(
    binary: Path | str, env: Mapping[str, str], cwd: Path | None = None
) -> Iterator[tuple[Rpc, Json, float]]:
    """Finish MCP initialization before yielding a request function and server info."""
    start = time.perf_counter()
    with subprocess.Popen(
        [binary], env=env, cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as proc:
        assert proc.stdin and proc.stdout
        source, sink = proc.stdout, proc.stdin
        seq = 0

        def rpc(method: str, params: Json) -> Json:
            nonlocal seq
            seq += 1
            message = dict(jsonrpc="2.0", id=seq, method=method, params=params)
            sink.write(json.dumps(message).encode() + b"\n")
            sink.flush()
            if not select.select([source], [], [], 60)[0]:
                raise TimeoutError(f"MCP timed out during {method}")
            response = json.loads(source.readline())
            if (
                response.get("jsonrpc") != "2.0"
                or response.get("id") != seq
                or "result" not in response
            ):
                raise RuntimeError(
                    f"Invalid MCP response to {method}: {response.get('error')}"
                )
            result = response["result"]
            if not isinstance(result, dict):
                raise TypeError(f"Expected an object from {method}")
            return result

        try:
            info = rpc(
                "initialize",
                dict(
                    protocolVersion="2025-06-18",
                    capabilities={},
                    clientInfo=dict(name="dq-check", version="1"),
                ),
            )
            init_ms = (time.perf_counter() - start) * 1000
            if info["protocolVersion"] != "2025-06-18":
                raise RuntimeError("Unexpected MCP protocol version")
            sink.write(b'{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
            sink.flush()
            yield rpc, info, init_ms
        finally:
            sink.close()
            try:
                status = proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise
            if status and sys.exc_info()[0] is None:
                raise subprocess.CalledProcessError(status, proc.args)


if __name__ == "__main__":
    with connect(sys.argv[1], os.environ) as (invoke, server, _):
        if len(sys.argv) == 2:
            print(server["serverInfo"]["version"])
        else:
            print(json.dumps(invoke(sys.argv[2], json.loads(sys.argv[3]))))
