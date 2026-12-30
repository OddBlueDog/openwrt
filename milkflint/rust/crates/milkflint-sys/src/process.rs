//! Programs run without a shell.
//!
//! A [`Cmd`] names a program by its absolute path and passes its arguments
//! as they are: nothing is ever parsed by `sh`, so no argument can become a
//! command. The program runs in a process group of its own; at its deadline
//! the whole group is killed (`SIGKILL`), so nothing it started is left
//! running, and its output beyond a cap is read and dropped, so a chatty
//! program can't fill the memory.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::future::Future;
use std::io::{self, Seek as _, Write as _};
use std::os::unix::fs::FileExt as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use milkflint_core::lock;
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncRead, AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

/// Stdin bytes wiped on drop and redacted in `Debug` (passwords pass here).
#[derive(Clone, PartialEq, Eq)]
struct SecretStdin(Zeroizing<Vec<u8>>);

impl fmt::Debug for SecretStdin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// How long a program may run unless told otherwise.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
/// How much of each output is kept unless told otherwise.
pub const DEFAULT_MAX_OUTPUT: usize = 1 << 20;

/// A program to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cmd {
    program: PathBuf,
    args: Vec<OsString>,
    stdin: Option<SecretStdin>,
    env: Vec<(OsString, OsString)>,
    timeout: Duration,
    max_stdout: usize,
    max_stderr: usize,
    merge_stderr: bool,
    own_group: bool,
    keep_on_drop: bool,
}

impl Cmd {
    /// `program`: an absolute path.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            stdin: None,
            env: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            max_stdout: DEFAULT_MAX_OUTPUT,
            max_stderr: 64 * 1024,
            merge_stderr: false,
            own_group: true,
            keep_on_drop: false,
        }
    }

    /// One more argument.
    #[must_use]
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// More arguments.
    #[must_use]
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// What it reads on stdin (a password goes here, never in an argument).
    #[must_use]
    pub fn stdin(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(SecretStdin(Zeroizing::new(bytes.into())));
        self
    }

    /// An environment variable.
    #[must_use]
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Its deadline.
    #[must_use]
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// How much of its stdout to keep.
    #[must_use]
    pub const fn max_stdout(mut self, bytes: usize) -> Self {
        self.max_stdout = bytes;
        self
    }

    /// Its stderr written into its stdout, in the order it wrote them (a
    /// shell's `2>&1`); [`Output::stderr`] is then empty.
    #[must_use]
    pub const fn merge_stderr(mut self) -> Self {
        self.merge_stderr = true;
        self
    }

    /// For [`Runner::start`] and [`Runner::run`]: left in the caller's
    /// process group (a shell's plain `prog &`, or a command it waits
    /// for), so killing the caller's group ends it too. [`Runner::run`]'s
    /// deadline then kills only the program itself.
    #[must_use]
    pub const fn in_caller_group(mut self) -> Self {
        self.own_group = false;
        self
    }

    /// Left running when the caller stops waiting for it (its future
    /// dropped: a daemon ended by SIGTERM mid-call), as a shell's child
    /// outlives a shell that's killed. From then on it has no deadline. Its
    /// input is there whole, and what it writes breaks no pipe.
    #[must_use]
    pub const fn keep_on_drop(mut self) -> Self {
        self.keep_on_drop = true;
        self
    }

    /// The program about to be started, in its own group if it's to have one.
    fn command(&self) -> io::Result<tokio::process::Command> {
        if !self.program.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not an absolute path: {}", self.program.display()),
            ));
        }
        let mut command = tokio::process::Command::new(&self.program);
        let _ = command
            .args(&self.args)
            .envs(self.env.iter().map(|(k, v)| (k, v)));
        if self.own_group {
            let _ = command.process_group(0);
        }
        Ok(command)
    }

    /// The program.
    pub const fn program(&self) -> &PathBuf {
        &self.program
    }

    /// Its arguments.
    pub fn arg_list(&self) -> &[OsString] {
        &self.args
    }

    /// What it reads on stdin, for a test's runner that acts on it.
    pub fn stdin_text(&self) -> String {
        let bytes = self.stdin.as_ref().map(|s| s.0.as_slice());
        String::from_utf8_lossy(bytes.unwrap_or_default()).into_owned()
    }

    /// `program arg arg…`, for logs and test matching.
    pub fn display(&self) -> String {
        let mut s = self.program.to_string_lossy().into_owned();
        for a in &self.args {
            s.push(' ');
            s.push_str(&a.to_string_lossy());
        }
        s
    }
}

