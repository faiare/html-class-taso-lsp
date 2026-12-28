//! 標準エラーへの記録。
//!
//! 相手が標準エラーを閉じても落ちず、読まなくても止まらない。専用のスレッドで書き、あふれた分は捨てる。

use std::io::{self, Write as _};
use std::panic;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use crate::text::is_hidden;

/// 書くのを待たせておく記録の数。
const MAX_WAITING: usize = 256;
/// 1 つの記録の、文字の数。
const MAX_LENGTH: usize = 4000;
/// 終わるときに、書き終えるのを待つ時間。
const FLUSH: Duration = Duration::from_millis(500);

enum Entry {
    Text(String),
    /// ここまで書いたら知らせる。
    Flush(SyncSender<()>),
}

/// スレッドを作れなければ `None` で、何も書かない。
static WRITER: OnceLock<Option<SyncSender<Entry>>> = OnceLock::new();

fn start() -> Option<SyncSender<Entry>> {
    let (sender, entries) = sync_channel(MAX_WAITING);
    let writer = thread::Builder::new().name("log".into());
    writer.spawn(move || write_all(&entries)).ok()?;
    Some(sender)
}

fn write_all(entries: &Receiver<Entry>) {
    for entry in entries {
        match entry {
            // 相手が閉じていれば、書けなくてよい。
            Entry::Text(text) => {
                io::stderr().write_all(text.as_bytes()).ok();
            }
            Entry::Flush(done) => {
                done.send(()).ok();
            }
        }
    }
}

/// `text` を記録する。待たされない。
pub fn write(text: &str) {
    if let Some(writer) = WRITER.get_or_init(start) {
        writer.try_send(Entry::Text(visible(text) + "\n")).ok();
    }
}

/// panic の場所も、[`write`] で記録する。標準の書き方は、相手が読まないと、落ちたスレッドを止める。
pub fn record_panics() {
    panic::set_hook(Box::new(|cause| write(&cause.to_string())));
}

/// ここまでの記録が書かれるのを、少しだけ待つ。
pub fn finish() {
    let Some(Some(writer)) = WRITER.get() else {
        return;
    };
    let end = Instant::now() + FLUSH;
    let (done, finished) = sync_channel(1);
    let mut entry = Entry::Flush(done);
    while let Err(TrySendError::Full(refused)) = writer.try_send(entry) {
        if Instant::now() > end {
            return;
        }
        entry = refused;
        thread::sleep(Duration::from_millis(5));
    }
    let rest = end.saturating_duration_since(Instant::now());
    finished.recv_timeout(rest).ok();
}

/// 端末の表示を変える文字を、`\u{1b}` のような見える形にしたもの。長すぎれば切る。
fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for (count, character) in text.chars().enumerate() {
        if count == MAX_LENGTH {
            shown.push('…');
            break;
        }
        if is_hidden(character) && !matches!(character, '\n' | '\t') {
            shown.extend(character.escape_unicode());
        } else {
            shown.push(character);
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_are_shown() {
        assert_eq!(visible("a\tあ\n"), "a\tあ\n");
        let written = visible("\u{1b}[31m\r\u{202e}\u{9b}");
        assert_eq!(written, r"\u{1b}[31m\u{d}\u{202e}\u{9b}");
        let long = visible(&"あ".repeat(MAX_LENGTH + 1));
        assert_eq!(long.chars().count(), MAX_LENGTH + 1);
        assert!(long.ends_with('…'));
    }
}
