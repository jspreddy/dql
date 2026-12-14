//! Keep AWS credentials from leaking out of the `dqlrs` process (attack 14).
//!
//! Under `aws-vault exec`, the credentials are in the process environment. On Linux the same OS
//! user can read `/proc/<pid>/environ` of a dumpable process, and every child inherits the
//! environment.

use std::ffi::OsStr;
use std::process::Command;

/// Credential variables a child process does not need. Region and endpoint settings stay.
pub const AWS_SECRET_VARS: &[&str] = &[
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_SECURITY_TOKEN",
    "AWS_CREDENTIAL_EXPIRATION",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN",
    "AWS_CONTAINER_AUTHORIZATION_TOKEN_FILE",
    // aws-vault's passphrases unlock the vault itself (attack 15).
    "AWS_VAULT_FILE_PASSPHRASE",
    "AWS_VAULT_PASS_PASSWORD",
];

/// Variables that make a child load code it did not ask for (attack 16).
const LOADER_VARS: &[&str] = &[
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "PYTHONPATH",
    "PYTHONSTARTUP",
];

/// Make this process non-dumpable and turn core dumps off. On Linux, `/proc/<pid>/environ`,
/// `mem`, and `fd` then belong to root, and the same user cannot attach a debugger. Call it once,
/// at startup.
pub fn harden() {
    #[cfg(unix)]
    {
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: setrlimit reads one valid rlimit struct.
        unsafe {
            libc::setrlimit(libc::RLIMIT_CORE, &none);
        }
    }
    #[cfg(target_os = "linux")]
    // SAFETY: prctl with PR_SET_DUMPABLE takes integer arguments only.
    unsafe {
        libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
    }
}

/// Whether this process is dumpable. `None` off Linux.
#[cfg(target_os = "linux")]
pub fn dumpable() -> Option<bool> {
    // SAFETY: prctl with PR_GET_DUMPABLE takes integer arguments only.
    Some(unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) } != 0)
}

/// A command for `program` that does not inherit AWS credentials. Use it for every child that
/// does not call AWS: DynamoDB Local, Docker, git, key stores, the pager, the editor, and the
/// notebook's setup steps.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    for name in AWS_SECRET_VARS.iter().chain(LOADER_VARS) {
        command.env_remove(name);
    }
    command
}

/// A clean command for a base system tool (`ps`, `kill`, `tar`, `curl`), run from `/usr/bin` or
/// `/bin` rather than whatever `PATH` finds first, so a planted copy is not run (attack 16).
pub fn system_command(name: &str) -> Command {
    command(system_path(name))
}

fn system_path(name: &str) -> std::path::PathBuf {
    #[cfg(unix)]
    for dir in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        let path = std::path::Path::new(dir).join(name);
        if path.is_file() {
            return path;
        }
    }
    std::path::PathBuf::from(name)
}

/// Whether the running `dqlrs`, or the folder it is in, can be changed by this non-root user.
/// Anything running as the user could then replace it before the next `aws-vault exec`.
pub fn exe_writable() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: geteuid takes no arguments.
        if unsafe { libc::geteuid() } == 0 {
            return false;
        }
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let writable = |path: &std::path::Path| {
            use std::os::unix::ffi::OsStrExt;
            let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
                return false;
            };
            // SAFETY: access reads a NUL-terminated path.
            unsafe { libc::access(c_path.as_ptr(), libc::W_OK) == 0 }
        };
        writable(&exe) || exe.parent().is_some_and(writable)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_command_drops_aws_credentials() {
        let command = command("env");
        let removed: Vec<_> = command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect();
        for name in AWS_SECRET_VARS {
            assert!(removed.iter().any(|seen| seen == name), "{name}");
        }
        assert!(removed.iter().any(|seen| seen == "LD_PRELOAD"));
        assert!(!removed.iter().any(|seen| seen == "AWS_REGION"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn harden_makes_the_process_non_dumpable() {
        // Changes the test process too, which only stops core dumps and debuggers.
        harden();
        assert_eq!(dumpable(), Some(false));
        let mut limit = libc::rlimit {
            rlim_cur: 1,
            rlim_max: 1,
        };
        // SAFETY: getrlimit writes one rlimit struct.
        unsafe {
            libc::getrlimit(libc::RLIMIT_CORE, &mut limit);
        }
        assert_eq!(limit.rlim_cur, 0);
        // The process can still read its own /proc entries.
        assert!(std::env::current_exe().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn system_tools_come_from_system_folders() {
        let ps = system_path("ps");
        assert!(
            ps.starts_with("/usr/bin") || ps.starts_with("/bin"),
            "{}",
            ps.display()
        );
        assert_eq!(
            system_path("no-such-tool-dqlrs"),
            std::path::PathBuf::from("no-such-tool-dqlrs")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_child_sees_no_aws_credentials() {
        let output = command("env")
            .env("AWS_SESSION_TOKEN_CHECK", "kept")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(text.contains("AWS_SESSION_TOKEN_CHECK=kept"));
        // The test process may or may not hold AWS keys; the child never does.
        for name in AWS_SECRET_VARS {
            assert!(!text.contains(&format!("{name}=")), "{name}");
        }
    }
}