/// How a program ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// Its exit code (`None` when a signal ended it).
    pub code: Option<i32>,
    /// The signal that ended it (its deadline's is `SIGKILL`, 9).
    pub signal: Option<i32>,
    /// What it wrote, up to the cap.
    pub stdout: Vec<u8>,
    /// Its errors, up to the cap.
    pub stderr: Vec<u8>,
    /// It ran past its deadline and was killed.
    pub timed_out: bool,
    /// Output past a cap was dropped.
    pub truncated: bool,
}

impl Output {
    /// A clean exit (code 0, in time).
    pub const fn success(&self) -> bool {
        matches!(self.code, Some(0)) && !self.timed_out
    }

    /// Its stdout as text.
    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    /// Its stderr as text.
    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }

    /// A successful run that wrote `stdout`.
    pub fn ok(stdout: impl Into<Vec<u8>>) -> Self {
        Self {
            code: Some(0),
            stdout: stdout.into(),
            ..Self::default()
        }
    }

    /// A run that failed with `code`.
    pub fn failed(code: i32, stderr: impl Into<Vec<u8>>) -> Self {
        Self {
            code: Some(code),
            stderr: stderr.into(),
            ..Self::default()
        }
    }
}

/// Runs programs.
pub trait Runner: Send + Sync + fmt::Debug {
    /// Runs `cmd` to its end or its deadline.
    ///
    /// # Errors
    /// The program couldn't be started (missing, not absolute, not
    /// executable). Running and failing is an [`Output`], not an error.
    fn run(&self, cmd: Cmd) -> impl Future<Output = io::Result<Output>> + Send;

    /// Starts `cmd` and gives its stdout line by line as it runs (`logread
    /// -f`); its deadline doesn't apply. Dropping the [`Lines`] kills it
    /// (its whole group).
    ///
    /// # Errors
    /// The program couldn't be started.
    fn lines(&self, cmd: Cmd) -> io::Result<Lines>;

    /// [`Self::lines`], each line's bytes as the program wrote them (a log
    /// kept byte for byte, whatever its encoding).
    ///
    /// # Errors
    /// The program couldn't be started.
    fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines>;

    /// Starts `cmd` and leaves it running on its own, as a shell's `( … ) &`
    /// did: its own process group, no input or output, no deadline, not
    /// waited for (its exit is reaped). It outlives the call and this
    /// process (a factory reset, a sysupgrade).
    ///
    /// # Errors
    /// The program couldn't be started.
    fn start(&self, cmd: Cmd) -> io::Result<()>;
}

/// The longest line [`Lines`] gives whole: longer ones are cut there.
pub const MAX_LINE: usize = 64 * 1024;

/// A running program's lines as bytes; `None` once it has ended.
#[derive(Debug)]
pub struct RawLines {
    _group: GroupGuard,
    rx: tokio::sync::mpsc::Receiver<Vec<u8>>,
}

impl RawLines {
    /// The next line, without its newline.
    pub async fn next(&mut self) -> Option<Vec<u8>> {
        self.rx.recv().await
    }

    /// Lines from a list (for tests and fakes): they end when it does.
    pub fn from_list(list: Vec<Vec<u8>>) -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(list.len().max(1));
        for l in list {
            // there's room for all of them
            tx.try_send(l).unwrap_or(());
        }
        Self {
            _group: GroupGuard::new(None),
            rx,
        }
    }
}

/// A running program's lines; `None` once it has ended.
#[derive(Debug)]
pub struct Lines(RawLines);

