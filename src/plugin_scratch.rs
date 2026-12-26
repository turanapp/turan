//! OS-provided encrypted storage for clients that require file-backed state.
//! Encryption keys are random, process-local and never saved in Keychain/argv.
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{MetadataExt, PermissionsExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use zeroize::Zeroizing;

pub struct Scratch {
    root: Option<TempDir>,
    mount: Option<PathBuf>,
    guardian: Option<Guardian>,
}
impl Scratch {
    pub fn new(encrypted: bool) -> Result<Self, String> {
        let root = tempfile::Builder::new()
            .prefix("turan-plugin-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .map_err(|_| "Unable to create private scratch storage.")?;
        let mut scratch = Self {
            root: Some(root),
            mount: None,
            guardian: None,
        };
        if !encrypted {
            return Ok(scratch);
        }
        let root = scratch.root.as_ref().unwrap().path();
        fs::write(root.join("owner.pid"), std::process::id().to_string())
            .map_err(|_| "Unable to prepare encrypted scratch storage.")?;
        let image = root.join("vault.dmg");
        let mount = root.join("mount");
        fs::create_dir(&mount).map_err(|_| "Unable to prepare encrypted scratch storage.")?;
        fs::set_permissions(&mount, fs::Permissions::from_mode(0o700))
            .map_err(|_| "Unable to protect scratch mount.")?;
        let mut random = Zeroizing::new([0u8; 32]);
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut *random))
            .map_err(|_| "System random source unavailable.")?;
        let mut password = Zeroizing::new(Vec::with_capacity(65));
        for byte in random.iter() {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            password.push(HEX[(byte >> 4) as usize]);
            password.push(HEX[(byte & 15) as usize]);
        }
        password.push(0); // hdiutil -stdinpass accepts a NUL-terminated password.
        run(
            &[
                "create",
                "-size",
                "64m",
                "-fs",
                "HFS+",
                "-encryption",
                "AES-256",
                "-stdinpass",
                "-volname",
                "TuranVault",
                image.to_str().ok_or("Invalid scratch path.")?,
            ],
            Some(&password),
        )?;
        fs::set_permissions(&image, fs::Permissions::from_mode(0o600))
            .map_err(|_| "Unable to protect encrypted image.")?;
        // Record before attach so Drop also handles a partial/failed attach.
        scratch.mount = Some(mount.clone());
        run(
            &[
                "attach",
                "-stdinpass",
                "-nobrowse",
                "-noautoopen",
                "-owners",
                "on",
                "-mountpoint",
                mount.to_str().ok_or("Invalid scratch path.")?,
                image.to_str().ok_or("Invalid scratch path.")?,
            ],
            Some(&password),
        )?;
        if fs::metadata(&mount)
            .map_err(|_| "Encrypted mount unavailable.")?
            .dev()
            == fs::metadata(root)
                .map_err(|_| "Scratch root unavailable.")?
                .dev()
        {
            return Err(
                "Encrypted scratch did not mount. Refusing file-backed credentials.".into(),
            );
        }
        fs::set_permissions(&mount, fs::Permissions::from_mode(0o700))
            .map_err(|_| "Unable to protect encrypted scratch.")?;
        scratch.guardian = Some(Guardian::start(root)?);
        Ok(scratch)
    }
    pub fn healthy(&mut self) -> bool {
        self.guardian
            .as_mut()
            .is_none_or(|g| matches!(g.child.try_wait(), Ok(None)))
    }
    pub fn path(&self) -> &Path {
        self.mount
            .as_deref()
            .unwrap_or_else(|| self.root.as_ref().unwrap().path())
    }
}
/// An empty encrypted mount may be reused only by its originating live session.
/// CLI files are removed before the mount goes back into the pool.
pub struct Lease {
    scratch: Option<Scratch>,
    session: std::sync::Arc<crate::plugin_security::Session>,
    generation: u64,
    epoch: u64,
    encrypted: bool,
}
impl Lease {
    pub fn new(
        session: std::sync::Arc<crate::plugin_security::Session>,
        encrypted: bool,
        reuse: bool,
    ) -> Result<Self, String> {
        let generation = session.generation();
        let epoch = crate::plugin_security::epoch();
        let cached = if encrypted && reuse {
            session
                .scratch
                .lock()
                .map_err(|_| "Scratch pool unavailable.")?
                .take()
                .filter(|(g, e, _)| *g == generation && *e == epoch)
                .map(|(_, _, s)| s)
        } else {
            None
        };
        let mut scratch = match cached {
            Some(s) => s,
            None => Scratch::new(encrypted)?,
        };
        if !scratch.healthy() {
            return Err("Secure scratch guardian exited.".into());
        }
        Ok(Self {
            scratch: Some(scratch),
            session,
            generation,
            epoch,
            encrypted: encrypted && reuse,
        })
    }
    pub fn path(&self) -> &Path {
        self.scratch.as_ref().unwrap().path()
    }
    pub fn healthy(&mut self) -> bool {
        self.scratch.as_mut().unwrap().healthy()
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let Some(mut scratch) = self.scratch.take() else {
            return;
        };
        if !self.encrypted {
            return;
        }
        let cleaned = fs::read_dir(scratch.path())
            .and_then(|entries| {
                for entry in entries {
                    let entry = entry?;
                    if entry.file_name().to_string_lossy().starts_with("turan-bw-") {
                        if entry.file_type()?.is_dir() {
                            fs::remove_dir_all(entry.path())?;
                        } else {
                            fs::remove_file(entry.path())?;
                        }
                    }
                }
                Ok(())
            })
            .is_ok();
        if cleaned
            && scratch.healthy()
            && self.generation == self.session.generation()
            && self.epoch == crate::plugin_security::epoch()
            && !crate::plugin_security::locked()
        {
            if let Ok(mut pool) = self.session.scratch.lock() {
                // Recheck under the pool lock against concurrent invalidation.
                if self.generation == self.session.generation()
                    && self.epoch == crate::plugin_security::epoch()
                {
                    *pool = Some((self.generation, self.epoch, scratch));
                }
            }
        }
    }
}

