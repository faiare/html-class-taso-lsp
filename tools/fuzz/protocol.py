"""言語サーバーの相手。届いたメッセージを、LSP 3.18 の metaModel と照合する。"""

import json
import queue
import subprocess
import threading
import time
from pathlib import Path
from urllib.parse import quote, unquote

ROOT = Path(__file__).resolve().parents[2]


def model():
    """試験のクレート（taso-lsp-testing）に入っている metaModel。"""
    command = ["cargo", "metadata", "--locked", "--format-version", "1"]
    listed = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout
    packages = json.loads(listed)["packages"]
    manifest = next(one["manifest_path"] for one in packages if one["name"] == "taso-lsp-testing")
    return json.loads((Path(manifest).parent / "src/metaModel.json").read_text(encoding="utf-8"))


MODEL = model()
KINDS = {
    kind: {item["name"]: item for item in MODEL[kind]}
    for kind in ["structures", "enumerations", "typeAliases"]
}
RESULTS = {item["method"]: item["result"] for item in MODEL["requests"]}
PARAMS = {
    item["method"]: item.get("params") for item in MODEL["requests"] + MODEL["notifications"]
}


class Failure(Exception):
    """見つけた誤り。"""


def uri_of(path):
    return "file://" + quote(str(path), safe="/-._~")


def path_of(uri):
    return Path(unquote(uri[len("file://") :])) if uri.startswith("file://") else None


def properties(name):
    """継承したものも含む、構造の項目。"""
    structure = KINDS["structures"][name]
    found = {}
    for parent in structure.get("extends", []) + structure.get("mixins", []):
        found.update(properties(parent["name"]))
    found.update((item["name"], item) for item in structure["properties"])
    return found


def fits(kind, value):
    """`value` が、metaModel の型 `kind` か。"""
    of = kind["kind"]
    if of == "base":
        name = kind["name"]
        if name in ("string", "URI", "DocumentUri"):
            return isinstance(value, str)
        if name == "boolean":
            return isinstance(value, bool)
        if name == "null":
            return value is None
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            return False
        return name == "decimal" or value == int(value) and (name == "integer" or value >= 0)
    if of == "array":
        return isinstance(value, list) and all(fits(kind["element"], one) for one in value)
    if of == "map":
        return isinstance(value, dict) and all(fits(kind["value"], one) for one in value.values())
    if of == "or":
        return any(fits(one, value) for one in kind["items"])
    if of == "tuple":
        return (
            isinstance(value, list)
            and len(value) == len(kind["items"])
            and all(map(fits, kind["items"], value))
        )
    if of == "stringLiteral":
        return value == kind["value"]
    if of == "literal":
        return isinstance(value, dict)
    assert of == "reference", kind
    name = kind["name"]
    if name in ("LSPAny", "LSPObject", "LSPArray"):
        return True
    if name in KINDS["typeAliases"]:
        return fits(KINDS["typeAliases"][name]["type"], value)
    if name in KINDS["enumerations"]:
        listed = KINDS["enumerations"][name]
        known = any(one["value"] == value for one in listed["values"])
        return known or listed.get("supportsCustomValues") and fits(listed["type"], value)
    if not isinstance(value, dict):
        return False
    known = properties(name)
    return all(key in known for key in value) and all(
        fits(item["type"], value[key]) if key in value else item.get("optional", False)
        for key, item in known.items()
    )