impl Lines {
    /// The next line, without its newline.
    pub async fn next(&mut self) -> Option<String> {
        self.0
            .next()
            .await
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// Lines from a list (for tests and fakes): they end when it does.
    pub fn from_list(list: Vec<String>) -> Self {
        Self(RawLines::from_list(
            list.into_iter().map(String::into_bytes).collect(),
        ))
    }
}

/// Kills a process group when dropped, unless disarmed before the child is
/// reaped (preventing a PID-reuse `SIGKILL` race).
#[derive(Debug)]
struct GroupGuard(Arc<AtomicU32>);

impl GroupGuard {
    fn new(group: Option<u32>) -> Self {
        Self(Arc::new(AtomicU32::new(group.unwrap_or(0))))
    }

    fn handle(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.0)
    }

    fn disarm(&self) {
        self.0.store(0, Ordering::Release);
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        let g = self.0.swap(0, Ordering::AcqRel);
        if g != 0 {
            kill_group(Some(g));
        }
    }
}

/// The real thing.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn lines(&self, cmd: Cmd) -> io::Result<Lines> {
        Self::spawn_raw_lines(&cmd).map(Lines)
    }

    fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines> {
        Self::spawn_raw_lines(&cmd)
    }

    fn start(&self, cmd: Cmd) -> io::Result<()> {
        let mut command = cmd.command()?;
        let _ = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(false);
        // dropped unwaited: tokio reaps it when it exits
        drop(command.spawn()?);
        Ok(())
    }

    async fn run(&self, mut cmd: Cmd) -> io::Result<Output> {
        let mut command = cmd.command()?;
        let _ = command.kill_on_drop(!cmd.keep_on_drop);
        let (mut merged, mut files) = (None, None);
        if cmd.keep_on_drop {
            let (mut input, out, err) = (memory_file()?, memory_file()?, memory_file()?);
            if let Some(bytes) = cmd.stdin.take() {
                input.write_all(&bytes.0)?;
                input.rewind()?;
            }
            let errors = if cmd.merge_stderr { &out } else { &err };
            let _ = command
                .stdin(input)
                .stdout(out.try_clone()?)
                .stderr(errors.try_clone()?);
            files = Some((out, err));
        } else {
            let _ = command.stdin(if cmd.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
            if cmd.merge_stderr {
                // 2>&1: both into one pipe, read as stdout
                let (reader, writer) = io::pipe()?;
                let _ = command.stdout(writer.try_clone()?).stderr(writer);
                merged = Some(reader);
            } else {
                let _ = command.stdout(Stdio::piped()).stderr(Stdio::piped());
            }
        }
        let mut child = command.spawn()?;
        // the command holds the pipe's writing end: dropped, so the reader sees its end
        drop(command);
        let merged = merged
            .map(|r| tokio::net::unix::pipe::Receiver::from_owned_fd(std::os::fd::OwnedFd::from(r)))
            .transpose()?;
        let group = child.id();
        let group_guard = GroupGuard::new(
            (cmd.own_group && !cmd.keep_on_drop)
                .then_some(group)
                .flatten(),
        );
        let stdin_bytes = cmd.stdin.take();
        let stdin_pipe = child.stdin.take();
        let out_pipe = child.stdout.take();
        let err_pipe = child.stderr.take();
        let (mut stdout, mut stderr, mut out_cut, mut err_cut) =
            (Vec::new(), Vec::new(), false, false);
        let timed = {
            let work = Box::pin(async {
                let ((), (), (), wait_res) = tokio::join!(
                    async move {
                        if let (Some(bytes), Some(mut pipe)) = (stdin_bytes, stdin_pipe) {
                            // a program that doesn't read its stdin closes the pipe
                            pipe.write_all(&bytes.0).await.unwrap_or(());
                        }
                    },
                    async {
                        if let Some(pipe) = merged {
                            read_capped(Some(pipe), cmd.max_stdout, &mut stdout, &mut out_cut)
                                .await;
                        } else {
                            read_capped(out_pipe, cmd.max_stdout, &mut stdout, &mut out_cut).await;
                        }
                    },
                    read_capped(err_pipe, cmd.max_stderr, &mut stderr, &mut err_cut),
                    child.wait()
                );
                wait_res
            });
            tokio::time::timeout(cmd.timeout, work).await
        };
        if let Some((out, err)) = &files {
            (stdout, out_cut) = written(out, cmd.max_stdout)?;
            (stderr, err_cut) = written(err, cmd.max_stderr)?;
        }
        let Ok(status) = timed else {
            group_guard.disarm();
            if cmd.own_group {
                kill_group(group);
            }
            child.kill().await.unwrap_or(());
            return Ok(Output {
                code: None,
                signal: Some(9),
                stdout,
                stderr,
                timed_out: true,
                truncated: out_cut || err_cut,
            });
        };
        group_guard.disarm();
        let status = status?;
        Ok(Output {
            code: status.code(),
            signal: std::os::unix::process::ExitStatusExt::signal(&status),
            stdout,
            stderr,
            timed_out: false,
            truncated: out_cut || err_cut,
        })
    }
}

