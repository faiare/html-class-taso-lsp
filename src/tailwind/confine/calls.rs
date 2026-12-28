//! Linux の seccomp で、抽出の子プロセスに要らないシステムコールを断る。
//!
//! Landlock の止めないもの（UDP などの通信、権限の変更、プロセスの複製など）のため。止めるものだけを並べ、
//! ほかは通す。glibc の版によって使うものが違っても、動かなくならないように。

use libc::{EPERM, SECCOMP_RET_ALLOW, SECCOMP_RET_ERRNO};
use seccompiler::sock_filter;

/// 理由を問わず断るもの。引数は見ない。
const REFUSED: &[i64] = &[
    // 通信。`socketpair` の片方からも、名前付きのソケットに送れる。
    libc::SYS_socket,
    libc::SYS_socketpair,
    // ほかの口から、同じことができる。
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    // ほかのプログラムの起動。複製は [`program`] で断る。
    libc::SYS_execve,
    libc::SYS_execveat,
    // ほかのプロセス。
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_process_madvise,
    libc::SYS_pidfd_open,
    libc::SYS_pidfd_getfd,
    libc::SYS_pidfd_send_signal,
    libc::SYS_kcmp,
    libc::SYS_kill,
    libc::SYS_tkill,
    libc::SYS_rt_sigqueueinfo,
    libc::SYS_rt_tgsigqueueinfo,
    libc::SYS_shmget,
    libc::SYS_shmat,
    libc::SYS_msgget,
    libc::SYS_msgsnd,
    libc::SYS_mq_open,
    // ファイルの権限・持ち主・日時・拡張属性。`ioctl` は、読むために開いたファイルの属性も変えられる。
    libc::SYS_fchmod,
    libc::SYS_fchmodat,
    libc::SYS_fchmodat2,
    libc::SYS_fchown,
    libc::SYS_fchownat,
    libc::SYS_utimensat,
    libc::SYS_setxattr,
    libc::SYS_lsetxattr,
    libc::SYS_fsetxattr,
    libc::SYS_removexattr,
    libc::SYS_lremovexattr,
    libc::SYS_fremovexattr,
    SETXATTRAT,
    REMOVEXATTRAT,
    FILE_SETATTR,
    libc::SYS_ioctl,
    // 使うことのない、カーネルの広い口。
    libc::SYS_unshare,
    libc::SYS_setns,
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_userfaultfd,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
];

/// `libc` にまだない番号。どのアーキテクチャでも同じ。
const SETXATTRAT: i64 = 463;
const REMOVEXATTRAT: i64 = 466;
const FILE_SETATTR: i64 = 469;

/// 古いアーキテクチャだけにあるもの。
#[cfg(target_arch = "x86_64")]
const OLD: &[i64] = &[
    libc::SYS_fork,
    libc::SYS_vfork,
    libc::SYS_chmod,
    libc::SYS_chown,
    libc::SYS_lchown,
    libc::SYS_utime,
    libc::SYS_utimes,
    libc::SYS_futimesat,
];
#[cfg(target_arch = "aarch64")]
const OLD: &[i64] = &[];

/// `linux/audit.h` の `AUDIT_ARCH_*`。
#[cfg(target_arch = "x86_64")]
const ARCHITECTURE: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCHITECTURE: u32 = 0xc000_00b7;

/// x32 の番号。この値を足して呼ぶ。[`OLD_X32`] は、古いカーネルでは、足さなくても呼べる。
const X32: u32 = 0x4000_0000;
const OLD_X32: std::ops::RangeInclusive<u32> = 512..=547;

/// `struct seccomp_data` の中の位置。引数は 8 バイトずつで、下の 4 バイトが先。
const NUMBER: u32 = 0;
const ARCHITECTURE_USED: u32 = 4;
const FIRST_ARGUMENT: u32 = 16;

/// BPF の命令（`linux/bpf_common.h`）。
const LOAD: u16 = 0x20;
const IF_EQUAL: u16 = 0x15;
const IF_GREATER: u16 = 0x25;
const IF_AT_LEAST: u16 = 0x35;
const IF_ANY_BIT: u16 = 0x45;
const RETURN: u16 = 0x06;

/// 呼んだスレッドと、その後に作るスレッドにかける。
///
/// # Errors
///
/// カーネルかコンテナが、かけさせないとき。
pub fn refuse(own_process: u32) -> Result<(), seccompiler::Error> {
    seccompiler::apply_filter(&program(own_process))
}

