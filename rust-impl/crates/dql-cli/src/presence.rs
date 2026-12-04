//! Confirm that the person at the computer wants dqlrs to unlock its cache key.
//!
//! macOS asks for Touch ID or the login password through LocalAuthentication. Windows asks
//! through Windows Hello (face, fingerprint or PIN). Linux has no such prompt; there the key
//! sits in a Secret Service collection that stays locked between uses (`locked_collection`).
//!
//! A session without a desktop cannot answer a prompt. dqlrs then runs without its caches
//! rather than reading the key without asking.

use std::ffi::OsString;
#[cfg(any(target_os = "macos", windows))]
use std::time::Duration;

/// What the prompt says dqlrs wants to do.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
pub(crate) const REASON: &str = "unlock the dqlrs cache key";

/// How long an unanswered prompt is waited for.
#[cfg(any(target_os = "macos", windows))]
pub(crate) const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

const SSH_VARS: [&str; 3] = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"];

/// An error unless this session has a desktop where a prompt can be answered.
pub(crate) fn desktop_session() -> Result<(), String> {
    desktop_session_from(&|name| std::env::var_os(name), std::env::consts::OS)
}

fn desktop_session_from(var: &dyn Fn(&str) -> Option<OsString>, os: &str) -> Result<(), String> {
    let set = |name: &str| var(name).is_some_and(|value| !value.is_empty());
    if SSH_VARS.iter().any(|name| set(name)) {
        return Err(
            "this is an SSH session, where the unlock prompt cannot be answered".to_string(),
        );
    }
    if os == "linux" && !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return Err("there is no desktop session to answer the unlock prompt".to_string());
    }
    Ok(())
}