/// A file without a name, gone once nobody has it open: for a program that
/// may outlive its caller. In memory, as `/tmp` can be full.
fn memory_file() -> io::Result<File> {
    #[cfg(target_os = "linux")]
    let file = rustix::fs::memfd_create("milkflint", rustix::fs::MemfdFlags::CLOEXEC)?.into();
    #[cfg(not(target_os = "linux"))]
    let file = tempfile::tempfile()?;
    Ok(file)
}

/// What is in `file`, up to `cap` bytes, and whether there is more. The
/// file's position is the program's, which may still be writing.
fn written(file: &File, cap: usize) -> io::Result<(Vec<u8>, bool)> {
    let size = usize::try_from(file.metadata()?.len()).unwrap_or(usize::MAX);
    let mut kept = vec![0; size.min(cap)];
    let read = file.read_at(&mut kept, 0)?;
    kept.truncate(read);
    Ok((kept, size > cap))
}

/// A program's next line, without its newline and cut at [`MAX_LINE`]: what
/// is past that is read and thrown away, never kept in memory. `None` at
/// the end.
async fn next_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let limit = u64::try_from(MAX_LINE).unwrap_or(u64::MAX);
    if (&mut *reader)
        .take(limit)
        .read_until(b'\n', &mut line)
        .await?
        == 0
    {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        let _ = line.pop();
    } else if line.len() >= MAX_LINE {
        loop {
            let more = reader.fill_buf().await?;
            let end = more.iter().position(|b| *b == b'\n');
            let used = end.map_or(more.len(), |at| at.saturating_add(1));
            reader.consume(used);
            if end.is_some() || used == 0 {
                break;
            }
        }
    }
    Ok(Some(line))
}

impl SystemRunner {
    fn spawn_raw_lines(cmd: &Cmd) -> io::Result<RawLines> {
        let mut command = cmd.command()?;
        let _ = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .process_group(0);
        let mut child = command.spawn()?;
        let group = GroupGuard::new(child.id());
        let task_group = group.handle();
        let stdout = child.stdout.take();
        let (tx, rx) = tokio::sync::mpsc::channel(256);
        drop(tokio::spawn(async move {
            // whether the program closed its output, and not that the lines
            // are no longer wanted
            let mut ended = false;
            if let Some(stdout) = stdout {
                let mut reader = tokio::io::BufReader::new(stdout);
                while let Ok(line) = next_line(&mut reader).await {
                    let Some(line) = line else {
                        ended = true;
                        break;
                    };
                    if tx.send(line).await.is_err() {
                        break;
                    }
                }
            }
            // Disarm before reaping so GroupGuard::drop can never SIGKILL a recycled PID.
            let g = task_group.swap(0, Ordering::AcqRel);
            if !ended {
                kill_group(Some(g));
            }
            drop(child.wait().await);
        }));
        Ok(RawLines { _group: group, rx })
    }
}

/// Kills a process group: the program and all it started.
fn kill_group(group: Option<u32>) {
    let leader = group
        .and_then(|p| i32::try_from(p).ok())
        .and_then(rustix::process::Pid::from_raw);
    if let Some(leader) = leader {
        // already gone is fine
        rustix::process::kill_process_group(leader, rustix::process::Signal::KILL).unwrap_or(());
    }
}

/// Reads all of a pipe into `kept`, keeping up to `cap` bytes.
async fn read_capped<R: AsyncRead + Unpin>(
    pipe: Option<R>,
    cap: usize,
    kept: &mut Vec<u8>,
    cut: &mut bool,
) {
    let Some(mut pipe) = pipe else {
        return;
    };
    let mut chunk = [0_u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let room = cap.saturating_sub(kept.len());
                let got = chunk.get(..n).unwrap_or_default();
                if got.len() > room {
                    *cut = true;
                }
                kept.extend_from_slice(got.get(..room.min(got.len())).unwrap_or_default());
            }
        }
    }
}

