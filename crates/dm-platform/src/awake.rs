//! Keeps the computer from going to sleep by itself. The screen may still go dark, and the user
//! can still send the computer to sleep.

/// The request to the system. It ends with this value, and also when the process ends in any way.
#[derive(Debug)]
pub struct StayAwake {
    #[cfg(windows)]
    _request: std::os::windows::io::OwnedHandle,
    #[cfg(unix)]
    holders: Vec<std::process::Child>,
}

impl StayAwake {
    /// `None` when the system has no such thing, as on most servers. May take some milliseconds.
    #[cfg(windows)]
    #[must_use]
    pub fn begin(reason: &str) -> Option<Self> {
        crate::windows::keep_system_awake(reason).map(|request| Self { _request: request })
    }

    /// `None` when the system has no such thing, as on most servers. May take some milliseconds.
    #[cfg(unix)]
    #[must_use]
    pub fn begin(reason: &str) -> Option<Self> {
        let holders: Vec<_> = commands(reason)
            .into_iter()
            .filter_map(|(program, args)| {
                std::process::Command::new(program)
                    .args(args)
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .ok()
            })
            .collect();
        (!holders.is_empty()).then_some(Self { holders })
    }
}

#[cfg(unix)]
impl Drop for StayAwake {
    fn drop(&mut self) {
        for mut holder in self.holders.drain(..) {
            // `cat` ends with its input, and the program around it ends with `cat`.
            drop(holder.stdin.take());
            #[cfg(target_os = "macos")]
            let _ = holder.kill();
            // Its end does not take long, but nobody has to wait for it.
            std::thread::spawn(move || holder.wait());
        }
    }
}

/// Programs that hold the request while they run. On Linux each desktop looks at its own one, and
/// they hold it until `cat` has no input any more: that is when this process ends.
#[cfg(unix)]
fn commands(reason: &str) -> Vec<(&'static str, Vec<String>)> {
    let texts = |args: &[&str]| args.iter().map(|&arg| arg.to_owned()).collect::<Vec<_>>();
    if cfg!(target_os = "macos") {
        let pid = std::process::id().to_string();
        return vec![("/usr/bin/caffeinate", texts(&["-i", "-w", &pid]))];
    }
    let why = format!("--why={reason}");
    vec![
        (
            "systemd-inhibit",
            texts(&["--what=idle", "--who=Downdeck", &why, "--mode=block", "cat"]),
        ),
        (
            "gnome-session-inhibit",
            texts(&[
                "--app-id",
                "downdeck",
                "--reason",
                reason,
                "--inhibit",
                "suspend",
                "cat",
            ]),
        ),
        ("kde-inhibit", texts(&["--power", "cat"])),
    ]
}

#[cfg(test)]
mod tests {
    use super::StayAwake;

    #[test]
    fn a_request_begins_ends_and_begins_again() {
        for _ in 0..2 {
            let request = StayAwake::begin("Downdeck test");
            // On Linux it depends on the programs of this computer.
            assert!(request.is_some() || cfg!(target_os = "linux"));
        }
    }
}
