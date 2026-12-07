"""Probe official Cangjie language server formatting capabilities over stdio."""
import json
import os
from pathlib import Path
from queue import Empty, Queue
import shutil
import subprocess
import tempfile
from threading import Thread
import time

server = shutil.which("LSPServer")
sdk = Path(os.environ["CANGJIE_HOME"]).resolve()
assert server and Path(server).resolve().is_relative_to(sdk), (server, sdk)
methods = ("textDocument/formatting", "textDocument/rangeFormatting")
capkeys = ("documentFormattingProvider", "documentRangeFormattingProvider")
source = "package wincprobe\n\nmain(){println(1+2)}\n"


def collect(pipe, queue):
    while True:
        headers = {}
        while (line := pipe.readline()).strip():
            if b":" in line:
                name, value = line.split(b":", 1)
                headers[name.lower()] = value.strip()
        if not line:
            return
        if b"content-length" in headers:
            chunk = pipe.read(int(headers[b"content-length"]))
            queue.put(json.loads(chunk))

with tempfile.TemporaryDirectory(prefix="winc-cjfmt-probe-") as tmp:
    root = Path(tmp)
    subprocess.run(["cjpm", "init", "--name", "wincprobe"], cwd=root, check=True)
    path = root / "src" / "main.cj"
    path.write_text(source)
    proc = subprocess.Popen(
        [server, "--enable-log=false"], cwd=root, stdin=subprocess.PIPE,
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    )
    received = Queue()
    Thread(target=collect, args=(proc.stdout, received), daemon=True).start()
    registrations, responses = [], {}

    def send(method=None, params=None, mid=None, result=None):
        msg = {"jsonrpc": "2.0"}
        if mid is not None:
            msg["id"] = mid
        if method:
            msg.update(method=method, params=params or {})
        else:
            msg["result"] = result
        body = json.dumps(msg, separators=(",", ":")).encode()
        proc.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
        proc.stdin.flush()

    def process(message):
        if "method" not in message and "id" in message:
            responses[message["id"]] = message
        if message.get("method") == "client/registerCapability":
            registrations.extend(message.get("params", {}).get("registrations", []))
        if "method" in message and "id" in message:
            result = None
            if message["method"] == "workspace/configuration":
                result = [None] * len(message.get("params", {}).get("items", []))
            send(mid=message["id"], result=result)

    def until(deadline, match=lambda: False):
        while (remaining := deadline - time.monotonic()) > 0 and not match():
            try:
                process(received.get(timeout=remaining))
            except Empty:
                break

    try:
        send("initialize", {
            "processId": os.getpid(), "rootUri": root.as_uri(),
            "workspaceFolders": [{"uri": root.as_uri(), "name": "wincprobe"}],
            "capabilities": {
                "workspace": {"workspaceFolders": True, "configuration": True},
                "textDocument": {
                    "formatting": {"dynamicRegistration": True},
                    "rangeFormatting": {"dynamicRegistration": True},
                    "publishDiagnostics": {"versionSupport": False},
                },
            },
            "initializationOptions": {
                "multiModuleOption": {root.as_uri(): {
                    "name": "wincprobe", "src_path": (root / "src").as_uri(),
                    "combined": False, "requires": {},
                }},
                "targetLib": str(root / "target/release"),
                "modulesHomeOption": str(sdk), "stdLibPathOption": str(sdk / "lib/src"),
                "extensionPath": str(sdk), "conditionCompileOption": {},
                "singleConditionCompileOption": {}, "conditionCompilePaths": [],
                "telemetryOption": False,
            },
        }, 1)
        until(time.monotonic() + 20, lambda: 1 in responses)
        assert 1 in responses and "result" in responses[1], responses
        init = responses[1]["result"]
        caps = init["capabilities"]
        send("initialized")
        send("textDocument/didOpen", {"textDocument": {
            "uri": path.as_uri(), "languageId": "Cangjie", "version": 1, "text": source,
        }})
        for i, method in enumerate(methods, 2):
            params = {"textDocument": {"uri": path.as_uri()}, "options": {
                "tabSize": 4, "insertSpaces": True,
            }}
            if i == 3:
                params["range"] = {
                    "start": {"line": 2, "character": 0}, "end": {"line": 3, "character": 0}
                }
            send(method, params, i)
        until(time.monotonic() + 5)
        result = {
            "compiler": subprocess.check_output(["cjc", "--version"], text=True).strip(),
            "serverInfo": init.get("serverInfo"),
            "formatCapabilities": {k: {"present": k in caps, "value": caps.get(k)} for k in capkeys},
            "definitionProvider": caps.get("definitionProvider"),
            "dynamicFormatting": [r for r in registrations if r.get("method") in methods],
            "dynamicMethodsSeen": [r.get("method") for r in registrations],
            "requestResults": {method: responses.get(i, "no response in 5s")
                               for i, method in enumerate(methods, 2)},
        }
        print(json.dumps(result, indent=2))
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()

    # Confirm the standalone formatter accepts a .cj path and edits that path.
    subprocess.run(["cjfmt", "-f", str(path)], cwd=root, check=True)
    formatted = path.read_text()
    assert formatted != source and "1 + 2" in formatted, repr(formatted)
    print("cjfmt rewrote disposable .cj file; standalone formatter confirmed.")