/// The streams a [`FakeRunner`] has left: a command prefix and its lines.
type Streams = VecDeque<(String, Vec<String>)>;

/// The answers a [`FakeRunner`] has left: a command prefix and its result.
type Script = VecDeque<(String, io::Result<Output>)>;

/// A runner for tests: answers each command from a script, in order, and
/// keeps what it was asked.
#[derive(Debug, Clone, Default)]
pub struct FakeRunner {
    start_error: Option<io::ErrorKind>,
    script: Arc<Mutex<Script>>,
    streams: Arc<Mutex<Streams>>,
    seen: Arc<Mutex<Vec<Cmd>>>,
}

impl FakeRunner {
    /// An empty script: every command fails to start.
    pub fn new() -> Self {
        Self::default()
    }

    /// The next command whose [`Cmd::display`] starts with `prefix` gets
    /// `output`.
    #[must_use]
    pub fn answer(self, prefix: &str, output: Output) -> Self {
        lock(&self.script).push_back((prefix.to_owned(), Ok(output)));
        self
    }

    /// Fail detached launches while continuing to record each attempt.
    #[must_use]
    pub const fn fail_start(mut self, kind: io::ErrorKind) -> Self {
        self.start_error = Some(kind);
        self
    }

    /// The commands run so far.
    pub fn seen(&self) -> Vec<Cmd> {
        lock(&self.seen).clone()
    }
}

impl FakeRunner {
    /// The next streamed command whose [`Cmd::display`] starts with
    /// `prefix` gives these lines, then ends.
    #[must_use]
    pub fn stream(self, prefix: &str, lines: &[&str]) -> Self {
        lock(&self.streams).push_back((
            prefix.to_owned(),
            lines.iter().map(|l| (*l).to_owned()).collect(),
        ));
        self
    }
}

impl Runner for FakeRunner {
    fn raw_lines(&self, cmd: Cmd) -> io::Result<RawLines> {
        let line = cmd.display();
        lock(&self.seen).push(cmd);
        let mut streams = lock(&self.streams);
        let at = streams
            .iter()
            .position(|(prefix, _)| line.starts_with(prefix.as_str()));
        let found = at.and_then(|i| streams.remove(i));
        drop(streams);
        found
            .map(|(_, lines)| {
                RawLines::from_list(lines.into_iter().map(String::into_bytes).collect())
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("not scripted: {line}")))
    }

    fn lines(&self, cmd: Cmd) -> io::Result<Lines> {
        self.raw_lines(cmd).map(Lines)
    }

    fn start(&self, cmd: Cmd) -> io::Result<()> {
        lock(&self.seen).push(cmd);
        self.start_error.map_or(Ok(()), |kind| Err(kind.into()))
    }

    fn run(&self, cmd: Cmd) -> impl Future<Output = io::Result<Output>> + Send {
        let line = cmd.display();
        lock(&self.seen).push(cmd);
        let mut script = lock(&self.script);
        let at = script
            .iter()
            .position(|(prefix, _)| line.starts_with(prefix.as_str()));
        let answer = at.and_then(|i| script.remove(i));
        drop(script);
        std::future::ready(match answer {
            Some((_, result)) => result,
            None => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("not scripted: {line}"),
            )),
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::panic_in_result_fn,
    clippy::let_underscore_must_use,
    clippy::arithmetic_side_effects,
    clippy::shadow_unrelated,
    reason = "tests"
)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_without_a_shell() -> io::Result<()> {
        let out = SystemRunner
            .run(Cmd::new("/bin/echo").arg("$(id)").arg("a;b"))
            .await?;
        assert!(out.success());
        assert_eq!(out.stdout_text(), "$(id) a;b\n");
        Ok(())
    }

    #[tokio::test]
    async fn refuses_relative_programs() {
        assert!(SystemRunner.run(Cmd::new("echo")).await.is_err());
    }

