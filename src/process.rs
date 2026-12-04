use anyhow::{Context, Result, ensure};
use fs2::FileExt;
use std::{
    ffi::OsString,
    fs::{File, OpenOptions},
    path::Path,
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
};

pub fn lock(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    file.try_lock_exclusive()
        .context("Another process owns this data directory or engine")?;
    Ok(file)
}

pub async fn wait_guard(path: &Path) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    loop {
        match lock(path) {
            Ok(file) => {
                drop(file);
                return Ok(());
            }
            Err(error) if tokio::time::Instant::now() >= deadline => return Err(error),
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

pub(crate) async fn bounded(
    mut stream: impl AsyncRead + Unpin,
    capacity: usize,
) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8192];
    let mut exceeded = false;
    loop {
        let read = stream.read(&mut buffer).await?;
        if read == 0 {
            ensure!(!exceeded, "Executable output exceeded limit");
            return Ok(output);
        }
        // Continue draining after overflow so the child cannot block on a full pipe.
        if output.len() + read <= capacity && !exceeded {
            output.extend_from_slice(&buffer[..read]);
        } else {
            exceeded = true;
        }
    }
}

pub async fn probe(
    engine: &Path,
    args: &[OsString],
    timeout: Duration,
    lock: &Path,
) -> Result<String> {
    probe_cancellable(engine, args, timeout, lock, None).await
}

pub async fn probe_cancellable(
    engine: &Path,
    args: &[OsString],
    timeout: Duration,
    lock: &Path,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<String> {
    let output = probe_output(engine, args, timeout, lock, 32 * 1024 * 1024, cancel).await?;
    ensure!(
        output.status.success(),
        "Executable rejected request: {}",
        String::from_utf8_lossy(if output.stderr.is_empty() {
            &output.stdout
        } else {
            &output.stderr
        })
        .chars()
        .take(8192)
        .collect::<String>()
    );
    Ok(String::from_utf8(output.stdout)?)
}

pub struct Output {
    pub status: std::process::ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub async fn probe_output(
    engine: &Path,
    args: &[OsString],
    timeout: Duration,
    lock: &Path,
    capacity: usize,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<Output> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("__engine-guard")
        .arg(lock)
        .arg(std::process::id().to_string())
        .arg(engine)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let parent = child.stdin.take();
    let stdout = child.stdout.take().context("Missing probe stdout")?;
    let stderr = child.stderr.take().context("Missing probe stderr")?;
    let operation = async {
        let (stdout, stderr, status) = tokio::join!(
            bounded(stdout, capacity),
            bounded(stderr, 64 * 1024),
            child.wait()
        );
        Ok(Output {
            status: status?,
            stdout: stdout?,
            stderr: stderr?,
        })
    };
    let cancellation = async {
        match cancel {
            Some(token) => token.cancelled().await,
            None => std::future::pending::<()>().await,
        }
    };
    let result = tokio::select! {
        result = tokio::time::timeout(timeout, operation) => result.context("Validation timed out").and_then(|value| value),
        () = cancellation => Err(anyhow::anyhow!("Validation cancelled")),
    };
    drop(parent);
    // Keep ownership until the guardian has reaped its child, also on timeout/output errors.
    child.wait().await?;
    result
}

pub async fn stop(child: &mut Child) -> Result<std::process::ExitStatus> {
    child.stdin.take();
    if let Ok(status) = tokio::time::timeout(Duration::from_secs(1), child.wait()).await {
        return Ok(status?);
    }
    #[cfg(unix)]
    if let Some(pid) = child.id() {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(pid as i32),
            nix::sys::signal::Signal::SIGTERM,
        );
    }
    if let Ok(status) = tokio::time::timeout(Duration::from_secs(15), child.wait()).await {
        return Ok(status?);
    }
    child.kill().await?;
    Ok(child.wait().await?)
}

/// Same executable acts as a parent-pipe guardian. No helper binary is distributed.
pub async fn guard(args: Vec<OsString>) -> Result<i32> {
    ensure!(args.len() >= 3, "Invalid internal guardian arguments");
    let _ownership = lock(Path::new(&args[0]))?;
    #[cfg(unix)]
    {
        let expected: i32 = args[1].to_string_lossy().parse()?;
        ensure!(
            nix::unistd::getppid().as_raw() == expected,
            "API parent exited before engine startup"
        );
    }
    let mut child = Command::new(&args[2])
        .args(&args[3..])
        .env("WIFI_RECOVERY_PARENT_PIPE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    // Child::wait closes Child.stdin; hold it separately until cancellation.
    let child_parent = child.stdin.take();
    let mut input = tokio::io::stdin();
    let mut byte = [0_u8];
    let status = tokio::select! {
        status = child.wait() => status?,
        _ = input.read(&mut byte) => { drop(child_parent); stop(&mut child).await? },
    };
    Ok(status.code().unwrap_or(1))
}
