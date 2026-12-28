//! サーバーを起動し、クラス名を打ち続けたときの命令数とメモリを書き出す。macOS だけで動く。
//!
//! `cargo run --release --example session -- <サーバー> <ディレクトリ> <編集するファイル> [回数]`
//!
//! ファイルの初めの `class="` の後ろで、1 文字を足しては消し、そのたびに補完を尋ねて、答えを待つ。回数を 0 に
//! したときとの差が、編集の分になる。

use std::env;
use std::error::Error;
use std::io::{BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use lsp_server::{Message, Notification, Request, RequestId};
use serde_json::{Value, json};

fn main() -> Result<(), Box<dyn Error>> {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let [server, root, file, rest @ ..] = &arguments[..] else {
        return Err("usage: session <server> <directory> <file> [<times>]".into());
    };
    let uri = |path: &str| {
        let path = Path::new(path).canonicalize()?;
        Ok::<_, std::io::Error>(format!("file://{}", path.display()))
    };
    let times: usize = rest.first().map_or(Ok(50), |times| times.parse())?;

    let mut process = Command::new("/usr/bin/time")
        .args(["-l", server])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = process.stdin.take().ok_or("no input")?;
    let mut output = BufReader::new(process.stdout.take().ok_or("no output")?);
    let mut last = 0;
    let mut ask = |input: &mut dyn Write, method: &str, params: &Value| {
        last += 1;
        let id = RequestId::from(last);
        send(input, Request::new(id.clone(), method.into(), params))?;
        loop {
            match Message::read(&mut output)?.ok_or("the server ended")? {
                Message::Response(response) if response.id == id => {
                    let result = response.response_result.map_err(|error| error.message)?;
                    return Ok::<Value, Box<dyn Error>>(result);
                }
                _ => {}
            }
        }
    };

    let started = Instant::now();
    let params = json!({"rootUri": uri(root)?, "capabilities": {}});
    ask(&mut input, "initialize", &params)?;
    let nothing = json!({});
    send(
        &mut input,
        Notification::new("initialized".into(), &nothing),
    )?;
    let uri = uri(file)?;
    let text = std::fs::read_to_string(file)?;
    let at = text.find("class=\"").ok_or("the file has no class")? + "class=\"".len();
    let line = text[..at].matches('\n').count();
    let column = text[..at].lines().last().unwrap_or_default();
    let column = column.encode_utf16().count();
    let opened = json!({"uri": uri, "languageId": "html", "version": 0, "text": text});
    let opened = json!({ "textDocument": opened });
    send(
        &mut input,
        Notification::new("textDocument/didOpen".into(), opened),
    )?;
    let asked = |column: usize| {
        let position = json!({"line": line, "character": column});
        json!({"textDocument": {"uri": uri}, "position": position})
    };
    let complete = "textDocument/completion";
    ask(&mut input, complete, &asked(column))?;
    eprintln!("the first answer: {:?}", started.elapsed());
    // `isIncomplete` は、数を切ったときにも真になる。何にも合わない文字なら、抽出の間だけ。
    let change = |version: usize, before: usize, text: &str| {
        let start = json!({"line": line, "character": column});
        let end = json!({"line": line, "character": column + before});
        let change = json!({"range": {"start": start, "end": end}, "text": text});
        let changed = json!({
            "textDocument": {"uri": uri, "version": version},
            "contentChanges": [change],
        });
        Notification::new("textDocument/didChange".into(), changed)
    };
    send(&mut input, change(1, 0, "~~~ "))?;
    while ask(&mut input, complete, &asked(column + 3))?["isIncomplete"] == true {
        thread::sleep(Duration::from_millis(5));
    }
    eprintln!("the extraction: {:?}", started.elapsed());
    send(&mut input, change(2, 4, ""))?;

    let (mut size, mut longest) = (0, Duration::ZERO);
    for time in 0..times {
        let (before, text) = if time % 2 == 0 { (0, "p") } else { (1, "") };
        let sent = Instant::now();
        send(&mut input, change(time + 3, before, text))?;
        let found = ask(&mut input, complete, &asked(column + text.len()))?;
        longest = longest.max(sent.elapsed());
        size = size.max(found.to_string().len());
    }
    eprintln!("the longest answer: {longest:?}, {size} bytes");
    // 手放したメモリは、少し後に OS に返ることがある。
    thread::sleep(Duration::from_secs(2));
    let children = Command::new("pgrep")
        .args(["-P", &process.id().to_string()])
        .output()?;
    let server = String::from_utf8(children.stdout)?;
    let used = Command::new("footprint").arg(server.trim()).output()?;
    let used = String::from_utf8_lossy(&used.stdout).into_owned();
    let used = used.lines().find(|line| line.contains("Footprint:"));
    eprintln!("{}", used.unwrap_or("the footprint is unknown"));
    ask(&mut input, "shutdown", &Value::Null)?;
    send(&mut input, Notification::new("exit".into(), Value::Null))?;
    process.wait()?;
    Ok(())
}

fn send(input: &mut dyn Write, message: impl Into<Message>) -> std::io::Result<()> {
    message.into().write(&mut &mut *input)
}
