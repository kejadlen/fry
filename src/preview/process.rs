//! One run of the preview command, and killing everything it started.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::process::CommandExt as _;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;

use rustix::process::Pid;
use rustix::process::Signal;
use tokio::io::AsyncReadExt as _;
use tokio::net::unix::pipe;

/// The most output one run may produce. There is no scrolling, so this is far
/// more than the pane can show.
const OUTPUT_LIMIT: usize = 1 << 20;

const CHUNK: usize = 8 * 1024;

/// A started preview command. Dropping it kills the command's processes.
pub(crate) struct Running {
    id: usize,
    /// Not waited for until the kill: while the shell is unreaped, its pid and
    /// process group can't be reused, so the signals can't hit a stranger.
    shell: Child,
    output: pipe::Receiver,
    /// Whether the output has reached its end.
    ended: bool,
    budget: usize,
}

impl Running {
    pub(crate) fn spawn(id: usize, template: &str, value: &[u8]) -> io::Result<Self> {
        // One pipe for both, which keeps the two in order.
        let (reader, writer) = io::pipe()?;
        let output = pipe::Receiver::from_owned_fd(OwnedFd::from(reader))?;

        // The `Command` is a temporary so that fry's copies of the write end
        // close here, or the output would never end.
        let shell = Command::new("sh")
            .arg("-c")
            .arg(OsString::from_vec(script(template, value)))
            .stdin(Stdio::null())
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .process_group(0)
            .spawn()?;

        Ok(Self {
            id,
            shell,
            output,
            ended: false,
            budget: OUTPUT_LIMIT,
        })
    }

    /// Whether the run has used up [`OUTPUT_LIMIT`].
    pub(crate) fn is_spent(&self) -> bool {
        self.budget == 0
    }

    /// The next chunk of output with the record's id. An empty chunk means the
    /// output ended. Never resolves without a run whose output is open. Cancel
    /// safe.
    pub(crate) async fn read(running: Option<&mut Self>) -> (usize, Vec<u8>) {
        let Some(run) = running.filter(|run| !run.ended) else {
            return std::future::pending().await;
        };

        let mut chunk = Vec::with_capacity(CHUNK);
        // A failed read ends the output just as closing it does.
        run.ended = run.output.read_buf(&mut chunk).await.unwrap_or(0) == 0;
        chunk.truncate(run.budget);
        run.budget = run.budget.saturating_sub(chunk.len());

        (run.id, chunk)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        kill_tree(Pid::from_child(&self.shell));
        // Reaps the shell, which SIGKILL has already ended.
        let _ = self.shell.wait();
    }
}

/// `template` with each `{}` replaced by `value` as one single-quoted word.
fn script(template: &str, value: &[u8]) -> Vec<u8> {
    let mut quoted = vec![b'\''];
    for &byte in value {
        match byte {
            b'\'' => quoted.extend_from_slice(br"'\''"),
            _ => quoted.push(byte),
        }
    }
    quoted.push(b'\'');

    let parts: Vec<&[u8]> = template.split("{}").map(str::as_bytes).collect();
    parts.join(quoted.as_slice())
}

/// Kills `leader`'s process group and all of its descendants.
///
/// The group alone misses descendants that moved to their own group, as
/// `timeout` does. Those are found through `/proc`, so only on Linux, and only
/// while their parents are alive.
fn kill_tree(leader: Pid) {
    // Signals fail only for processes that are already gone or aren't ours to
    // signal, and there is nothing to do about either.
    //
    // Stop everything before looking, so that nothing forks or is reparented
    // during the search.
    let _ = rustix::process::kill_process_group(leader, Signal::STOP);
    let mut tree = HashSet::from([leader]);
    loop {
        let children: Vec<Pid> = processes()
            .into_iter()
            .filter(|(pid, parent)| tree.contains(parent) && !tree.contains(pid))
            .map(|(pid, _)| pid)
            .collect();
        if children.is_empty() {
            break;
        }
        for child in children {
            let _ = rustix::process::kill_process(child, Signal::STOP);
            tree.insert(child);
        }
    }

    let _ = rustix::process::kill_process_group(leader, Signal::KILL);
    for pid in tree {
        let _ = rustix::process::kill_process(pid, Signal::KILL);
    }
}

/// Every process and its parent, or nothing without a Linux `/proc`.
fn processes() -> Vec<(Pid, Pid)> {
    let Ok(entries) = fs_err::read_dir("/proc") else {
        return Vec::new(); // cov-excl-line
    };
    entries
        .filter_map(|entry| {
            let pid = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let stat = fs_err::read(format!("/proc/{pid}/stat")).ok()?;
            Some((Pid::from_raw(pid)?, parent(&stat)?))
        })
        .collect()
}

/// The parent in a `/proc/<pid>/stat` line, `pid (name) state ppid ...`, where
/// the name may hold any byte, `)` and spaces included.
fn parent(stat: &[u8]) -> Option<Pid> {
    let after_name = stat.rsplit(|&byte| byte == b')').next()?;
    let field = after_name
        .split(u8::is_ascii_whitespace)
        .filter(|field| !field.is_empty())
        .nth(1)?;

    Pid::from_raw(std::str::from_utf8(field).ok()?.parse().ok()?)
}
