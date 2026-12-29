#!/usr/bin/env python3
"""サーバーに、でたらめな編集と要求を送り続ける。

    cargo build --release && python3 -I tools/fuzz/fuzz.py [--seed 種] [--count 回数] [ディレクトリ]...

ディレクトリは読むだけで、書かない。なければ、下の `PROJECT` を一時的な場所に作り、ディスクの上でも書き換える。
種ごとに 1 つのサーバーを相手にして、次を確かめる。

- どの要求にもちょうど 1 度、仕様に合う形で、`LIMIT` 秒以内に応える。落ちない。
- 範囲が文書の中にある。
- 候補は、相手の絞り込みで残る。同じ範囲にもう書かれたものを出さない。
- スタイルシートのクラスの候補を選ぶと、その定義が見つかる。
- 編集を重ねた後の答えが、同じ内容を新しいサーバーで開いたときと同じ。

誤りがあれば、種と直前の操作を出して、終了コード 1 で終わる。`--seed 種 --count 1` で、同じ操作を繰り返す。
"""

import argparse
import html
import json
import random
import re
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from protocol import Failure, Server, default_server, path_of, uri_of  # noqa: E402

# 1 つの要求にかけてよい秒数。索引を作り終えてから数える。
LIMIT = 1.0
STEPS = 120
# 一度に開く文書の数と、開く文書の大きさ。
OPENED = 6
LARGEST = 2_000_000
# Tailwind の抽出を待つ秒数。
SETTLED = 30

LANGUAGES = {
    ".html": "html", ".vue": "vue", ".svelte": "svelte", ".astro": "astro", ".php": "php",
    ".tsx": "typescriptreact", ".jsx": "javascriptreact", ".ts": "typescript", ".js": "javascript",
    ".css": "css", ".scss": "scss", ".less": "less",
}  # fmt: skip
STYLES = ("css", "scss", "less")

# 名前だけを合わせた Tailwind。入口の `--x-名前` をクラスとする。失敗すると前の一覧を使い、開き直したときと
# 答えが変わるので、決して失敗しない。
TAILWIND = r"""
exports.__unstable__loadDesignSystem = async css => ({
  theme: { prefix: css.includes('prefix(tw)') ? 'tw' : null },
  getClassList: () => ['p-4', '-m-4', 'w-1/2', ...(css.match(/--x-\w+/g) ?? []).map(name => name.slice(4))]
    .map((name, at) => [name, { modifiers: at % 2 ? ['5', '50'] : [] }]),
  candidatesToCss: names => names.map(name => (/^(?:tw:)?(?:hover:)?(?:p-|--x-|one|two)/.test(name) ? `.a {\n  name: ${JSON.stringify(name)};\n}\n` : null)),
  getVariants: () => [
    { name: 'hover', values: [], isArbitrary: false, hasDash: true },
    { name: 'group', values: ['hover', 'focus'], isArbitrary: true, hasDash: true },
  ],
});
"""
PROJECT = {
    "index.html": '<style>.own { a: b }</style>\n<p class="card own hover:p-4">あ😀</p>\n<b class=\'\'>',
    "src/App.vue": '<template><p class="card title-2"/></template>\n<style lang="scss">.v { .w {} }</style>',
    "src/page.tsx": 'export const A = () => <p className="card p-4 -m-4!">x</p>;\n',
    "src/deep/page.php": '<?php echo 1; ?><p class="deep  one">\n',
    "src/main.css": '@import "tailwindcss";\n@import "ui/extra.css";\n@theme { --x-one: 1; --x-two: 2 }\n',
    "src/card.scss": '@use "ui";\n@media print {\n  .card { .title-2 { a: b } }\n}\n.card, .card:hover {}\n',
    "src/deep/deep.less": ".deep { .title-2; }\n.a\\:b\\/c {}\n",
    "src/theme.css": '@import "tailwindcss";\n@import "ui/theme.css";\n@theme { --x-four: 4 }\n',
    "src/view.blade.php": "<p @class(['card', 'one two' => $on]) class=\"{{ $a ? 'card' : '' }} p-4\">\n",
    "src/list.vue": "<template><p :class=\"['card', { one: a, 'p-4': b }]\"/></template>\n",
    "src/item.svelte": "<p class:card={a} class={['one', b && 'p-4']}>\n",
    "src/button.ts": "export const a = cva('card', { variants: { size: { sm: 'one', lg: ['two'] } } });\n",
    "node_modules/ui/theme.css": '@import "./extra.css";',
    "src/x.module.css": ".hidden {}",
    "node_modules/ui/package.json": '{"exports": {".": {"sass": "./_ui.scss"}, "./*": "./*"}}',
    "node_modules/ui/_ui.scss": '@forward "part"; .ui {}',
    "node_modules/ui/_part.scss": ".part {}",
    "node_modules/ui/extra.css": ".extra {}",
    "node_modules/tailwindcss/package.json": '{"version": "4.3.5", "main": "dist/lib.js"}',
    "node_modules/tailwindcss/dist/lib.js": TAILWIND,
}
PIECES = [
    '<p class="', "<p class='", 'className="', '"', "'", ">", "<", "</p>", "<!--", "-->", "<style>",
    "</style>", '<style lang="scss">', "{", "}", "(", ")", "[", "]", ";", ":", ",", ".", "/", "\\", "!",
    "-", "&", "&amp;", "&#58;", "`", "${", "#{", "//", "/*", "*/", "\n", "\r\n", "\r", "\t", " ", "\0",
    "\ufeff", "あ", "😀", "e\u0301", "\u2028", ".card {", ".new-one { }", "&-foo {", "@media print {",
    '@import "tailwindcss";', '@import "tailwindcss" prefix(tw);', '@import "ui/extra.css";',
    '@import "./card.scss";', '@use "ui";', "--x-three: 1;", "hover:", "group-hover:", "tw:", "p-4",
    '@import "./theme.css";', '@import "ui/theme.css";', ':class="[\'', "cn('", "cva(", "clsx({ ", "class:",
    "class={", "@class(['", "' => $on", "' + ", "\\'", "&#39;", "bg-[url(a:b)]", "[&>p]:", "title-", "card ",
    "@apply ", "@apply p-", "@apply hover:p-4 card;",
]  # fmt: skip
ASKED = ["completion", "completion", "completion", "hover", "definition"]