fn run(args: &[&str], password: Option<&[u8]>) -> Result<(), String> {
    let mut child = Command::new("/usr/bin/hdiutil")
        .args(args)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "macOS encrypted storage unavailable.")?;
    if let Some(password) = password {
        if let Err(_) = child
            .stdin
            .take()
            .ok_or("Missing encryption pipe.")?
            .write_all(password)
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Unable to provision encrypted storage.".into());
        }
    } else {
        child.stdin.take();
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) | Err(_) => {
                return Err(
                    "macOS encrypted storage unavailable. No unencrypted fallback is permitted."
                        .into(),
                );
            }
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Encrypted storage setup timed out.".into());
            }
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        // EOF on this pipe is also delivered by the kernel if Turan is SIGKILLed.
        if let Some(mut guardian) = self.guardian.take() {
            guardian.stop();
        }
        if let Some(mount) = &self.mount {
            let mounted = fs::metadata(mount)
                .ok()
                .zip(self.root.as_ref().and_then(|r| fs::metadata(r.path()).ok()))
                .is_some_and(|(m, r)| m.dev() != r.dev());
            if !mounted {
                return;
            }
            if run(&["detach", "-force", mount.to_str().unwrap_or("")], None).is_err() {
                // Never recursively remove a mounted filesystem. Keep only the
                // encrypted image + PID marker for the next startup cleanup.
                if let Some(root) = self.root.take() {
                    let _ = root.keep();
                }
            }
        }
    }
}

