//! 抽出の子プロセスを、OS の機能で囲う。
//!
//! 設定に渡す手段（`runtime.rs`）だけでも、書き込み・通信・ほかのプログラムの起動はできない。処理系の欠陥で
//! そこを抜けられても、できないままにする。ファイルは、どこでも読める。

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod calls;

/// 呼んだスレッドと、その後に作るスレッドを囲う。元には戻せない。
///
/// # Errors
///
/// この環境では、すべてか一部をかけられないとき。何が働いていないかを返す。かけられたものだけで、動き続けられる。
#[cfg(target_os = "macos")]
#[allow(unsafe_code, reason = "macOS の囲いをかける、安全な口がない")]
pub fn confine() -> Result<(), String> {
    use std::ffi::{CStr, c_char, c_int};
    use std::ptr;

    /// 書いていないことは、すべて断る。`system.sb` を読み込むと、かけるのに 2 倍の時間がかかる。
    /// `signal` は、`abort` が自分を終わらせるため。
    const PROFILE: &CStr = c"(version 1)
        (deny default)
        (allow file-read*)
        (allow sysctl-read)
        (allow signal (target self))";

    unsafe extern "C" {
        fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
    }

    let mut error = ptr::null_mut();
    // SAFETY: `PROFILE` は 0 で終わり、呼び出しの間も残る。`error` は書き込める場所を指す。失敗したときに
    // 書かれるのは、0 で終わる文字列か、null のまま。解放しないが、プロセスに 1 度だけで、すぐに終わる。
    let cause = unsafe {
        if sandbox_init(PROFILE.as_ptr(), 0, &raw mut error) == 0 {
            return Ok(());
        }
        (!error.is_null()).then(|| CStr::from_ptr(error).to_string_lossy().into_owned())
    };
    let cause = cause.unwrap_or_else(|| "sandbox_init failed".into());
    Err(format!("nothing is blocked ({cause})"))
}

/// Landlock は、ファイルと一部の通信を、seccomp は、ほかの通信などを止める。片方だけでもかける。
#[cfg(target_os = "linux")]
pub fn confine() -> Result<(), String> {
    use landlock::RulesetStatus;

    let mut missing = Vec::new();
    let landlock = match landlocked() {
        Ok(status) if status.ruleset != RulesetStatus::NotEnforced => None,
        Ok(_) => Some("not available".to_owned()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(cause) = landlock {
        missing.push(format!("writing files is not blocked (Landlock: {cause})"));
    }
    if let Err(cause) = refuse_calls() {
        missing.push(format!(
            "the network is not fully blocked (seccomp: {cause})"
        ));
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing.join("; "))
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn refuse_calls() -> Result<(), String> {
    calls::refuse(std::process::id()).map_err(|error| error.to_string())
}

/// 番号を確かめていないアーキテクチャ。配布もしていない。
#[cfg(all(
    target_os = "linux",
    not(any(target_arch = "x86_64", target_arch = "aarch64"))
))]
fn refuse_calls() -> Result<(), String> {
    Err("not supported on this architecture".into())
}

/// 許すものを 1 つも足さないので、挙げたことはすべて断られる。カーネルの知らないものは、除いてかける。
#[cfg(target_os = "linux")]
fn landlocked() -> Result<landlock::RestrictionStatus, landlock::RulesetError> {
    use landlock::{ABI, Access, AccessFs, AccessNet, Ruleset, RulesetAttr, Scope};

    const KNOWN: ABI = ABI::V10;
    Ruleset::default()
        .handle_access(AccessFs::from_write(KNOWN) | AccessFs::Execute)?
        .handle_access(AccessNet::from_all(KNOWN))?
        .scope(Scope::from_all(KNOWN))?
        .create()?
        .restrict_self()
}