def nothing():
    return {}


def watching():
    return {
        "general": {"positionEncodings": ["utf-32", "utf-16"]},
        "workspace": {
            "didChangeWatchedFiles": {"dynamicRegistration": True, "relativePatternSupport": True},
        },
        "textDocument": {
            "synchronization": {"didSave": True},
            "hover": {"contentFormat": ["markdown", "plaintext"]},
            "definition": {"linkSupport": True},
        },
    }  # fmt: skip


def full():
    """よく使われるエディターの宣言のうち、サーバーの見るもの。"""
    declared = watching()
    declared["general"]["positionEncodings"] = ["utf-16"]
    declared["workspace"]["workspaceFolders"] = True
    declared["textDocument"]["completion"] = {
        "contextSupport": True,
        "completionItem": {"insertReplaceSupport": True, "labelDetailsSupport": True},
        "completionItemKind": {"valueSet": list(range(1, 26))},
    }
    return declared


def utf8():
    declared = full()
    declared["general"]["positionEncodings"] = ["utf-8", "utf-16"]
    return declared


CLIENTS = {"nothing": nothing, "watching": watching, "full": full, "utf8": utf8}


class Document:
    def __init__(self, uri, language, text):
        self.uri = uri
        self.language = language
        self.text = text
        self.version = 1


def units(text, is_utf8):
    if is_utf8:
        return len(text.encode("utf-8", "replace"))
    return len(text) + sum(character > "\uffff" for character in text)


def position(text, offset, is_utf8):
    start = text.rfind("\n", 0, offset) + 1
    return {"line": text.count("\n", 0, offset), "character": units(text[start:offset], is_utf8)}


class Text:
    """範囲を確かめながら、位置に直すもの。行は、サーバーと同じく `\\n` だけで区切る。"""

    def __init__(self, text, is_utf8):
        self.text = text
        self.starts = [0, *(match.end() for match in re.finditer("\n", text))]
        self.is_utf8 = is_utf8

    def offset(self, place):
        line = place["line"]
        if line >= len(self.starts):
            raise Failure(f"文書の外の行: {place}")
        end = self.starts[line + 1] - 1 if line + 1 < len(self.starts) else len(self.text)
        column = 0
        for at in range(self.starts[line], end + 1):
            if column == place["character"]:
                return at
            if at < end:
                column += units(self.text[at], self.is_utf8)
        raise Failure(f"行の外か、文字の途中の列: {place}")

    def range(self, found):
        start, end = self.offset(found["start"]), self.offset(found["end"])
        if start > end:
            raise Failure(f"逆さの範囲: {found}")
        return start, end


