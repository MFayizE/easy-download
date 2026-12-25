//! A `cookies.txt` for one `yt-dlp` run. Nothing calls this yet: no part of Downdeck passes cookies
//! to `yt-dlp` so far.

use std::fmt::Write as _;
use std::path::PathBuf;

use super::private_temp::PrivateTempDir;
use super::runner::RunnerError;

/// One cookie the user agreed to hand over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetscapeCookie {
    pub domain: String,
    pub include_subdomains: bool,
    pub path: String,
    pub secure: bool,
    /// Unix time in seconds; `0` for a cookie of the browser session.
    pub expires: u64,
    pub name: String,
    pub value: String,
}

/// Writes `cookies` to a file in `temp` that only the current user can read, and that goes away
/// with `temp`.
pub fn write_ephemeral_netscape_cookies(
    temp: &PrivateTempDir,
    cookies: &[NetscapeCookie],
) -> Result<PathBuf, RunnerError> {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for cookie in cookies {
        push_line(&mut out, cookie)?;
    }
    let path = temp.path().join("cookies.txt");
    dm_platform::write_secret_file_user_only(&path, out.as_bytes())?;
    Ok(path)
}

fn push_line(out: &mut String, cookie: &NetscapeCookie) -> Result<(), RunnerError> {
    let refuse = |why: &str| Err(RunnerError::InvalidOption("cookies", why.to_owned()));
    let host = cookie.domain.trim_start_matches('.');
    let fields = [host, &cookie.path, &cookie.name, &cookie.value];
    // A tab or a line break in a field would add a field or a whole cookie.
    if fields
        .iter()
        .any(|field| field.chars().any(char::is_control))
    {
        return refuse("cookie fields must not contain control characters");
    }
    // A line that starts with `#` is a comment.
    if host.is_empty() || host.starts_with('#') {
        return refuse("a cookie needs a domain");
    }
    let flag = |on: bool| if on { "TRUE" } else { "FALSE" };
    // The reader refuses the whole file when the dot and the flag disagree.
    let dot = if cookie.include_subdomains { "." } else { "" };
    let _ = writeln!(
        out,
        "{dot}{host}\t{}\t{}\t{}\t{}\t{}\t{}",
        flag(cookie.include_subdomains),
        cookie.path,
        flag(cookie.secure),
        cookie.expires,
        cookie.name,
        cookie.value
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie() -> NetscapeCookie {
        NetscapeCookie {
            domain: "example.com".to_owned(),
            include_subdomains: true,
            path: "/".to_owned(),
            secure: true,
            expires: 1_900_000_000,
            name: "sid".to_owned(),
            value: "abc=def".to_owned(),
        }
    }

    #[test]
    fn the_file_is_private_and_goes_away_with_the_folder() {
        let data = tempfile::tempdir().expect("data");
        let temp = PrivateTempDir::create(data.path()).expect("private folder");
        let host_only = NetscapeCookie {
            domain: ".www.example.com".to_owned(),
            include_subdomains: false,
            secure: false,
            expires: 0,
            ..cookie()
        };
        let path = write_ephemeral_netscape_cookies(&temp, &[cookie(), host_only]).expect("file");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            "# Netscape HTTP Cookie File\n\
             .example.com\tTRUE\t/\tTRUE\t1900000000\tsid\tabc=def\n\
             www.example.com\tFALSE\t/\tFALSE\t0\tsid\tabc=def\n"
        );
        assert!(dm_platform::file_is_owner_only(&path).expect("access"));
        drop(temp);
        assert!(!path.exists());
    }

    #[test]
    fn a_field_can_not_add_a_field_or_a_line() {
        let data = tempfile::tempdir().expect("data");
        let temp = PrivateTempDir::create(data.path()).expect("private folder");
        for bad in ["a\tb", "a\nb", "a\rb", "a\0b", "a\u{85}b"] {
            let text = || bad.to_owned();
            for changed in [
                NetscapeCookie {
                    domain: text(),
                    ..cookie()
                },
                NetscapeCookie {
                    path: text(),
                    ..cookie()
                },
                NetscapeCookie {
                    name: text(),
                    ..cookie()
                },
                NetscapeCookie {
                    value: text(),
                    ..cookie()
                },
            ] {
                let result = write_ephemeral_netscape_cookies(&temp, &[changed]);
                assert!(
                    matches!(result, Err(RunnerError::InvalidOption(..))),
                    "{bad:?}"
                );
            }
        }
        for domain in ["", ".", "#example.com"] {
            let changed = NetscapeCookie {
                domain: domain.to_owned(),
                ..cookie()
            };
            assert!(
                write_ephemeral_netscape_cookies(&temp, &[changed]).is_err(),
                "{domain:?}"
            );
        }
        assert!(!temp.path().join("cookies.txt").exists());
    }
}
