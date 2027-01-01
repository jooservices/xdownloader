//! Restricts a file to the current user only (mode 0600 on Unix, one-entry ACL on Windows).
use std::io;
use std::path::Path;

/// Closes `file` to everybody but the current user: mode 0600 on Unix, one-entry access list on Windows.
///
/// # Errors
/// Returns an error if the permissions or access list cannot be updated.
#[cfg(unix)]
pub fn owner_only(file: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))
}

/// Closes `file` to everybody but the current user: the access list is cut to one entry, the user
/// with full control. Windows has no mode bits; `icacls` of the system does this, in two calls:
/// the first drops every entry that somebody gave the file itself, the second drops the entries it
/// inherits from its folder and gives the user full control. It is started directly with its
/// arguments, never through a shell, and each call has ten seconds.
///
/// # Errors
/// Returns an error if the environment variables are missing, `icacls` fails, or it times out.
#[cfg(windows)]
pub fn owner_only(file: &Path) -> io::Result<()> {
    let variable = |name: &str| {
        std::env::var(name).map_err(|_| io::Error::new(io::ErrorKind::NotFound, name.to_owned()))
    };
    let user = format!("{}\\{}", variable("USERDOMAIN")?, variable("USERNAME")?);
    let system = variable("SystemRoot")?;
    let program = Path::new(&system).join("System32").join("icacls.exe");
    let own = format!("{user}:F");
    for arguments in [vec!["/reset"], vec!["/inheritance:r", "/grant:r", &own]] {
        let mut command = std::process::Command::new(&program);
        command.arg(file).args(arguments);
        finish(command, std::time::Duration::from_secs(10))?;
    }
    Ok(())
}

/// Runs the program without input and output and waits for it at most `limit`.
#[cfg(windows)]
fn finish(mut command: std::process::Command, limit: std::time::Duration) -> io::Result<()> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let end = std::time::Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("icacls ended with {status}")))
            };
        }
        if std::time::Instant::now() >= end {
            child.kill()?;
            child.wait()?;
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "icacls took too long",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(unix)]
    fn is_owner_only(file: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(file).unwrap().permissions().mode() & 0o777 == 0o600
    }

    #[cfg(windows)]
    fn is_owner_only(file: &Path) -> bool {
        let output = std::process::Command::new("icacls")
            .arg(file)
            .output()
            .expect("icacls runs");
        String::from_utf8_lossy(&output.stdout)
            .matches(":(")
            .count()
            == 1
    }

    #[test]
    fn closes_a_file_to_other_users() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("secret.dat");
        fs::write(&file, b"hello").unwrap();
        owner_only(&file).unwrap();
        assert!(is_owner_only(&file));
    }

    #[test]
    fn reports_error_for_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(owner_only(&dir.path().join("absent")).is_err());
    }
}