fn program(own_process: u32) -> Vec<sock_filter> {
    let step = |code, k| sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    };
    // 当たれば `yes`、外れれば `no` だけ、次の命令から飛ばす。
    let test = |code, k, yes, no| sock_filter {
        code,
        jt: yes,
        jf: no,
        k,
    };
    let number = |call: i64| u32::try_from(call).unwrap_or(u32::MAX);
    let fail = |error: i32| step(RETURN, SECCOMP_RET_ERRNO | error.unsigned_abs());
    let refused = fail(EPERM);
    let allowed = step(RETURN, SECCOMP_RET_ALLOW);

    // 32 ビットの呼び出しは、同じ番号が別のものを指す。
    let mut program = vec![
        step(LOAD, ARCHITECTURE_USED),
        test(IF_EQUAL, ARCHITECTURE, 1, 0),
        refused.clone(),
        step(LOAD, NUMBER),
        test(IF_AT_LEAST, X32, 2, 0),
        test(IF_AT_LEAST, *OLD_X32.start(), 0, 2),
        test(IF_GREATER, *OLD_X32.end(), 1, 0),
        refused.clone(),
    ];
    for call in REFUSED.iter().chain(OLD) {
        program.push(test(IF_EQUAL, number(*call), 0, 1));
        program.push(refused.clone());
    }
    program.extend([
        // 中身を見られない。ないことにすると、glibc は `clone` でスレッドを作る。
        test(IF_EQUAL, number(libc::SYS_clone3), 0, 1),
        fail(libc::ENOSYS),
        // スレッドだけを作らせる。複製したプロセスは、親が時間とメモリを見張れない。
        test(IF_EQUAL, number(libc::SYS_clone), 0, 4),
        step(LOAD, FIRST_ARGUMENT),
        test(IF_ANY_BIT, libc::CLONE_THREAD.unsigned_abs(), 0, 1),
        allowed.clone(),
        refused.clone(),
        // `abort` が、自分を終わらせるため。
        test(IF_EQUAL, number(libc::SYS_tgkill), 0, 4),
        step(LOAD, FIRST_ARGUMENT),
        test(IF_EQUAL, own_process, 0, 1),
        allowed.clone(),
        refused,
        allowed,
    ]);
    program
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: u32 = 1234;

    /// カーネルと同じように `program` を動かした答え。
    fn answer(architecture: u32, number: u32, argument: u32) -> u32 {
        let program = program(OWN);
        let (mut at, mut value) = (0, 0);
        loop {
            let step = &program[at];
            let holds = match step.code {
                RETURN => return step.k,
                LOAD => {
                    value = match step.k {
                        NUMBER => number,
                        ARCHITECTURE_USED => architecture,
                        FIRST_ARGUMENT => argument,
                        other => panic!("{other}"),
                    };
                    false
                }
                IF_EQUAL => value == step.k,
                IF_GREATER => value > step.k,
                IF_AT_LEAST => value >= step.k,
                IF_ANY_BIT => value & step.k != 0,
                other => panic!("{other}"),
            };
            at += 1 + usize::from(if holds { step.jt } else { step.jf });
        }
    }

    fn own(call: i64, argument: u32) -> u32 {
        answer(ARCHITECTURE, u32::try_from(call).unwrap(), argument)
    }

    const REFUSAL: u32 = SECCOMP_RET_ERRNO | EPERM.unsigned_abs();

    #[test]
    fn only_the_listed_calls_are_refused() {
        for call in REFUSED.iter().chain(OLD) {
            assert_eq!(own(*call, 0), REFUSAL, "{call}");
        }
        for call in [
            libc::SYS_openat,
            libc::SYS_read,
            libc::SYS_write,
            libc::SYS_mmap,
            libc::SYS_futex,
            libc::SYS_prctl,
            libc::SYS_exit_group,
            511,
            548,
        ] {
            assert_eq!(own(call, 0), SECCOMP_RET_ALLOW, "{call}");
        }
    }

    #[test]
    fn other_ways_of_calling_are_refused() {
        // i386・arm・逆のアーキテクチャ。
        for other in [0x4000_0003, 0x4000_0028, ARCHITECTURE ^ 0x89] {
            for call in 0..600 {
                assert_eq!(answer(other, call, 0), REFUSAL, "{other:x} {call}");
            }
        }
        for call in (0..600)
            .map(|call| X32 | call)
            .chain(OLD_X32)
            .chain([u32::MAX])
        {
            assert_eq!(answer(ARCHITECTURE, call, 0), REFUSAL, "{call}");
        }
    }

    #[test]
    fn threads_and_aborting_are_allowed() {
        let thread = (libc::CLONE_VM | libc::CLONE_THREAD | libc::CLONE_SIGHAND).unsigned_abs();
        assert_eq!(own(libc::SYS_clone, thread), SECCOMP_RET_ALLOW);
        let child = (libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD).unsigned_abs();
        assert_eq!(own(libc::SYS_clone, child), REFUSAL);
        let missing = SECCOMP_RET_ERRNO | libc::ENOSYS.unsigned_abs();
        assert_eq!(own(libc::SYS_clone3, 0), missing);
        assert_eq!(own(libc::SYS_tgkill, OWN), SECCOMP_RET_ALLOW);
        assert_eq!(own(libc::SYS_tgkill, OWN + 1), REFUSAL);
    }
}
