//! System-python dependency preparation: a persistent pip `--target` directory
//! installed by a bounded Core child, so bare-python runs start without network
//! resolution. The uv launcher does its own resolution and never calls this.
use super::operations::{HostRuntimeSettings, PythonRuntime};
use nix::{
    sys::signal::{Signal, killpg},
    unistd::Pid,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const MARKER_FILE: &str = ".hydra-packages";

// Farm runs and submitter batches share one pylibs tree; two pip installs
// racing on the same --target would interleave files. Serialize installs.
static INSTALL_LOCK: LazyLock<tokio::sync::Mutex<()>> =
    LazyLock::new(|| tokio::sync::Mutex::const_new(()));

/// Retained install output cap; the pipes are still drained past this point.
const INSTALL_OUTPUT_LIMIT: usize = 1024 * 1024;

/// Read a child pipe to completion while retaining at most `limit` bytes.
/// Excess bytes are consumed and discarded so the writer never blocks on a
/// full pipe and memory stays bounded regardless of process chattiness.
async fn drain_bounded<R>(mut pipe: R, limit: usize) -> Vec<u8>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut kept = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                let room = limit.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..chunk.len().min(n).min(room)]);
            }
            Err(_) => break,
        }
    }
    kept
}

struct ProcessGroup(i32);
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let _ = killpg(Pid::from_raw(self.0), Signal::SIGKILL);
    }
}

fn package_digest(system_python: &Path, packages: &[String]) -> String {
    let mut joined = packages.to_vec();
    joined.sort();
    joined.push(system_python.display().to_string());
    let mut hasher = Sha256::new();
    hasher.update(joined.join("\n").as_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn pylibs_directory(work_dir: &Path) -> PathBuf {
    work_dir.join("pylibs")
}

/// Ensure the persistent pip `--target` tree matches `packages`, installing
/// through `<system_python> -m pip` when the marker does not match. Empty
/// packages never spawn pip. The install is serialized across callers sharing
/// a work directory, and the pip process group is killed on deadline, cancel,
/// or drop. Returns the directory to expose as PYTHONPATH.
pub(crate) async fn ensure_installed(
    settings: &HostRuntimeSettings,
    packages: &[String],
    deadline: tokio::time::Instant,
    cancel: &CancellationToken,
) -> anyhow::Result<PathBuf> {
    let pylibs = pylibs_directory(&settings.work_dir);
    if packages.is_empty() {
        return Ok(pylibs);
    }
    anyhow::ensure!(
        settings.system_python.is_absolute(),
        "system_python path must be absolute"
    );
    let marker = package_digest(&settings.system_python, packages);
    if std::fs::read_to_string(pylibs.join(MARKER_FILE)).is_ok_and(|saved| saved == marker) {
        return Ok(pylibs);
    }
    // Waiting for the install lock must respect the deadline: a caller queued
    // behind a long install fails as timed out instead of starting a pip run
    // with no time left.
    let _install = tokio::time::timeout_at(deadline, INSTALL_LOCK.lock())
        .await
        .map_err(|_| anyhow::anyhow!("pip install timed out"))?;
    // Re-check under the lock: another caller may have installed this exact
    // list while we waited.
    if std::fs::read_to_string(pylibs.join(MARKER_FILE)).is_ok_and(|saved| saved == marker) {
        return Ok(pylibs);
    }
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&pylibs)?;
    std::fs::set_permissions(&pylibs, std::fs::Permissions::from_mode(0o700))?;
    let cache = settings.work_dir.join("pip-cache");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&cache)?;
    let home = settings.work_dir.join("home");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&home)?;
    let mut command = Command::new(&settings.system_python);
    command
        .arg("-m")
        .arg("pip")
        .arg("--disable-pip-version-check")
        .arg("install")
        .arg("--target")
        .arg(&pylibs)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &home)
        .env("PIP_CACHE_DIR", &cache)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    let mut child = command.spawn().map_err(|e| {
        anyhow::anyhow!(
            "pip install failed to start via {}: {e}",
            settings.system_python.display()
        )
    })?;
    // Kills the whole group (pip plus build-isolation grandchildren) when this
    // scope exits on any path, including ?-propagated errors.
    let group = ProcessGroup(
        child
            .id()
            .ok_or_else(|| anyhow::anyhow!("pip child pid missing"))? as i32,
    );
    let out_pipe = child.stdout.take().unwrap();
    let err_pipe = child.stderr.take().unwrap();
    // Drain both pipes concurrently so a chatty stderr cannot wedge a run
    // behind an open stdout pipe. Output is drained fully but retained only
    // up to the bounded limit, so a hostile install script cannot grow memory.
    let out_reader = tokio::spawn(drain_bounded(out_pipe, INSTALL_OUTPUT_LIMIT));
    let err_reader = tokio::spawn(drain_bounded(err_pipe, INSTALL_OUTPUT_LIMIT));
    enum Outcome {
        Done(std::process::ExitStatus),
        Cancelled,
        TimedOut,
    }
    let outcome = tokio::select! {
        _ = cancel.cancelled() => Outcome::Cancelled,
        _ = tokio::time::sleep_until(deadline) => Outcome::TimedOut,
        status = child.wait() => Outcome::Done(status?),
    };
    match outcome {
        Outcome::Done(status) => {
            // The group guard drops on every path below; keep it alive through
            // the pipe reads so teardown happens after the readers finish.
            let stderr = err_reader.await.unwrap_or_default();
            let _ = out_reader.await;
            anyhow::ensure!(
                status.success(),
                "pip install failed ({}): {}",
                status,
                String::from_utf8_lossy(&stderr)
                    .chars()
                    .rev()
                    .take(1024)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect::<String>()
            );
            std::fs::write(pylibs.join(MARKER_FILE), &marker)?;
            drop(group);
            Ok(pylibs)
        }
        Outcome::Cancelled => {
            // Dropping `group` kills pip and its children; wait so no zombie
            // or half-installed tree is left behind.
            drop(group);
            let _ = child.wait().await;
            let _ = err_reader.await;
            let _ = out_reader.await;
            anyhow::bail!("pip install cancelled")
        }
        Outcome::TimedOut => {
            drop(group);
            let _ = child.wait().await;
            let _ = err_reader.await;
            let _ = out_reader.await;
            anyhow::bail!("pip install timed out")
        }
    }
}