class Server:
    """サーバー 1 つ。応えたものは `answers` に、番号ごとに入る。"""

    def __init__(self, executable, params):
        self.process = subprocess.Popen(
            [executable], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE
        )
        self.incoming = queue.Queue()
        self.stderr = []
        self.readers = [
            threading.Thread(target=self._read, daemon=True),
            threading.Thread(target=self._read_errors, daemon=True),
        ]
        for reader in self.readers:
            reader.start()
        self.last = 0
        # 番号ごとの、メソッドと送った時刻。
        self.pending = {}
        # 番号ごとの、応答と、かかった秒数。
        self.answers = {}
        self.capabilities = self.ask("initialize", params, 30)["capabilities"]
        self.notify("initialized", {})

    def _read(self):
        output = self.process.stdout
        while True:
            length = 0
            while True:
                line = output.readline()
                if not line:
                    self.incoming.put((time.monotonic(), None))
                    return
                if line == b"\r\n":
                    break
                if line.startswith(b"Content-Length: "):
                    length = int(line[16:])
            self.incoming.put((time.monotonic(), json.loads(output.read(length))))

    def _read_errors(self):
        for line in self.process.stderr:
            self.stderr.append(line.decode("utf-8", "replace"))

    def _write(self, message):
        body = json.dumps({"jsonrpc": "2.0", **message}, ensure_ascii=False)
        # 対になっていないサロゲートは、JSON の `\ud800` でも送れない。
        body = body.encode("utf-8", "replace")
        try:
            self.process.stdin.write(b"Content-Length: %d\r\n\r\n%s" % (len(body), body))
            self.process.stdin.flush()
        except BrokenPipeError:
            self.fail("サーバーが終わっていた")

    def fail(self, message):
        code = self.process.poll()
        self.process.kill()
        for reader in self.readers:
            reader.join(5)
        ended = [] if code is None else [f"終了コード {code}"]
        raise Failure("\n".join([message, *ended, *self.stderr[-20:]]))

    def notify(self, method, params):
        self._write({"method": method, "params": params})

    def send(self, method, params):
        self.last += 1
        self.pending[self.last] = (method, time.monotonic())
        self._write({"id": self.last, "method": method, "params": params})
        return self.last

    def ask(self, method, params, seconds=10):
        """答えの `result`。誤りの応答なら `Failure`。"""
        answer, _ = self.wait(self.send(method, params), seconds)
        if "error" in answer:
            self.fail(f"{method} に誤りで応えた: {answer['error']}")
        return answer["result"]

    def wait(self, number, seconds=10):
        """`number` への応答と、かかった秒数。"""
        until = time.monotonic() + seconds
        while number not in self.answers:
            try:
                self._take(*self.incoming.get(timeout=max(until - time.monotonic(), 0.001)))
            except queue.Empty:
                self.fail(f"{seconds} 秒待っても応えない: {self.pending[number][0]}")
        return self.answers.pop(number)

    def _take(self, at, message):
        if message is None:
            self.fail("サーバーが途中で終わった")
        method = message.get("method")
        if method is not None:
            params = PARAMS.get(method, False)
            if params is False or params and not fits(params, message.get("params")):
                self.fail(f"仕様に合わない: {message}")
            if "id" in message:
                self._write({"id": message["id"], "result": None})
            return
        if message["id"] not in self.pending:
            self.fail(f"待っていない応答か、2 度目の応答: {message}")
        method, sent = self.pending.pop(message["id"])
        if ("result" in message) == ("error" in message):
            self.fail(f"result と error のどちらか 1 つでない: {message}")
        if "result" in message and not fits(RESULTS[method], message["result"]):
            self.fail(f"{method} の答えが仕様に合わない: {str(message)[:2000]}")
        if message.get("error", {}).get("code") == -32603:
            self.fail(f"{method} で落ちた: {message}")
        self.answers[message["id"]] = (message, at - sent)

    def finish(self):
        """`shutdown` と `exit` で終わらせ、標準エラーに落ちた跡がないことを確かめる。"""
        self.ask("shutdown", None)
        self.notify("exit", None)
        try:
            code = self.process.wait(5)
        except subprocess.TimeoutExpired:
            self.fail("exit の後も終わらない")
        for reader in self.readers:
            reader.join(5)
        if self.pending:
            self.fail(f"応えなかった要求: {self.pending}")
        if code != 0 or any("panicked" in line for line in self.stderr):
            self.fail(f"終了コード {code}")

    def kill(self):
        self.process.kill()
        self.process.wait()


def default_server():
    return str(ROOT / "target/release/html-class-taso-lsp")
