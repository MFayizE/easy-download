//! `downdeck add --curl -`: a `curl` command from standard input. It is not accepted as an argument,
//! because other programs can read arguments and the shell saves them in its history.

use std::io::Read;

use dm_protocol::curl::{CurlError, CurlRequest, MAX_CURL_COMMAND_BYTES, parse_curl_command};

/// Shown, with exit code `2`, when `--curl` is followed by anything but `-`. The argument itself
/// is not repeated: it may hold cookies.
pub const STDIN_ONLY: &str = "`--curl` reads the command from standard input only, because \
     arguments are visible to other programs. Use `downdeck add --curl -` and paste the command, or \
     `downdeck add --curl - < command.txt`";

/// Reads and parses the command. Nothing is sent and no daemon is needed.
pub fn read(input: impl Read) -> Result<CurlRequest, String> {
    let limit = u64::try_from(MAX_CURL_COMMAND_BYTES).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    input
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("could not read standard input: {e}"))?;
    if bytes.len() > MAX_CURL_COMMAND_BYTES {
        return Err(CurlError::TooLarge.to_string());
    }
    let text = String::from_utf8(bytes).map_err(|_| CurlError::InvalidText.to_string())?;
    parse_curl_command(&text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn input_is_bounded_and_must_be_text() {
        let request = read(&b"curl https://example.com/f -o a.zip\n"[..]).unwrap();
        assert_eq!(request.output_filename.as_deref(), Some("a.zip"));
        // An endless input is not read to its end.
        assert!(read(std::io::repeat(b' ')).unwrap_err().contains("64 KiB"));
        assert!(read(&b"curl https://a/\xff"[..]).is_err());
    }
}