/// Build the exploit command for the configured Python launcher. Returns the
/// command and whether PYTHONPATH injection into the run environment is needed.
pub(crate) fn python_command(
    settings: &HostRuntimeSettings,
    entrypoint: &Path,
    packages: &[String],
) -> anyhow::Result<(Command, bool)> {
    match settings.python_runtime {
        PythonRuntime::Uv => {
            anyhow::ensure!(settings.uv.is_absolute(), "uv path must be absolute");
            let mut command = Command::new(&settings.uv);
            command.arg("run").arg("--no-project");
            for package in packages {
                command.arg("--with").arg(package);
            }
            command.arg("python").arg("-u").arg(entrypoint);
            Ok((command, false))
        }
        PythonRuntime::System => {
            anyhow::ensure!(
                settings.system_python.is_absolute(),
                "system_python path must be absolute"
            );
            let mut command = Command::new(&settings.system_python);
            command.arg("-u").arg(entrypoint);
            Ok((command, true))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::DirBuilderExt;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    fn settings_with(work_dir: &Path, system_python: &Path) -> HostRuntimeSettings {
        HostRuntimeSettings {
            uv: "/usr/bin/uv".into(),
            python_runtime: PythonRuntime::System,
            system_python: system_python.to_path_buf(),
            work_dir: work_dir.to_path_buf(),
        }
    }

    #[test]
    fn uv_launcher_argv_is_unchanged_and_needs_no_pythonpath() {
        let settings = HostRuntimeSettings {
            uv: "/usr/bin/uv".into(),
            python_runtime: PythonRuntime::Uv,
            system_python: "/usr/bin/python3".into(),
            work_dir: "/w".into(),
        };
        let entrypoint = Path::new("/w/run/exploit.py");
        let (command, pythonpath) =
            python_command(&settings, entrypoint, &["requests".into()]).unwrap();
        let std = command.as_std();
        assert_eq!(std.get_program(), Path::new("/usr/bin/uv"));
        let argv: Vec<String> = std
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            argv,
            vec![
                "run",
                "--no-project",
                "--with",
                "requests",
                "python",
                "-u",
                "/w/run/exploit.py"
            ]
        );
        assert!(!pythonpath);
    }

    #[test]
    fn system_launcher_runs_bare_python_with_pythonpath() {
        let settings = HostRuntimeSettings {
            uv: "/usr/bin/uv".into(),
            python_runtime: PythonRuntime::System,
            system_python: "/opt/py/bin/python3".into(),
            work_dir: "/w".into(),
        };
        let entrypoint = Path::new("/w/run/exploit.py");
        let (command, pythonpath) = python_command(&settings, entrypoint, &[]).unwrap();
        let std = command.as_std();
        assert_eq!(std.get_program(), Path::new("/opt/py/bin/python3"));
        let argv: Vec<String> = std
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(argv, vec!["-u", "/w/run/exploit.py"]);
        assert!(pythonpath);
    }

    #[test]
    fn system_launcher_rejects_packages_without_uv() {
        // System launcher serves packages from the persistent tree; the argv
        // itself must never carry --with flags (no uv involved).
        let settings = HostRuntimeSettings {
            uv: "/usr/bin/uv".into(),
            python_runtime: PythonRuntime::System,
            system_python: "/usr/bin/python3".into(),
            work_dir: "/w".into(),
        };
        let entrypoint = Path::new("/w/run/exploit.py");
        let (command, _) =
            python_command(&settings, entrypoint, &["pwntools==4.15.0".into()]).unwrap();
        let argv: Vec<String> = command
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!argv.iter().any(|a| a.contains("pwntools")));
    }

    #[tokio::test]
    async fn empty_packages_never_spawn_pip_or_write_marker() {
        let directory = std::env::temp_dir().join(format!("hydra-pkgs-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let settings = settings_with(&directory, Path::new("/nonexistent/python"));
        let pylibs = ensure_installed(
            &settings,
            &[],
            tokio::time::Instant::now() + std::time::Duration::from_secs(30),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(pylibs, pylibs_directory(&directory));
        assert!(!pylibs.join(MARKER_FILE).exists());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[tokio::test]
    async fn packages_install_once_then_skip_until_the_list_changes() {
        let directory = std::env::temp_dir().join(format!("hydra-pkgs-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        // Fake python that counts pip invocations and pretends to install.
        let python = directory.join("python");
        std::fs::write(
            &python,
            format!(
                "#!/bin/bash\necho invoked >> {0}/pip-invocations\nexec true\n",
                directory.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();
        let settings = settings_with(&directory, &python);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        let packages = vec!["requests".to_string(), "idna==3.10".to_string()];
        let cancel = CancellationToken::new();
        let pylibs = ensure_installed(&settings, &packages, deadline, &cancel)
            .await
            .unwrap();
        assert_eq!(pylibs, pylibs_directory(&directory));
        assert!(pylibs.join(MARKER_FILE).is_file());
        assert_eq!(
            std::fs::read_to_string(directory.join("pip-invocations")).unwrap(),
            "invoked\n"
        );
        // Same list: marker matches, pip is not invoked again.
        ensure_installed(&settings, &packages, deadline, &cancel)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(directory.join("pip-invocations")).unwrap(),
            "invoked\n"
        );
        // Changed list reinstalls.
        let changed = vec!["requests".to_string()];
        ensure_installed(&settings, &changed, deadline, &cancel)
            .await
            .unwrap();
        let invocations = std::fs::read_to_string(directory.join("pip-invocations")).unwrap();
        assert_eq!(invocations.lines().count(), 2);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[tokio::test]
    async fn cancel_during_install_kills_pip_and_reports_cancelled() {
        let directory = std::env::temp_dir().join(format!("hydra-pkgs-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        // Fake python: the pip path spawns a background grandchild (same
        // process group) that writes the marker after 3 s, then the direct
        // child sleeps past any kill. kill_on_drop alone would SIGKILL only
        // the direct child and let the grandchild fire; the process-group
        // guard must take both down.
        let python = directory.join("python");
        std::fs::write(
            &python,
            format!(
                "#!/bin/bash\nif [[ $1 == -m ]]; then echo invoked >> {0}/pip-invocations; ( sleep 3; echo done >> {0}/pip-done ) & sleep 30; exec true; fi\nexec true\n",
                directory.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();
        let settings = settings_with(&directory, &python);
        let cancel = CancellationToken::new();
        let started = tokio::spawn({
            let cancel = cancel.clone();
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                cancel.cancel();
            }
        });
        let started_at = std::time::Instant::now();
        let result = ensure_installed(
            &settings,
            &["requests".to_string()],
            tokio::time::Instant::now() + std::time::Duration::from_secs(30),
            &cancel,
        )
        .await;
        started.await.unwrap();
        assert!(result.is_err());
        assert!(
            started_at.elapsed() < std::time::Duration::from_secs(20),
            "cancel must abort promptly"
        );
        assert!(
            std::fs::read_to_string(directory.join("pip-invocations"))
                .unwrap()
                .contains("invoked")
        );
        // Outlive the grandchild's write delay: a surviving group member
        // would have created the marker by now.
        tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
        assert!(
            !directory.join("pip-done").exists(),
            "pip process group (including grandchildren) must be killed"
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[tokio::test]
    async fn timed_out_install_kills_the_pip_process_group() {
        let directory = std::env::temp_dir().join(format!("hydra-pkgs-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let python = directory.join("python");
        std::fs::write(
            &python,
            format!(
                "#!/bin/bash\nif [[ $1 == -m ]]; then echo invoked >> {0}/pip-invocations; ( sleep 3; echo done >> {0}/pip-done ) & sleep 30; exec true; fi\nexec true\n",
                directory.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&python, std::fs::Permissions::from_mode(0o700)).unwrap();
        let settings = settings_with(&directory, &python);
        let result = ensure_installed(
            &settings,
            &["requests".to_string()],
            tokio::time::Instant::now() + std::time::Duration::from_millis(400),
            &CancellationToken::new(),
        )
        .await;
        assert!(result.is_err());
        assert!(
            result.err().unwrap().to_string().contains("timed out"),
            "deadline overrun must be reported as timeout"
        );
        // Outlive the grandchild's write delay: a survivor would have created
        // the marker by now if only the direct child had been killed.
        tokio::time::sleep(std::time::Duration::from_millis(3500)).await;
        assert!(
            !directory.join("pip-done").exists(),
            "pip group must be killed, not left running"
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// Queued installs must respect the deadline while waiting for the shared
    /// install lock instead of starting pip with no time left.
    #[tokio::test]
    async fn install_lock_wait_respects_deadline() {
        let directory = std::env::temp_dir().join(format!("hydra-pkgs-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let settings = settings_with(&directory, Path::new("/nonexistent/python"));
        // Another caller owns the install lock for a while. The guard lives in
        // the holder task itself, so it is released without this test's help.
        let (locked_tx, locked_rx) = tokio::sync::oneshot::channel::<()>();
        let holder = tokio::spawn(async move {
            let _held = INSTALL_LOCK.lock().await;
            let _ = locked_tx.send(());
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        });
        locked_rx.await.unwrap();
        let started = std::time::Instant::now();
        let result = ensure_installed(
            &settings,
            &["requests".to_string()],
            tokio::time::Instant::now() + std::time::Duration::from_millis(100),
            &CancellationToken::new(),
        )
        .await;
        assert!(result.is_err());
        assert!(
            result.err().unwrap().to_string().contains("timed out"),
            "queue wait must be reported as timeout"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_millis(400),
            "the deadline must bound the lock wait itself"
        );
        holder.await.unwrap();
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn digest_is_order_independent() {
        let python = Path::new("/usr/bin/python3");
        let a = package_digest(python, &["requests".into(), "idna==3.10".into()]);
        let b = package_digest(python, &["idna==3.10".into(), "requests".into()]);
        let c = package_digest(python, &["requests".into()]);
        let d = package_digest(
            Path::new("/opt/py/bin/python3"),
            &["requests".into(), "idna==3.10".into()],
        );
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d, "switching interpreters must invalidate the marker");
    }

    /// Pipe output must be drained fully (so pip never wedges on a full pipe)
    /// while retained memory stays bounded by the output limit.
    #[tokio::test]
    async fn output_is_bounded() {
        struct Counting {
            data: std::io::Cursor<Vec<u8>>,
            consumed: Arc<std::sync::atomic::AtomicU64>,
        }
        impl tokio::io::AsyncRead for Counting {
            fn poll_read(
                mut self: std::pin::Pin<&mut Self>,
                cx: &mut std::task::Context<'_>,
                buf: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                let before = self.data.position();
                let result = std::pin::Pin::new(&mut self.data).poll_read(cx, buf);
                self.consumed.fetch_add(
                    self.data.position() - before,
                    std::sync::atomic::Ordering::Relaxed,
                );
                result
            }
        }
        const LIMIT: usize = 64 * 1024;
        let total = 8 * 1024 * 1024usize;
        let consumed = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let reader = Counting {
            data: std::io::Cursor::new(vec![b'x'; total]),
            consumed: consumed.clone(),
        };
        let kept = drain_bounded(reader, LIMIT).await;
        assert_eq!(
            kept.len(),
            LIMIT,
            "retained output must be capped at the limit"
        );
        assert_eq!(
            consumed.load(std::sync::atomic::Ordering::Relaxed) as usize,
            total,
            "the whole stream must still be drained"
        );
        assert!(kept.iter().all(|b| *b == b'x'));
    }
}