def is_kept(typed, item):
    """相手の絞り込みで残るか。どの相手でも、打った文字が順に現れることは要る。"""
    left = iter(item.get("filterText", item["label"]).lower())
    return all(character in left for character in typed.lower())


def origin_of(item):
    """候補の出どころ。相手が `labelDetails` を読めるかどうかで、入る所が違う。"""
    return item["labelDetails"]["description"] if "labelDetails" in item else item.get("detail")


def is_joined(text, start, end, language):
    """`start` から `end` の名前が、文字列の端にあり、ほかの文字列とつなぐ記号に接しているか。

    `'a extra' + 'p-4'` の `extra` は、動かすと `extrap-4` になるので、一部しか分からない。
    """
    # つなぐ記号と文字列の間には、括弧があってもよい。
    plus = r"[+.]" if language == "php" else r"\+"
    return bool(
        re.match(rf"""["'][\s)\]]*{plus}""", text[end:])
        or re.search(rf"""{plus}[\s(\[]*["']$""", text[:start])
    )


class Session:
    def __init__(self, seed, server, root, is_writable):
        self.random = random.Random(seed)
        self.executable = server
        self.root = root
        self.is_writable = is_writable
        self.log = []
        self.documents = {}
        self.stamp = 0
        self.is_ready = False
        self.slowest = (0, "")
        # 答えの中身まで確かめた回数。
        self.checked = Counter()
        self.files = sorted(
            path
            for path in self.walk(root)
            if path.suffix in LANGUAGES and path.stat().st_size <= LARGEST
        )
        self.client = self.random.choice(list(CLIENTS))
        kind = self.random.choice(["folder", "folder", "root", "none", "folders"])
        self.params = {"processId": None, "rootUri": None, "capabilities": CLIENTS[self.client]()}
        if self.random.random() < 0.5:
            self.params["locale"] = "ja"
        if kind != "none":
            self.params["rootUri"] = uri_of(root)
        if kind in ("folder", "folders"):
            inner = [path for path in sorted(root.iterdir()) if path.is_dir()]
            inner = [path for path in inner if path.name[0] != "." and path.name != "node_modules"]
            folders = [root, *inner[:2]] if kind == "folders" else [root]
            self.params["workspaceFolders"] = [
                {"uri": uri_of(folder), "name": folder.name} for folder in folders
            ]
        self.note(f"client={self.client} folders={kind}")
        self.server = Server(server, self.params)
        self.is_utf8 = self.server.capabilities["positionEncoding"] == "utf-8"

    @staticmethod
    def walk(directory):
        for path in directory.iterdir():
            if path.is_symlink():
                continue
            if path.is_dir():
                if path.name not in ("node_modules", "vendor", "target") and path.name[0] != ".":
                    yield from Session.walk(path)
            else:
                yield path

    def note(self, line):
        self.log.append(line)

    # 文書。

    def open(self):
        """まだ開いていないファイルか、保存していない文書を開く。"""
        if self.random.random() < 0.1 or not self.files:
            language = self.random.choice(["html", "vue", "css"])
            uri = f"untitled:Untitled-{len(self.log)}"
            text = "".join(self.random.choice(PIECES) for _ in range(self.random.randrange(12)))
        else:
            path = self.random.choice(self.files)
            uri, language, text = uri_of(path), LANGUAGES[path.suffix], self.on_disk(path)
        if text is None or uri in self.documents:
            return
        document = Document(uri, language, text)
        self.documents[uri] = document
        self.stamp += 1
        self.note(f"open {uri}")
        self.did_open(self.server, document)

    @staticmethod
    def did_open(server, document):
        item = {"uri": document.uri, "languageId": document.language}
        item.update(version=document.version, text=document.text)
        server.notify("textDocument/didOpen", {"textDocument": item})

    @staticmethod
    def on_disk(path):
        try:
            return path.read_bytes().decode("utf-8", "replace")
        except OSError:
            return None

    def close(self, document):
        del self.documents[document.uri]
        self.stamp += 1
        self.note(f"close {document.uri}")
        self.server.notify("textDocument/didClose", {"textDocument": {"uri": document.uri}})

    def place(self, text):
        """カーソルを置ける所。多くは、`class` の値の中にする。"""
        if self.random.random() < 0.7:
            pattern = r"""(?:class(?:Name)?=|cva\(|cn\(|\[|, )(["'])(.*?)(?:\1|$)"""
            values = list(re.finditer(pattern, text, re.S))
        else:
            values = []
        if values:
            offset = self.random.randint(*self.random.choice(values).span(2))
        else:
            offset = self.random.randrange(len(text) + 1)
        # 改行の `\r` の後ろには、カーソルを置けない。
        return offset - (text[offset - 1 : offset + 1] == "\r\n")

    def replacement(self, text):
        """変える範囲と、新しい内容。"""
        start = self.place(text)
        choice = self.random.randrange(10)
        if choice < 3:
            return start, start, self.random.choice("abcdehlmoprtw-124 ")
        if choice < 6:
            return start, start, self.random.choice(PIECES)
        if choice < 8:
            end = min(start + self.random.choice([1, 2, 3, 100]), len(text))
            return start, end + (text[end - 1 : end + 1] == "\r\n"), ""
        if choice == 8:
            # 終わりを切り詰める。あとで続けられるように、まれにだけ。
            return (start if self.random.random() < 0.3 else len(text)), len(text), ""
        texts = [document.text for document in self.documents.values()]
        other = self.random.choice([*texts, *PROJECT.values()])
        pasted = self.place(other)
        return start, start, other[pasted : pasted + self.random.randint(1, 300)]

    def edit(self, document):
        changes = []
        text = document.text
        for _ in range(self.random.choice([1, 1, 1, 2, 3])):
            if self.random.random() < 0.04:
                changes.append({"text": text})
                continue
            start, end, new = self.replacement(text)
            ends = (position(text, offset, self.is_utf8) for offset in (start, end))
            changes.append({"range": dict(zip(["start", "end"], ends)), "text": new})
            text = text[:start] + new + text[end:]
        self.change(document, text, changes)

    def change(self, document, text, changes):
        document.text = text
        document.version += 1
        self.stamp += 1
        self.note(f"change {document.uri} {json.dumps(changes, ensure_ascii=False)[:300]}")
        identifier = {"uri": document.uri, "version": document.version}
        params = {"textDocument": identifier, "contentChanges": changes}
        self.server.notify("textDocument/didChange", params)

    def touch_disk(self):
        """ディスクの上のファイルを、書き換えるか消すか作る。開いている文書を保存することもある。"""
        path = self.random.choice(self.files)
        choice = self.random.randrange(5)
        text, kind = self.on_disk(path), 2
        if choice == 0 and text is not None:
            path.unlink()
            kind = 3
        elif choice == 1:
            path = self.root / f"added{self.random.randrange(3)}" / "a.css"
            path.parent.mkdir(exist_ok=True)
            path.write_text(".added { }" + self.random.choice(PIECES), "utf-8")
            # ディレクトリだけを知らせる相手もいる。
            path, kind = self.random.choice([path, path.parent]), 1
        elif choice == 2:
            path = self.root / "node_modules/tailwindcss/package.json"
            version = f"4.{self.random.randrange(9)}.0"
            path.write_text(json.dumps({"version": version, "main": "dist/lib.js"}), "utf-8")
        elif choice == 3 and uri_of(path) in self.documents:
            text = self.documents[uri_of(path)].text
            path.write_bytes(text.encode("utf-8", "replace"))
        else:
            text = text or ""
            start, end, new = self.replacement(text)
            path.write_bytes((text[:start] + new + text[end:]).encode("utf-8", "replace"))
        self.stamp += 1
        self.note(f"disk {kind} {path}")
        changes = {"changes": [{"uri": uri_of(path), "type": kind}]}
        self.server.notify("workspace/didChangeWatchedFiles", changes)

    # 要求。

    def params_of(self, document):
        place = position(document.text, self.place(document.text), self.is_utf8)
        return {"textDocument": {"uri": document.uri}, "position": place}

    def ask(self):
        """要求をいくつか続けて送り、答えを確かめる。間に編集や取り消しを挟むこともある。"""
        sent = []
        for _ in range(self.random.randint(1, 5)):
            document = self.random.choice(list(self.documents.values()))
            name = self.random.choice(ASKED)
            params = self.params_of(document)
            self.note(f"ask {name} {json.dumps(params, ensure_ascii=False)}")
            number = self.server.send(f"textDocument/{name}", params)
            sent.append((number, name, document, self.stamp, params))
            if self.random.random() < 0.1:
                self.server.notify("$/cancelRequest", {"id": number})
            if self.random.random() < 0.08:
                self.edit(document)
        chosen = []
        for number, name, document, stamp, params in sent:
            answer, seconds = self.server.wait(number)
            if self.is_ready and seconds > self.slowest[0]:
                self.slowest = (seconds, name)
            if self.is_ready and seconds > LIMIT:
                raise Failure(f"{name} に {seconds:.2f} 秒かかった")
            self.is_ready |= bool(answer.get("result"))
            if stamp == self.stamp and answer.get("result"):
                self.check(name, document, params, answer["result"])
                chosen.append((name, document, params, answer["result"]))
        for name, document, params, result in chosen:
            if name == "completion" and result["items"] and self.random.random() < 0.3:
                return self.choose(document, result["items"])

    def text_of(self, uri):
        if uri in self.documents:
            return self.documents[uri].text
        path = path_of(uri)
        text = path and self.on_disk(path)
        if text is None:
            raise Failure(f"ないファイルを指す: {uri}")
        return text

    def check(self, name, document, params, result):
        self.checked[name] += 1
        text = Text(document.text, self.is_utf8)
        cursor = text.offset(params["position"])
        if name == "definition":
            for found in result:
                target = Text(self.text_of(found.get("targetUri", found.get("uri"))), self.is_utf8)
                for key in ("range", "targetRange", "targetSelectionRange"):
                    if key in found:
                        target.range(found[key])
                if "originSelectionRange" in found:
                    text.range(found["originSelectionRange"])
        elif name == "hover":
            start, end = text.range(result["range"])
            if not start <= cursor <= end:
                raise Failure(f"カーソルを含まないホバー: {result}")
        else:
            labels = Counter(item["label"] for item in result["items"])
            if labels and max(labels.values()) > 1:
                raise Failure(f"同じ候補が 2 つある: {labels.most_common(1)}")
            for item in result["items"]:
                start, end = text.range(item["textEdit"]["range"])
                if not start <= cursor <= end or "\n" in text.text[start:end]:
                    raise Failure(f"カーソルを含まない補完: {item}")
                # 要らない `\` や文字参照を挟んで書いた所では、サーバーは読めても、相手の絞り込みで消える。
                written = text.text[start:cursor]
                read = html.unescape(written)
                if not any(is_kept(typed, item) for typed in (written, read, read.replace("\\", ""))):
                    raise Failure(f"相手の絞り込みで消える: {written!r} {item}")

    def choose(self, document, items):
        """候補を選び、スタイルシートのクラスなら、定義が見つかることを確かめる。"""
        item = self.random.choice(items)
        text = Text(document.text, self.is_utf8)
        edit = item["textEdit"]
        start, end = text.range(edit["range"])
        replaced = text.text[start:end]
        after = text.text[:start] + edit["newText"] + text.text[end:]
        self.change(document, after, [{"range": edit["range"], "text": edit["newText"]}])
        end = start + len(edit["newText"])
        # 式に接する名前は、一部しか分からない。
        begin = max(after.rfind(space, 0, start) for space in " \t\r\n\"'") + 1
        around = after[begin:end] + after[end : end + 1]
        if item["kind"] != 7 or after[end : end + 1] not in tuple(" \n\"'") or re.search("[{}`<$]", around):
            return
        if is_joined(after, begin, end, document.language):
            return
        # 壊れた文書では、文字列の中の `<style>` も読む。その宣言するクラスを `<style` と置き換えると、宣言ごと消える。
        if origin_of(item) == "<style>" and "<style" in replaced:
            return
        # 前の文字列とつながって、一部しか分からない語の直後。
        if start and after[start - 1] not in " \t\r\n\"'=:!":
            return
        self.checked["chosen"] += 1
        params = {"textDocument": {"uri": document.uri}, "position": position(after, end, self.is_utf8)}
        if not self.server.ask("textDocument/definition", params):
            # 構文の壊れた文書では、名前の `/` が、正規表現の終わりなどに読まれることがある。
            if "/" in edit["newText"] and not self.server.ask("textDocument/completion", params):
                return
            raise Failure(f"選んだクラスの定義がない: {item} {after[max(0, start - 100):end + 20]!r}")

    # 増分。

    def compare(self):
        """同じ内容を開き直したサーバーと、答えを比べる。"""
        self.note("compare")
        fresh = Server(self.executable, self.params)
        try:
            for document in self.documents.values():
                self.did_open(fresh, document)
            asked = [
                (f"textDocument/{name}", self.params_of(document))
                for document in self.documents.values()
                for name in ASKED * 3
                if document.language not in STYLES
            ]
            for method, params in asked:
                until = time.monotonic() + SETTLED
                while True:
                    answers = [self.settled(server, method, params) for server in (self.server, fresh)]
                    # Tailwind のクラスのホバーは、抽出が終わるまで空になる。補完と違い、途中だとは分からない。
                    if answers[0] == answers[1] or not method.endswith("hover") or time.monotonic() > until:
                        break
                    time.sleep(0.02)
                if answers[0] != answers[1]:
                    shown = [json.dumps(one, ensure_ascii=False) for one in answers]
                    at = next((at for at, (one, other) in enumerate(zip(*shown)) if one != other), 0)
                    raise Failure(
                        f"編集を重ねた後と、開き直したときで、答えが違う: {method} {params}\n"
                        + "\n".join(one[max(at - 300, 0) : at + 300] for one in shown)
                    )
                self.checked["compared"] += answers[0] is not None
            fresh.finish()
        finally:
            fresh.kill()

    def settled(self, server, method, params):
        """Tailwind の抽出が終わった後の答え。"""
        until = time.monotonic() + SETTLED
        while True:
            answer = server.ask(method, params)
            is_cut = isinstance(answer, dict) and len(answer.get("items", [])) >= 150
            if is_cut or not isinstance(answer, dict) or not answer.get("isIncomplete"):
                return answer
            if time.monotonic() > until:
                raise Failure(f"抽出が終わらない: {params}")
            time.sleep(0.02)

    def run(self):
        for _ in range(2):
            self.open()
        for step in range(STEPS):
            choice = self.random.random()
            if not self.documents or choice < 0.05 and len(self.documents) < OPENED:
                self.open()
            elif choice < 0.07:
                self.close(self.random.choice(list(self.documents.values())))
            elif choice < 0.12 and self.is_writable:
                self.touch_disk()
            elif choice < 0.5:
                self.edit(self.random.choice(list(self.documents.values())))
            else:
                self.ask()
            if step == STEPS // 2:
                self.compare()
        self.compare()
        self.server.finish()