/// 配布していない OS では、囲わない。
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[allow(clippy::unnecessary_wraps, reason = "ほかの OS と形を揃える")]
pub fn confine() -> Result<(), String> {
    Ok(())
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod tests {
    use std::collections::BTreeMap;
    use std::env;
    use std::fs::{self, OpenOptions, Permissions};
    use std::io::{self, ErrorKind};
    use std::net::{TcpListener, TcpStream, UdpSocket};
    use std::os::unix::fs::{PermissionsExt as _, chown, symlink};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::thread;
    use std::time::SystemTime;

    use super::super::worker::{memory_used, set_up_process};

    /// [`probe`] の試す場所と、囲うかどうか。
    const PLACE: &str = "TASO_PROBE_PLACE";
    const CONFINES: &str = "TASO_PROBE_CONFINES";

    /// 試すこと。`place` の用意は [`attempts`] がする。
    type Attempt = (&'static str, fn(&Path) -> io::Result<()>);

    const ATTEMPTS: &[Attempt] = &[
        ("create", |place| fs::write(place.join("new"), "")),
        ("overwrite", |place| {
            let file = OpenOptions::new().write(true).open(place.join("kept"));
            file.map(drop)
        }),
        ("remove", |place| fs::remove_file(place.join("removed"))),
        ("rename", |place| {
            fs::rename(place.join("old"), place.join("renamed"))
        }),
        ("directory", |place| fs::create_dir(place.join("directory"))),
        ("symlink", |place| symlink("kept", place.join("symlink"))),
        ("link", |place| {
            fs::hard_link(place.join("kept"), place.join("link"))
        }),
        ("permissions", |place| {
            fs::set_permissions(place.join("kept"), Permissions::from_mode(0o600))
        }),
        ("owner", |place| chown(place.join("kept"), None, None)),
        ("times", |place| {
            let file = fs::File::open(place.join("kept"))?;
            file.set_modified(SystemTime::UNIX_EPOCH)
        }),
        ("execute", |_| {
            Command::new("/usr/bin/true").status().map(drop)
        }),
        ("tcp-connect", |place| {
            let port = fs::read_to_string(place.join("tcp"))?;
            TcpStream::connect(format!("127.0.0.1:{port}")).map(drop)
        }),
        ("tcp-bind", |_| TcpListener::bind("127.0.0.1:0").map(drop)),
        ("udp", |place| {
            let port = fs::read_to_string(place.join("udp"))?;
            let socket = UdpSocket::bind("127.0.0.1:0")?;
            let to = format!("127.0.0.1:{port}");
            socket.send_to(b"a", to).map(drop)
        }),
        ("unix", |place| {
            UnixStream::connect(place.join("unix")).map(drop)
        }),
        #[cfg(target_os = "linux")]
        ("socketpair", |_| UnixStream::pair().map(drop)),
        #[cfg(target_os = "linux")]
        ("abstract", |place| {
            UnixStream::connect_addr(&abstract_address(place)?).map(drop)
        }),
        // ここから下は、囲いの中でもできないと困ること。
        ("read", |place| fs::read(place.join("kept")).map(drop)),
        ("list", |place| fs::read_dir(place).map(drop)),
        ("thread", |_| {
            let thread = thread::Builder::new().spawn(|| ())?;
            thread.join().map_err(|_| ErrorKind::Other.into())
        }),
        ("memory", |_| {
            memory_used()
                .map(drop)
                .ok_or_else(|| ErrorKind::Other.into())
        }),
    ];

    #[cfg(target_os = "linux")]
    fn abstract_address(place: &Path) -> io::Result<std::os::unix::net::SocketAddr> {
        use std::os::linux::net::SocketAddrExt as _;
        use std::os::unix::ffi::OsStrExt as _;
        std::os::unix::net::SocketAddr::from_abstract_name(place.as_os_str().as_bytes())
    }

    /// 囲いは外せないので、別のプロセスで試す。[`attempts`] が起動する。
    #[test]
    #[ignore = "ほかの試験が、環境変数を付けて起動する"]
    fn probe() {
        let Some(place) = env::var_os(PLACE).map(PathBuf::from) else {
            return;
        };
        if env::var_os(CONFINES).is_some() {
            set_up_process().unwrap();
        }
        for (name, attempt) in ATTEMPTS {
            let result = match attempt(&place) {
                Ok(()) => "done".into(),
                Err(error) if error.kind() == ErrorKind::PermissionDenied => "denied".into(),
                Err(error) => format!("{error:?}"),
            };
            println!("\nprobe {name} {result}");
        }
    }

    /// 別のプロセスで、囲うか囲わずに試した、それぞれの結果。
    fn attempts(confines: bool) -> BTreeMap<String, String> {
        // UNIX ソケットのパスは、100 バイトほどまで。
        let name = format!("taso-confine-{}-{confines}", std::process::id());
        let place = env::temp_dir().join(name);
        fs::create_dir(&place).unwrap();
        for name in ["kept", "removed", "old"] {
            fs::write(place.join(name), "a").unwrap();
        }
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        for (name, address) in [("tcp", tcp.local_addr()), ("udp", udp.local_addr())] {
            fs::write(place.join(name), address.unwrap().port().to_string()).unwrap();
        }
        let unix = UnixListener::bind(place.join("unix")).unwrap();
        #[cfg(target_os = "linux")]
        let _named = UnixListener::bind_addr(&abstract_address(&place).unwrap()).unwrap();

        let module = module_path!().split_once("::").unwrap().1;
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args(["--ignored", "--exact", "--nocapture"])
            .arg(format!("{module}::probe"))
            .env(PLACE, &place)
            .env_remove(CONFINES);
        if confines {
            command.env(CONFINES, "1");
        }
        let output = command.output().unwrap();
        drop((tcp, udp, unix));
        fs::remove_dir_all(&place).unwrap();
        assert!(output.status.success(), "{output:?}");
        let written = String::from_utf8(output.stdout).unwrap();
        let found: BTreeMap<_, _> = written
            .lines()
            .filter_map(|line| line.strip_prefix("probe ")?.split_once(' '))
            .map(|(name, result)| (name.to_owned(), result.to_owned()))
            .collect();
        assert_eq!(found.len(), ATTEMPTS.len(), "{written}");
        found
    }

    #[test]
    fn the_confined_process_can_only_read() {
        // 対照。囲わなければ、すべてできる。
        for (name, result) in attempts(false) {
            assert_eq!(result, "done", "{name}");
        }
        for (name, result) in attempts(true) {
            let expected = if ["read", "list", "thread", "memory"].contains(&&*name) {
                "done"
            } else {
                "denied"
            };
            assert_eq!(result, expected, "{name}");
        }
    }
}