pub(crate) struct Guardian {
    child: Child,
    heartbeat: Option<ChildStdin>,
}
impl Guardian {
    fn start(root: &Path) -> Result<Self, String> {
        Self::spawn(&[
            "--turan-scratch-guardian".into(),
            root.as_os_str().to_owned(),
        ])
    }
    pub(crate) fn clipboard(board: &str, owner: &str) -> Result<Self, String> {
        Self::spawn(&[
            "--turan-clipboard-guardian".into(),
            board.into(),
            owner.into(),
        ])
    }
    fn spawn(args: &[std::ffi::OsString]) -> Result<Self, String> {
        #[cfg(not(test))]
        let executable =
            std::env::current_exe().map_err(|_| "Cannot locate secure storage guardian.")?;
        #[cfg(test)]
        let executable = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/debug/turan");
        let mut child = Command::new(executable)
            .args(args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|_| "Cannot start secure storage guardian.")?;
        let heartbeat = child.stdin.take();
        let mut output = child.stdout.take().ok_or("Missing guardian handshake.")?;
        unsafe {
            libc::fcntl(output.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK);
        }
        if let Some(pipe) = &heartbeat {
            unsafe {
                libc::fcntl(pipe.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
        let mut guardian = Self { child, heartbeat };
        let mut bytes = Vec::new();
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            let mut buf = [0; 6];
            match output.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    bytes.extend_from_slice(&buf[..n]);
                    if bytes == b"READY\n" {
                        return Ok(guardian);
                    }
                    if bytes.len() >= 6 {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(_) => break,
            }
        }
        guardian.stop();
        Err("Secure storage guardian did not acknowledge readiness.".into())
    }
    pub(crate) fn healthy(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
    pub(crate) fn activate_clipboard(
        &mut self,
        count: isize,
        expires_at_ms: u128,
        max_lifetime: Duration,
    ) -> Result<(), String> {
        self.heartbeat
            .as_mut()
            .ok_or("Clipboard guardian unavailable.")?
            .write_all(
                format!(
                    "{count} {expires_at_ms} {}\n",
                    max_lifetime.as_millis().min(30000)
                )
                .as_bytes(),
            )
            .map_err(|_| "Clipboard guardian unavailable.".into())
    }
    pub(crate) fn release_detached(mut self) {
        self.heartbeat.take();
        std::thread::spawn(move || {
            self.stop();
        });
    }
    fn stop(&mut self) {
        self.heartbeat.take();
        let until = Instant::now() + Duration::from_secs(35);
        while Instant::now() < until {
            if matches!(self.child.try_wait(), Ok(Some(_)) | Err(_)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Drop for Guardian {
    fn drop(&mut self) {
        self.stop();
    }
}

/// This entry point never starts GPUI or reads credentials. It has only a
/// private mount path and an EOF heartbeat; no key or vault data is passed.
pub fn guardian_main(root: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(root).map_err(|_| "Invalid guardian root.")?;
    if !root.is_absolute()
        || !meta.is_dir()
        || meta.uid() != unsafe { libc::getuid() }
        || meta.mode() & 0o077 != 0
        || !root
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("turan-plugin-"))
    {
        return Err("Invalid guardian root.".into());
    }
    let owner: u32 = fs::read_to_string(root.join("owner.pid"))
        .map_err(|_| "Missing owner.")?
        .parse()
        .map_err(|_| "Invalid owner.")?;
    if owner != unsafe { libc::getppid() as u32 } {
        return Err("Guardian owner mismatch.".into());
    }
    fs::write(root.join("guardian.pid"), std::process::id().to_string())
        .map_err(|_| "Guardian unavailable.")?;
    std::io::stdout()
        .write_all(b"READY\n")
        .map_err(|_| "Guardian handshake failed.")?;
    std::io::stdout()
        .flush()
        .map_err(|_| "Guardian handshake failed.")?;
    let mut discard = [0u8; 16];
    loop {
        match std::io::stdin().read(&mut discard) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    let mount = root.join("mount");
    if fs::metadata(&mount)
        .ok()
        .is_some_and(|m| m.dev() != meta.dev())
    {
        run(
            &["detach", "-force", mount.to_str().ok_or("Invalid mount.")?],
            None,
        )?;
    }
    fs::remove_dir_all(root).map_err(|_| "Guardian cleanup failed.")?;
    Ok(())
}
/// Detach abandoned encrypted mounts before any password-manager request.
pub fn cleanup_abandoned() -> Result<(), String> {
    let entries = fs::read_dir(std::env::temp_dir())
        .map_err(|_| "Cannot inspect abandoned secure workspaces.")?;
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("turan-plugin-")
        {
            continue;
        }
        let root = entry.path();
        let Ok(meta) = fs::symlink_metadata(&root) else {
            continue;
        };
        if !meta.is_dir() || meta.uid() != unsafe { libc::getuid() } || meta.mode() & 0o077 != 0 {
            continue;
        }
        let Some(pid) = fs::read_to_string(root.join("owner.pid"))
            .ok()
            .and_then(|s| s.parse::<i32>().ok())
        else {
            continue;
        };
        if pid <= 0
            || unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
        {
            continue;
        }
        let mount = root.join("mount");
        let mounted = || {
            fs::metadata(&mount)
                .ok()
                .is_some_and(|m| m.dev() != meta.dev())
        };
        if mounted()
            && run(
                &[
                    "detach",
                    "-force",
                    mount.to_str().ok_or("Invalid abandoned mount path.")?,
                ],
                None,
            )
            .is_err()
            && mounted()
        {
            return Err("Abandoned encrypted workspace could not be detached; vault access remains disabled.".into());
        }
        if let Err(error) = fs::remove_dir_all(&root) {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err("Abandoned encrypted workspace could not be removed.".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Requires real macOS DiskImages access; writes only a synthetic credential"]
    fn encrypted_round_trip() {
        let mut scratch = Scratch::new(true).expect("macOS encrypted scratch must be available");
        let root = scratch.root.as_ref().unwrap().path().to_owned();
        let image = root.join("vault.dmg");
        let mount = scratch.path().to_owned();
        let secret = b"TURAN_SYNTHETIC_SECURITY_TEST_TOKEN_947153628";
        fs::write(mount.join("credential-test"), secret).unwrap();
        assert_ne!(
            fs::metadata(&mount).unwrap().dev(),
            fs::metadata(&root).unwrap().dev()
        );
        assert_eq!(fs::metadata(&mount).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&mount).unwrap().uid(), unsafe {
            libc::getuid()
        });
        assert_eq!(fs::metadata(&root).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&image).unwrap().mode() & 0o777, 0o600);
        run(&["detach", "-force", mount.to_str().unwrap()], None).unwrap();
        scratch.mount = None;
        assert!(!mount.join("credential-test").exists());
        let disk = fs::read(&image).unwrap();
        assert!(!disk.windows(secret.len()).any(|w| w == secret));
        assert!(
            run(
                &[
                    "attach",
                    "-stdinpass",
                    "-nobrowse",
                    "-noautoopen",
                    "-mountpoint",
                    mount.to_str().unwrap(),
                    image.to_str().unwrap()
                ],
                Some(b"wrong-test-password\0")
            )
            .is_err()
        );
        drop(scratch);
        assert!(!root.exists());
    }
}

/// Migrate temporary plaintext CLI state from the initial prototype. Never
/// traverse symlinks or mounted/encrypted workspaces; unrelated files stay put.
pub fn cleanup_legacy_plaintext() -> Result<(), String> {
    cleanup_legacy_in(&std::env::temp_dir(), true)?;
    if let Some(home) = std::env::var_os("HOME") {
        let base = PathBuf::from(home).join("Library/Application Support/Turan/plugin-data");
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                if private_directory(&entry.path()) {
                    cleanup_legacy_in(&entry.path(), false)?;
                }
            }
        }
    }
    Ok(())
}
fn private_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).ok().is_some_and(|m| {
        m.is_dir() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0
    })
}
fn cleanup_legacy_in(base: &Path, host_roots: bool) -> Result<(), String> {
    let Ok(entries) = fs::read_dir(base) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(meta) = fs::symlink_metadata(&path).ok().filter(|m| {
            m.is_dir() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o022 == 0
        }) else {
            continue;
        };
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("turan-bw-") && meta.mode() & 0o077 == 0 {
            fs::remove_dir_all(path)
                .map_err(|_| "Legacy credential scratch could not be removed.")?;
        } else if host_roots
            && name.starts_with("turan-plugin-")
            && !path.join("owner.pid").exists()
        {
            cleanup_legacy_in(&path, false)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod guardian_tests {
    use super::*;
    #[test]
    #[ignore = "Helper used only by the real SIGKILL integration test"]
    fn crash_child() {
        let Some(marker) = std::env::var_os("TURAN_CRASH_MARKER") else {
            return;
        };
        let scratch = Scratch::new(true).unwrap();
        let _clipboard = std::env::var("TURAN_CRASH_CLIPBOARD")
            .ok()
            .map(|name| crate::clipboard::synthetic_crash_clipboard(&name));
        fs::write(
            scratch.path().join("synthetic-token"),
            b"SYNTHETIC_CRASH_TEST_TOKEN",
        )
        .unwrap();
        fs::write(
            marker,
            scratch
                .root
                .as_ref()
                .unwrap()
                .path()
                .to_string_lossy()
                .as_bytes(),
        )
        .unwrap();
        std::thread::sleep(Duration::from_secs(40));
    }
    #[test]
    #[ignore = "Requires real macOS DiskImages; kills only its own synthetic test child"]
    fn guardian_cleans_up_after_host_sigkill() {
        let temp = tempfile::tempdir().unwrap();
        let marker = temp.path().join("workspace-path");
        let board_name = format!(
            "app.turan.security-test.crash-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let board = objc2_app_kit::NSPasteboard::pasteboardWithName(
            &objc2_foundation::NSString::from_str(&board_name),
        );
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "plugin_scratch::guardian_tests::crash_child",
            ])
            .env("TURAN_CRASH_MARKER", &marker)
            .env("TURAN_CRASH_CLIPBOARD", &board_name)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !marker.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let workspace = fs::read_to_string(&marker);
        let published = board
            .stringForType(&objc2_foundation::NSString::from_str(
                "public.utf8-plain-text",
            ))
            .map(|s| s.to_string());
        let _ = child.kill(); // SIGKILL: no Rust destructor is allowed to run.
        let _ = child.wait();
        let workspace = PathBuf::from(workspace.expect("encrypted workspace must be ready"));
        assert_eq!(
            published.as_deref(),
            Some("SYNTHETIC_CRASH_CLIPBOARD_TOKEN")
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while (workspace.exists()
            || board
                .stringForType(&objc2_foundation::NSString::from_str(
                    "public.utf8-plain-text",
                ))
                .is_some())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            board
                .stringForType(&objc2_foundation::NSString::from_str(
                    "public.utf8-plain-text"
                ))
                .is_none()
        );
        if workspace.exists() {
            let _ = cleanup_abandoned();
            panic!("guardian failed to clean up after SIGKILL");
        }
    }
    #[test]
    #[ignore = "Requires real macOS DiskImages; verifies guardian failure is fail closed"]
    fn dead_guardian_is_detected_and_parent_cleans_up() {
        let mut scratch = Scratch::new(true).unwrap();
        let root = scratch.root.as_ref().unwrap().path().to_owned();
        let guardian = scratch.guardian.as_mut().unwrap();
        guardian.child.kill().unwrap();
        guardian.child.wait().unwrap();
        assert!(!scratch.healthy());
        drop(scratch);
        assert!(!root.exists());
    }
    #[test]
    fn legacy_cleanup_preserves_unrelated_files_and_does_not_follow_symlinks() {
        use std::os::unix::fs::symlink;
        let base = tempfile::tempdir().unwrap();
        let legacy = base.path().join("turan-plugin-legacy");
        let secret = legacy.join("turan-bw-old");
        fs::create_dir_all(&secret).unwrap();
        fs::set_permissions(&legacy, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(secret.join("data.json"), "synthetic-token").unwrap();
        fs::write(legacy.join("unrelated"), "keep").unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("keep"), "keep").unwrap();
        symlink(outside.path(), legacy.join("turan-bw-symlink")).unwrap();
        cleanup_legacy_in(base.path(), true).unwrap();
        assert!(!secret.exists());
        assert!(legacy.join("unrelated").exists());
        assert!(outside.path().join("keep").exists());
    }
}
