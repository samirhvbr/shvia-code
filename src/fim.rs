//! The end of an isolated command (`isolamento`): everything in there dies, and only then the empty folders that held a place in the
//! project go.
//!
//! With an empty read-only folder on `.vscode`, nothing in there makes a `.vscode/tasks.json`. But the kernel takes a mount away with the
//! folder it is on, for everybody at once, so a folder that goes too early opens that place, in the real project, to a command that is
//! still running. Both ways were measured on 30/12/2026:
//!
//! - **The command of another `anna`.** Whoever needs a folder keeps it locked, and only the last one out takes it away.
//! - **What the command itself left running.** bubblewrap leaves when the command ends or is killed, and what is in there dies a moment
//!   later: a task of the editor was planted by 33 of 40 commands that the time limit stopped. That moment is also the command's to
//!   stretch: the others die with the first process, and that one took 40 seconds with the lowest priority in a busy processor.
//!   So `anna` kills each of them, and waits for the first, which is the last to go.

use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::fs::{flock, FlockOperation, OFlags};
use rustix::io::{fcntl_setfd, read, retry_on_intr, Errno, FdFlags};
use rustix::pipe::{pipe_with, PipeFlags};
use rustix::process::{pidfd_open, pidfd_send_signal, Pid, PidfdFlags, Signal};
use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

/// The date of a folder made here, 3/2/2001. It is how the next `anna` knows the ones left by one that was killed: no other empty folder has
/// it, and it changes when something is put inside. An even number of seconds, which every disk can keep.
const DATA: Duration = Duration::from_secs(981_173_106);

pub fn vazia(p: &Path) -> bool {
    std::fs::read_dir(p).is_ok_and(|mut d| d.next().is_none())
}

/// Made by an `anna`, and nothing was ever put in it.
pub fn nossa(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir() && m.modified().is_ok_and(|d| d == UNIX_EPOCH + DATA)) && vazia(p)
}

/// Is it the one at `p` that is open?
fn e_a_mesma(aberta: &File, p: &Path) -> bool {
    let (Ok(a), Ok(b)) = (aberta.metadata(), p.symlink_metadata()) else { return false };
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// The folder at `p`, made if it is not there, and locked against whoever would take it away.
fn segurar(p: &Path) -> io::Result<File> {
    for _ in 0..100 {
        let nova = match DirBuilder::new().mode(0o755).create(p) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            r => r.is_ok(),
        };
        let f = match OpenOptions::new().read(true).custom_flags((OFlags::DIRECTORY | OFlags::NOFOLLOW).bits() as i32).open(p) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // another `anna` has just taken it away
            f => f?,
        };
        if nova {
            let _ = f.set_modified(UNIX_EPOCH + DATA);
        }
        // On a disk without locks nobody gets the exclusive one either, and the folder just stays.
        let _ = retry_on_intr(|| flock(&f, FlockOperation::LockShared));
        if e_a_mesma(&f, p) {
            return Ok(f);
        }
    }
    Err(io::Error::other("a pasta não para no lugar"))
}

/// Does this process end within this time?
fn acaba(processo: &OwnedFd, em_ms: i64) -> bool {
    let teto = Timespec { tv_sec: 0, tv_nsec: em_ms * 1_000_000 };
    retry_on_intr(|| poll(&mut [PollFd::new(processo, PollFlags::IN)], Some(&teto))).is_ok_and(|n| n > 0)
}

/// Kills everything in the PID namespace of this number, which `primeiro` started. Numbers are used again, of processes and of namespaces,
/// so the order matters: the process is held first, then seen in there, and the namespace still exists after that.
fn matar_todos(namespace: u64, primeiro: &OwnedFd) {
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| Pid::from_raw(n.parse().ok()?)) else { continue };
        let Ok(p) = pidfd_open(pid, PidfdFlags::empty()) else { continue };
        if std::fs::metadata(e.path().join("ns/pid")).is_ok_and(|m| m.ino() == namespace) && !acaba(primeiro, 0) {
            let _ = pidfd_send_signal(&p, Signal::KILL);
        }
    }
}

/// Dropped after the command, it does all of this.
pub struct Fim {
    vagas: Vec<(PathBuf, File)>,
    /// bubblewrap says here which are the first process in there and its namespace.
    ouve: OwnedFd,
    fala: Option<OwnedFd>,
    dentro: Option<(Pid, Option<u64>)>,
}

impl Fim {
    /// Holds these folders in the project, and makes the ones that are missing.
    pub fn preparar<'a>(vagas: impl Iterator<Item = &'a PathBuf>) -> io::Result<Self> {
        let (ouve, fala) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)?;
        let mut fim = Fim { vagas: Vec::new(), ouve, fala: Some(fala), dentro: None };
        for p in vagas {
            fim.vagas.push((p.clone(), segurar(p).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", p.display())))?));
        }
        Ok(fim)
    }

    /// For the one command that this is the end of, before any other argument.
    pub fn acompanhar(&mut self, bwrap: &mut Command) {
        let Some(fala) = self.fala.take() else { return };
        bwrap.arg("--info-fd").arg(fala.as_raw_fd().to_string());
        // SAFETY: one `fcntl` between fork and exec, on a descriptor that the closure owns. It is what lets bubblewrap inherit it.
        unsafe { bwrap.pre_exec(move || Ok(fcntl_setfd(&fala, FdFlags::empty())?)) };
    }

    /// After bubblewrap ended: kills what is still in there, and waits. `false` when it could not see the last of it.
    pub fn esvaziar(&mut self) -> bool {
        let mut dito = [0; 512];
        if let Ok(n) = read(&self.ouve, &mut dito) {
            let dito = String::from_utf8_lossy(&dito[..n]);
            let numero = |nome: &str| dito.split_once(nome)?.1.split(|c: char| !c.is_ascii_digit()).find(|n| !n.is_empty())?.parse::<u64>().ok();
            self.dentro = numero("\"child-pid\"").and_then(|n| Pid::from_raw(n.try_into().ok()?)).map(|p| (p, numero("\"pid-namespace\""))).or(self.dentro);
        }
        let Some((pid, namespace)) = self.dentro else { return true }; // nothing was said, or it already ended
        let acabou = match pidfd_open(pid, PidfdFlags::empty()) {
            Ok(primeiro) => (0..100).any(|_| {
                acaba(&primeiro, 100) || {
                    // Since bubblewrap 0.4. With an older one, it is only a matter of waiting.
                    namespace.into_iter().for_each(|n| matar_todos(n, &primeiro));
                    false
                }
            }),
            Err(e) => e == Errno::SRCH,
        };
        if acabou {
            self.dentro = None;
        }
        acabou
    }
}

impl Drop for Fim {
    fn drop(&mut self) {
        let acabou = self.esvaziar();
        let vagas = std::mem::take(&mut self.vagas);
        if !acabou {
            std::mem::forget(vagas); // locked until this `anna` exits, for the next one to take away
            return;
        }
        for (p, f) in &vagas {
            if flock(f, FlockOperation::NonBlockingLockExclusive).is_ok() && e_a_mesma(f, p) && nossa(p) {
                let _ = std::fs::remove_dir(p);
            }
        }
    }
}