/// Ask for biometrics or the passcode. `Ok` only when the person confirmed.
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn confirm() -> Result<(), String> {
    desktop_session()?;
    platform::confirm(REASON)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::mpsc;

    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};

    use super::PROMPT_TIMEOUT;

    /// Touch ID, an Apple Watch, or the login password, whichever the Mac offers.
    pub(super) fn confirm(reason: &str) -> Result<(), String> {
        let policy = LAPolicy::DeviceOwnerAuthentication;
        // SAFETY: LAContext is created and used on this thread; the reply block is 'static and
        // only sends on a channel.
        let context = unsafe { LAContext::new() };
        if let Err(err) = unsafe { context.canEvaluatePolicy_error(policy) } {
            return Err(format!(
                "Touch ID or the login password cannot be asked for ({})",
                err.localizedDescription()
            ));
        }
        let (sender, receiver) = mpsc::sync_channel::<Result<(), String>>(1);
        let reply: RcBlock<dyn Fn(Bool, *mut NSError)> =
            RcBlock::new(move |ok: Bool, err: *mut NSError| {
                let result = if ok.as_bool() {
                    Ok(())
                } else {
                    // SAFETY: LocalAuthentication passes a valid NSError or null.
                    let detail = unsafe { err.as_ref() }
                        .map(|err| err.localizedDescription().to_string())
                        .unwrap_or_else(|| "not confirmed".to_string());
                    Err(detail)
                };
                let _ = sender.try_send(result);
            });
        let reason = NSString::from_str(reason);
        unsafe { context.evaluatePolicy_localizedReason_reply(policy, &reason, &reply) };
        match receiver.recv_timeout(PROMPT_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(detail)) => Err(format!("the unlock was not confirmed ({detail})")),
            Err(_) => {
                unsafe { context.invalidate() };
                Err("the unlock prompt was not answered in time".to_string())
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::sync::mpsc;

    use windows::core::{factory, HSTRING};
    use windows::Security::Credentials::UI::{
        UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability,
    };
    use windows::Win32::System::Console::GetConsoleWindow;
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    use windows_future::IAsyncOperation;

    use super::PROMPT_TIMEOUT;

    /// Windows Hello: face, fingerprint or PIN.
    pub(super) fn confirm(reason: &str) -> Result<(), String> {
        let reason = reason.to_string();
        let (sender, receiver) = mpsc::sync_channel(1);
        // The WinRT calls block until the prompt closes; a thread lets an unanswered prompt
        // time out like the macOS one.
        std::thread::spawn(move || {
            let _ = sender.send(verify(&reason));
        });
        receiver.recv_timeout(PROMPT_TIMEOUT).unwrap_or_else(|_| {
            Err("the Windows Hello prompt was not answered in time".to_string())
        })
    }

    fn verify(reason: &str) -> Result<(), String> {
        let availability = UserConsentVerifier::CheckAvailabilityAsync()
            .and_then(|operation| operation.join())
            .map_err(|err| format!("Windows Hello cannot be asked ({err})"))?;
        if availability != UserConsentVerifierAvailability::Available {
            return Err(format!(
                "Windows Hello is not ready ({}); set up a PIN, face or fingerprint",
                availability_text(availability)
            ));
        }
        let interop = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()
            .map_err(|err| format!("Windows Hello cannot be asked ({err})"))?;
        // A console has no window of its own in Windows Terminal; the prompt goes in front of
        // whatever window the person is using.
        // SAFETY: plain Win32 calls with no arguments.
        let window = unsafe {
            let foreground = GetForegroundWindow();
            if foreground.is_invalid() {
                GetConsoleWindow()
            } else {
                foreground
            }
        };
        // SAFETY: `window` is a window handle or null, which the API accepts.
        let operation: IAsyncOperation<UserConsentVerificationResult> =
            unsafe { interop.RequestVerificationForWindowAsync(window, &HSTRING::from(reason)) }
                .map_err(|err| format!("Windows Hello cannot be asked ({err})"))?;
        let result = operation
            .join()
            .map_err(|err| format!("Windows Hello failed ({err})"))?;
        if result == UserConsentVerificationResult::Verified {
            Ok(())
        } else {
            Err(format!(
                "the unlock was not confirmed ({})",
                result_text(result)
            ))
        }
    }

    fn availability_text(value: UserConsentVerifierAvailability) -> &'static str {
        match value {
            UserConsentVerifierAvailability::DeviceNotPresent => "no Hello device",
            UserConsentVerifierAvailability::NotConfiguredForUser => "not set up for this user",
            UserConsentVerifierAvailability::DisabledByPolicy => "turned off by policy",
            UserConsentVerifierAvailability::DeviceBusy => "device busy",
            _ => "unavailable",
        }
    }

    fn result_text(value: UserConsentVerificationResult) -> &'static str {
        match value {
            UserConsentVerificationResult::Canceled => "cancelled",
            UserConsentVerificationResult::RetriesExhausted => "too many attempts",
            UserConsentVerificationResult::DeviceBusy => "device busy",
            UserConsentVerificationResult::DisabledByPolicy => "turned off by policy",
            UserConsentVerificationResult::NotConfiguredForUser => "not set up for this user",
            UserConsentVerificationResult::DeviceNotPresent => "no Hello device",
            _ => "not verified",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn check(vars: &[(&str, &str)], os: &str) -> Result<(), String> {
        let vars: HashMap<String, OsString> = vars
            .iter()
            .map(|(name, value)| (name.to_string(), OsString::from(value)))
            .collect();
        desktop_session_from(&|name| vars.get(name).cloned(), os)
    }

    #[test]
    fn ssh_sessions_cannot_answer_a_prompt() {
        for name in SSH_VARS {
            for os in ["macos", "windows", "linux"] {
                let err = check(&[(name, "10.0.0.1 22"), ("DISPLAY", ":0")], os).unwrap_err();
                assert!(err.contains("SSH"), "{name} on {os}: {err}");
            }
        }
        assert!(check(&[("SSH_TTY", "")], "macos").is_ok());
    }

    #[test]
    fn linux_needs_a_display() {
        assert!(check(&[], "linux").unwrap_err().contains("desktop"));
        assert!(check(&[("DISPLAY", "")], "linux").is_err());
        assert!(check(&[("DISPLAY", ":0")], "linux").is_ok());
        assert!(check(&[("WAYLAND_DISPLAY", "wayland-0")], "linux").is_ok());
        assert!(check(&[], "macos").is_ok());
        assert!(check(&[], "windows").is_ok());
    }
}