    #[tokio::test]
    async fn kills_the_group_at_its_deadline() -> io::Result<()> {
        let started = std::time::Instant::now();
        let out = SystemRunner
            .run(
                Cmd::new("/bin/sh")
                    .args([
                        "-c",
                        "printf pending; echo partial >&2; sleep 30 & sleep 30",
                    ])
                    .max_stdout(4)
                    .timeout(Duration::from_millis(300)),
            )
            .await?;
        assert!(out.timed_out);
        assert!(!out.success());
        assert_eq!(out.signal, Some(9));
        assert_eq!(out.stdout, b"pend");
        assert!(out.truncated);
        assert_eq!(out.stderr_text(), "partial\n");
        assert!(started.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    #[tokio::test]
    async fn caps_output() -> io::Result<()> {
        let out = SystemRunner
            .run(
                Cmd::new("/usr/bin/head")
                    .args(["-c", "10000", "/dev/zero"])
                    .timeout(Duration::from_secs(5))
                    .max_stdout(1000),
            )
            .await?;
        assert!(out.success());
        assert_eq!(out.stdout.len(), 1000);
        assert!(out.truncated);
        Ok(())
    }

    #[tokio::test]
    async fn streams_raw_bytes() -> io::Result<()> {
        let mut lines =
            SystemRunner.raw_lines(Cmd::new("/usr/bin/printf").arg("a\\377b\\nlast"))?;
        assert_eq!(lines.next().await, Some(b"a\xffb".to_vec()));
        assert_eq!(lines.next().await, Some(b"last".to_vec()));
        assert_eq!(lines.next().await, None);
        let fake = FakeRunner::new().stream("/sbin/logread", &["x"]);
        let mut l = fake.raw_lines(Cmd::new("/sbin/logread"))?;
        assert_eq!(l.next().await, Some(b"x".to_vec()));
        assert_eq!(l.next().await, None);
        Ok(())
    }

    #[tokio::test]
    async fn merges_stderr_in_order() -> io::Result<()> {
        let out = SystemRunner
            .run(
                Cmd::new("/bin/sh")
                    .args(["-c", "echo a; echo b >&2; echo c"])
                    .merge_stderr(),
            )
            .await?;
        assert_eq!(out.stdout_text(), "a\nb\nc\n");
        assert_eq!(out.stderr, b"");
        Ok(())
    }

    #[tokio::test]
    async fn started_programs_run_on_their_own() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let mark = dir.path().join("mark");
        SystemRunner.start(
            Cmd::new("/bin/sh").args(["-c", &format!("sleep 0.2; echo done > {}", mark.display())]),
        )?;
        assert!(!mark.exists(), "not waited for");
        for _ in 0..50 {
            if mark.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(std::fs::read_to_string(&mark)?, "done\n");
        assert!(SystemRunner.start(Cmd::new("sh")).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn started_programs_may_stay_in_the_callers_group() -> io::Result<()> {
        const MARK: &str = "MILKFLINT_TEST_GROUP_FILE";
        let ours = rustix::process::getpgrp()
            .as_raw_nonzero()
            .get()
            .to_string();
        // Ask the child directly. OpenWrt's BusyBox ps lacks the pgid
        // column and a failed ps used to look like a different group.
        if let Some(path) = std::env::var_os(MARK) {
            let path = PathBuf::from(path);
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, ours)?;
            return std::fs::rename(tmp, path);
        }
        let dir = tempfile::tempdir()?;
        for (own, mark) in [
            (true, dir.path().join("own")),
            (false, dir.path().join("ours")),
        ] {
            let cmd = Cmd::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "process::tests::started_programs_may_stay_in_the_callers_group",
                ])
                .env(MARK, &mark);
            SystemRunner.start(if own { cmd } else { cmd.in_caller_group() })?;
            for _ in 0..50 {
                if mark.exists() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let group = std::fs::read_to_string(&mark)?;
            assert_eq!(group == ours, !own, "{group}");
        }
        Ok(())
    }

    #[test]
    fn what_a_test_double_reads_on_stdin() {
        assert_eq!(Cmd::new("/bin/cat").stdin("line\n").stdin_text(), "line\n");
        assert_eq!(Cmd::new("/bin/cat").stdin_text(), "");
    }

    #[tokio::test]
    async fn passes_stdin() -> io::Result<()> {
        let out = SystemRunner
            .run(Cmd::new("/bin/cat").stdin(b"secret\n".to_vec()))
            .await?;
        assert_eq!(out.stdout, b"secret\n");
        Ok(())
    }

    #[tokio::test]
    async fn streams_lines_and_kills_the_program_when_dropped() -> io::Result<()> {
        let mut lines =
            SystemRunner.lines(Cmd::new("/bin/sh").args(["-c", "echo one; echo two; sleep 30"]))?;
        assert_eq!(lines.next().await.as_deref(), Some("one"));
        assert_eq!(lines.next().await.as_deref(), Some("two"));
        drop(lines);
        // nothing left asleep: a second stream of the same ends at once
        let mut done = SystemRunner.lines(Cmd::new("/bin/echo").arg("x"))?;
        assert_eq!(done.next().await.as_deref(), Some("x"));
        assert_eq!(done.next().await, None);
        Ok(())
    }

    #[tokio::test]
    async fn cuts_long_lines() -> io::Result<()> {
        let mut lines = SystemRunner.lines(Cmd::new("/bin/sh").args([
            "-c",
            "head -c 100000 /dev/zero | tr '\\0' x; echo; echo after",
        ]))?;
        assert_eq!(lines.next().await.map(|l| l.len()), Some(MAX_LINE));
        assert_eq!(lines.next().await.as_deref(), Some("after"));
        Ok(())
    }

    #[tokio::test]
    async fn fake_streams() -> io::Result<()> {
        let fake = FakeRunner::new().stream("/sbin/logread -f", &["a", "b"]);
        let mut l = fake.lines(Cmd::new("/sbin/logread").arg("-f"))?;
        assert_eq!(l.next().await.as_deref(), Some("a"));
        assert_eq!(l.next().await.as_deref(), Some("b"));
        assert_eq!(l.next().await, None);
        Ok(())
    }

    #[tokio::test]
    async fn fake_runner_answers_in_order() -> io::Result<()> {
        let fake = FakeRunner::new()
            .answer("/sbin/uci get", Output::ok("1\n"))
            .answer("/sbin/uci get", Output::failed(1, "Entry not found"));
        assert_eq!(
            fake.run(Cmd::new("/sbin/uci").args(["get", "a.b.c"]))
                .await?
                .stdout,
            b"1\n"
        );
        assert_eq!(
            fake.run(Cmd::new("/sbin/uci").args(["get", "a.b.d"]))
                .await?
                .code,
            Some(1)
        );
        assert!(fake.run(Cmd::new("/sbin/uci").arg("show")).await.is_err());
        assert_eq!(fake.seen().len(), 3);
        Ok(())
    }

    /// Without a group of its own: at the deadline the program itself is
    /// killed, and neither the caller's group, which it is in, nor what it
    /// started.
    #[tokio::test]
    async fn kills_only_the_program_at_its_deadline_in_the_callers_group() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let end = dir.path().join("end");
        let script = "echo $$; (sleep 1.2; echo end > $END) & exec sleep 30";
        let cmd = Cmd::new("/bin/sh").args(["-c", script]).env("END", &end);
        let out = SystemRunner
            .run(cmd.timeout(Duration::from_secs(1)).in_caller_group())
            .await?;
        assert!(out.timed_out && out.signal == Some(9));
        let program = out.stdout_text().trim().parse().ok();
        let program = program.and_then(rustix::process::Pid::from_raw).unwrap();
        assert!(rustix::process::test_kill_process(program).is_err());
        for _ in 0..100 {
            if end.exists() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("what it started was killed too");
    }

    #[tokio::test]
    async fn a_long_last_line() -> io::Result<()> {
        let script = "head -c 100000 /dev/zero | tr '\\0' x";
        let mut lines = SystemRunner.lines(Cmd::new("/bin/sh").args(["-c", script]))?;
        assert_eq!(lines.next().await.map(|l| l.len()), Some(MAX_LINE));
        assert_eq!(lines.next().await, None);
        Ok(())
    }

    #[test]
    fn a_password_stays_out_of_the_log() {
        let cmd = Cmd::new("/usr/bin/x").arg("a").stdin("hunter2");
        let shown = format!("{cmd:?}");
        assert!(
            shown.contains("[REDACTED]") && !shown.contains("hunter2"),
            "{shown}"
        );
        assert_eq!(cmd.program(), &PathBuf::from("/usr/bin/x"));
        assert_eq!(cmd.arg_list(), ["a"]);
    }

    #[tokio::test]
    async fn a_fakes_other_answers() {
        let mut lines = Lines::from_list(vec!["a".to_owned()]);
        assert_eq!(lines.next().await.as_deref(), Some("a"));
        assert_eq!(lines.next().await, None);
        let fake = FakeRunner::new();
        assert!(fake.start(Cmd::new("/bin/a")).is_ok());
        let none = fake.lines(Cmd::new("/bin/b")).unwrap_err();
        assert_eq!(none.to_string(), "not scripted: /bin/b");
        let refusing = fake.fail_start(io::ErrorKind::PermissionDenied);
        let refused = refusing.start(Cmd::new("/bin/c")).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(refusing.seen().len(), 3);
    }

    /// `script` run with `END` for a file it may write at its end, up to a
    /// second and a half after its caller has gone (at 100 ms); what is in it.
    async fn after_the_caller_left(script: &str, change: fn(Cmd) -> Cmd) -> Option<usize> {
        let dir = tempfile::tempdir().unwrap();
        let end = dir.path().join("end");
        let cmd = Cmd::new("/bin/sh").args(["-c", script]).env("END", &end);
        let run = SystemRunner.run(change(cmd));
        let left = tokio::time::timeout(Duration::from_millis(100), run).await;
        assert!(left.is_err());
        tokio::time::sleep(Duration::from_millis(1400)).await;
        std::fs::metadata(end).ok()?.len().try_into().ok()
    }

    /// More than a pipe holds.
    const LONG: usize = 200_000;

    #[tokio::test]
    async fn a_kept_program_goes_on_without_its_caller() {
        let script = "sleep 0.4; echo hello; echo problem >&2; cat > $END";
        let kept = |cmd: Cmd| cmd.stdin(vec![b'x'; LONG]).keep_on_drop();
        assert_eq!(after_the_caller_left(script, kept).await, Some(LONG));
    }

    #[tokio::test]
    async fn any_other_ends_with_its_caller_and_all_it_started() {
        let script = "(sleep 0.4; echo end > $END) & wait";
        assert_eq!(after_the_caller_left(script, |cmd| cmd).await, None);
    }

    #[tokio::test]
    async fn what_a_program_started_ends_at_its_deadline_too() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let end = dir.path().join("end");
        let script = "(sleep 0.5; echo end > $END) & sleep 30";
        let cmd = Cmd::new("/bin/sh").args(["-c", script]).env("END", &end);
        let out = SystemRunner
            .run(cmd.timeout(Duration::from_millis(100)))
            .await?;
        assert!(out.timed_out);
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert!(!end.exists());
        Ok(())
    }

    #[tokio::test]
    async fn a_kept_programs_output() -> io::Result<()> {
        let script = "cat; echo a; echo b >&2; echo c; [ -z \"$1\" ] || exec sleep \"$1\"";
        let cmd = |wait: &str| {
            let cmd = Cmd::new("/bin/sh").args(["-c", script, "sh", wait]);
            cmd.stdin("in\n").keep_on_drop()
        };
        let out = SystemRunner.run(cmd("")).await?;
        assert_eq!(
            (out.stdout_text().as_str(), out.stderr_text().as_str()),
            ("in\na\nc\n", "b\n")
        );
        assert!(out.success() && !out.truncated);
        let out = SystemRunner
            .run(cmd("").merge_stderr().max_stdout(7))
            .await?;
        assert_eq!(
            (out.stdout_text().as_str(), out.stderr.len()),
            ("in\na\nb\n", 0)
        );
        assert!(out.truncated);
        let late = cmd("30").timeout(Duration::from_millis(500));
        let out = SystemRunner.run(late).await?;
        assert!(out.timed_out);
        assert_eq!(out.stdout_text(), "in\na\nc\n");
        Ok(())
    }
}