def write_project(root):
    for name, text in PROJECT.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, "utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("directories", nargs="*", type=Path)
    parser.add_argument("--seed", type=int, default=random.randrange(1_000_000))
    parser.add_argument("--count", type=int, help="回数。なければ --seconds まで続ける")
    parser.add_argument("--seconds", type=float, default=50)
    parser.add_argument("--server", default=default_server())
    parser.add_argument("--keep-going", action="store_true", help="誤りがあっても続ける")
    options = parser.parse_args()
    started, seed, failed, slowest = time.monotonic(), options.seed, 0, (0, "")
    checked = Counter()
    while (
        seed - options.seed < options.count
        if options.count
        else time.monotonic() - started < options.seconds
    ):
        with tempfile.TemporaryDirectory(prefix="html-class-taso-lsp-fuzz-") as copied:
            if options.directories:
                root = options.directories[seed % len(options.directories)].resolve()
            else:
                root = Path(copied).resolve()
                write_project(root)
            session = None
            try:
                session = Session(seed, options.server, root, not options.directories)
                session.run()
                slowest = max(slowest, session.slowest)
                checked += session.checked
            except Failure as failure:
                failed += 1
                log = session.log if session else []
                print(f"種 {seed}（{root}）: {failure}\n直前の操作:", *log[:1], *log[-12:], sep="\n  ")
                if not options.keep_going:
                    break
            finally:
                if session:
                    session.server.kill()
        seed += 1
    print(f"種 {options.seed} から {seed - options.seed} 回、誤り {failed}、最も遅い要求 {slowest}")
    print("中身まで確かめた答え:", dict(checked))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
