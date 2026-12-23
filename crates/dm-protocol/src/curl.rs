//! Reads a `curl` command as browsers copy it ("Copy as cURL") and turns it into a request.
//!
//! The command is text from the clipboard, so it is untrusted. Nothing is executed, expanded or
//! read from disk. Options come from a closed list; an option that is not on it is refused by
//! name. Messages name options and headers, never their values.

use std::collections::BTreeMap;
use std::fmt;

use crate::Redacted;
use crate::request_headers::{HeaderProblem, check_request_headers};

/// The longest command that is looked at.
pub const MAX_CURL_COMMAND_BYTES: usize = 64 * 1024;
/// Longer names would be shortened by the sanitizer of every download name.
const MAX_FILE_NAME_BYTES: usize = 200;
const MAX_EXTENSION_BYTES: usize = 32;

/// What a command asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurlRequest {
    /// `http` or `https`, without a user name or password.
    pub url: String,
    pub headers: BTreeMap<String, Redacted<String>>,
    /// A plain file name, from `-o`.
    pub output_filename: Option<String>,
    /// What was left out. To be shown to the user.
    pub warnings: Vec<CurlWarning>,
}

/// A part of the command that has no effect here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurlWarning {
    CertificateCheckKept,
    ProxyIgnored(&'static str),
    NameResolutionIgnored(&'static str),
    /// A header with which the browser described its own connection.
    ConnectionHeader(&'static str),
}

impl fmt::Display for CurlWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CertificateCheckKept => {
                f.write_str("`--insecure` is ignored: certificates are always checked.")
            }
            Self::ProxyIgnored(option) => {
                write!(f, "`--{option}` is ignored: set a proxy in the settings.")
            }
            Self::NameResolutionIgnored(option) => {
                write!(
                    f,
                    "`--{option}` is ignored: host names are looked up as usual."
                )
            }
            Self::ConnectionHeader(name) => write!(
                f,
                "The header `{name}` is left out: it described the browser's own connection."
            ),
        }
    }
}

/// Why a command is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurlError {
    TooLarge,
    NotCurl,
    /// The text ends inside a quoted string or after an escape character.
    Unfinished,
    /// The text holds a NUL or bytes that are not UTF-8.
    InvalidText,
    /// A shell operator or a second command follows.
    TextAfterCommand,
    NoUrl,
    SeveralUrls,
    UnsupportedUrl,
    UrlWithCredentials,
    /// The name is absent when it does not look like an option name.
    UnknownOption(Option<String>),
    MissingValue(&'static str),
    Repeated(&'static str),
    Refused(&'static str, Refusal),
    OnlyGet,
    HeaderFile,
    CookieFile,
    OutputName,
    Header(HeaderProblem),
}

/// Why a known option is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    ReadsFile,
    SendsData,
    ChoosesFolder,
    Credentials,
    SecondRequest,
}

impl fmt::Display for CurlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge => f.write_str("The command is longer than 64 KiB."),
            Self::NotCurl => f.write_str("The text does not start with `curl`."),
            Self::Unfinished => {
                f.write_str("The command ends in the middle: a quote is not closed.")
            }
            Self::InvalidText => f.write_str("The command contains bytes that are not text."),
            Self::TextAfterCommand => f.write_str(
                "Another command follows the `curl` command, or the address is not in quotes.",
            ),
            Self::NoUrl => f.write_str("The command has no address."),
            Self::SeveralUrls => {
                f.write_str("The command has more than one address. Import one at a time.")
            }
            Self::UnsupportedUrl => {
                f.write_str("The address must start with `http://` or `https://`.")
            }
            Self::UrlWithCredentials => f.write_str(
                "The address contains a user name or password. Save them as a stored credential.",
            ),
            Self::UnknownOption(Some(name)) => write!(f, "The option `{name}` is not supported."),
            Self::UnknownOption(None) => f.write_str("The command has an unsupported option."),
            Self::MissingValue(option) => write!(f, "The option `--{option}` has no value."),
            Self::Repeated(option) => write!(f, "The option `--{option}` is given twice."),
            Self::Refused(option, refusal) => {
                let reason = match refusal {
                    Refusal::ReadsFile => "it reads or writes a local file",
                    Refusal::SendsData => "only downloads without a request body are supported",
                    Refusal::ChoosesFolder => "choose the folder in EASY DOWNLOAD",
                    Refusal::Credentials => {
                        "save the user name and password as a stored credential"
                    }
                    Refusal::SecondRequest => "import one request at a time",
                };
                write!(f, "The option `--{option}` is refused: {reason}.")
            }
            Self::OnlyGet => f.write_str("Only `GET` requests can be imported."),
            Self::HeaderFile => f.write_str("`--header` must not name a file."),
            Self::CookieFile => {
                f.write_str("`--cookie` must contain cookies, such as `name=value`, not a file.")
            }
            Self::OutputName => f.write_str(
                "`--output` must be a plain file name, without a folder or special characters.",
            ),
            Self::Header(problem) => write!(f, "The request headers are refused: {problem}."),
        }
    }
}

impl std::error::Error for CurlError {}

impl From<HeaderProblem> for CurlError {
    fn from(problem: HeaderProblem) -> Self {
        Self::Header(problem)
    }
}

/// Reads one `curl` command in POSIX shell or Windows `cmd` syntax.
///
/// # Errors
///
/// Returns why the command is refused. No message contains a header value, a credential or an
/// address.
pub fn parse_curl_command(input: &str) -> Result<CurlRequest, CurlError> {
    if input.len() > MAX_CURL_COMMAND_BYTES {
        return Err(CurlError::TooLarge);
    }
    let text = input.replace("\r\n", "\n");
    let text = text.trim();
    let words = if is_cmd_syntax(text) {
        split_cmd(text)?
    } else {
        split_posix(text)?
    };
    let mut words = words.into_iter();
    match words.next().as_deref() {
        Some("curl" | "curl.exe") => {}
        _ => return Err(CurlError::NotCurl),
    }
    let mut request = Request::default();
    while let Some(word) = words.next() {
        request.word(&word, &mut words)?;
    }
    request.finish()
}

// ----- options -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Kind {
    Url,
    Header,
    UserAgent,
    Referer,
    Cookie,
    Method,
    Output,
    /// How `curl` behaves here anyway, or something that only changes what it prints.
    NoEffect,
    Insecure,
    Proxy,
    NameResolution,
    Refused(Refusal),
}

impl Kind {
    const fn takes_value(self) -> bool {
        !matches!(self, Self::NoEffect | Self::Insecure)
    }
}

/// The closed list of options: short form, long form, meaning.
#[rustfmt::skip]
const OPTIONS: &[(Option<char>, &str, Kind)] = &[
    (None, "url", Kind::Url),
    (Some('H'), "header", Kind::Header),
    (Some('A'), "user-agent", Kind::UserAgent),
    (Some('e'), "referer", Kind::Referer),
    (Some('b'), "cookie", Kind::Cookie),
    (Some('X'), "request", Kind::Method),
    (Some('o'), "output", Kind::Output),
    (Some('L'), "location", Kind::NoEffect),
    (Some('s'), "silent", Kind::NoEffect),
    (Some('S'), "show-error", Kind::NoEffect),
    // Firefox adds it when the address has brackets, which are never expanded here.
    (Some('g'), "globoff", Kind::NoEffect),
    (None, "compressed", Kind::NoEffect),
    (None, "http1.1", Kind::NoEffect),
    (None, "http2", Kind::NoEffect),
    (Some('k'), "insecure", Kind::Insecure),
    (Some('x'), "proxy", Kind::Proxy),
    (None, "preproxy", Kind::Proxy),
    (None, "noproxy", Kind::Proxy),
    (None, "socks4", Kind::Proxy),
    (None, "socks4a", Kind::Proxy),
    (None, "socks5", Kind::Proxy),
    (None, "socks5-hostname", Kind::Proxy),
    (None, "resolve", Kind::NameResolution),
    (None, "connect-to", Kind::NameResolution),
    (None, "dns-servers", Kind::NameResolution),
    (None, "doh-url", Kind::NameResolution),
    (Some('K'), "config", Kind::Refused(Refusal::ReadsFile)),
    (Some('c'), "cookie-jar", Kind::Refused(Refusal::ReadsFile)),
    (Some('n'), "netrc", Kind::Refused(Refusal::ReadsFile)),
    (None, "netrc-file", Kind::Refused(Refusal::ReadsFile)),
    (Some('E'), "cert", Kind::Refused(Refusal::ReadsFile)),
    (None, "key", Kind::Refused(Refusal::ReadsFile)),
    (Some('d'), "data", Kind::Refused(Refusal::SendsData)),
    (None, "data-ascii", Kind::Refused(Refusal::SendsData)),
    (None, "data-binary", Kind::Refused(Refusal::SendsData)),
    (None, "data-raw", Kind::Refused(Refusal::SendsData)),
    (None, "data-urlencode", Kind::Refused(Refusal::SendsData)),
    (None, "json", Kind::Refused(Refusal::SendsData)),
    (Some('F'), "form", Kind::Refused(Refusal::SendsData)),
    (None, "form-string", Kind::Refused(Refusal::SendsData)),
    (Some('T'), "upload-file", Kind::Refused(Refusal::SendsData)),
    (None, "output-dir", Kind::Refused(Refusal::ChoosesFolder)),
    (None, "create-dirs", Kind::Refused(Refusal::ChoosesFolder)),
    (Some('u'), "user", Kind::Refused(Refusal::Credentials)),
    (Some('U'), "proxy-user", Kind::Refused(Refusal::Credentials)),
    (None, "oauth2-bearer", Kind::Refused(Refusal::Credentials)),
    (Some(':'), "next", Kind::Refused(Refusal::SecondRequest)),
];

#[derive(Default)]
struct Request {
    url: Option<String>,
    headers: BTreeMap<String, Redacted<String>>,
    output_filename: Option<String>,
    method_seen: bool,
    /// After `--`, every word is an address.
    only_urls: bool,
    warnings: Vec<CurlWarning>,
}

impl Request {
    fn word(
        &mut self,
        word: &str,
        rest: &mut impl Iterator<Item = String>,
    ) -> Result<(), CurlError> {
        if self.only_urls || !word.starts_with('-') || word == "-" {
            return self.set_url(word);
        }
        if word == "--" {
            self.only_urls = true;
            return Ok(());
        }
        if let Some(long) = word.strip_prefix("--") {
            let &(_, name, kind) = OPTIONS
                .iter()
                .find(|(_, name, _)| *name == long)
                .ok_or_else(|| unknown_long(long))?;
            return self.option(name, kind, || rest.next());
        }
        // `-sSL` is three options, and `-ofile` is one with its value.
        let mut letters = word[1..].chars();
        while let Some(letter) = letters.next() {
            let &(_, name, kind) = OPTIONS
                .iter()
                .find(|(short, ..)| *short == Some(letter))
                .ok_or_else(|| unknown_short(letter))?;
            let attached = letters.as_str();
            self.option(name, kind, || {
                if attached.is_empty() {
                    rest.next()
                } else {
                    Some(attached.to_owned())
                }
            })?;
            if kind.takes_value() {
                break;
            }
        }
        Ok(())
    }

    fn option(
        &mut self,
        name: &'static str,
        kind: Kind,
        value: impl FnOnce() -> Option<String>,
    ) -> Result<(), CurlError> {
        // Before the value is even looked at: it may be a password.
        if let Kind::Refused(refusal) = kind {
            return Err(CurlError::Refused(name, refusal));
        }
        if !kind.takes_value() {
            if matches!(kind, Kind::Insecure) {
                self.warn(CurlWarning::CertificateCheckKept);
            }
            return Ok(());
        }
        let value = value().ok_or(CurlError::MissingValue(name))?;
        match kind {
            Kind::Url => self.set_url(&value),
            Kind::Header => self.header_line(&value),
            Kind::UserAgent => self.add_header("User-Agent", &value),
            // `;auto` asks curl to update it on redirects, as the engine does.
            Kind::Referer => {
                self.add_header("Referer", value.strip_suffix(";auto").unwrap_or(&value))
            }
            // Without `=`, curl reads cookies from a file of that name.
            Kind::Cookie if !value.contains('=') || value.starts_with('@') => {
                Err(CurlError::CookieFile)
            }
            Kind::Cookie => self.add_header("Cookie", &value),
            Kind::Method if self.method_seen => Err(CurlError::Repeated(name)),
            Kind::Method if value == "GET" => {
                self.method_seen = true;
                Ok(())
            }
            Kind::Method => Err(CurlError::OnlyGet),
            Kind::Output if self.output_filename.is_some() => Err(CurlError::Repeated(name)),
            Kind::Output if is_plain_file_name(&value) => {
                self.output_filename = Some(value);
                Ok(())
            }
            Kind::Output => Err(CurlError::OutputName),
            Kind::Proxy => {
                self.warn(CurlWarning::ProxyIgnored(name));
                Ok(())
            }
            Kind::NameResolution => {
                self.warn(CurlWarning::NameResolutionIgnored(name));
                Ok(())
            }
            Kind::NoEffect | Kind::Insecure | Kind::Refused(_) => Ok(()),
        }
    }

    fn set_url(&mut self, word: &str) -> Result<(), CurlError> {
        if self.url.is_some() {
            return Err(CurlError::SeveralUrls);
        }
        self.url = Some(check_url(word)?);
        Ok(())
    }

    /// `Name: value`, or `Name;` for a header without a value.
    fn header_line(&mut self, line: &str) -> Result<(), CurlError> {
        if line.starts_with('@') {
            return Err(CurlError::HeaderFile);
        }
        if let Some((name, value)) = line.split_once(':') {
            return self.add_header(name, value);
        }
        let name = line.strip_suffix(';').ok_or(HeaderProblem::InvalidName)?;
        self.add_header(name, "")
    }

    fn add_header(&mut self, name: &str, value: &str) -> Result<(), CurlError> {
        let value = value.trim_matches([' ', '\t']);
        if let Some(name) = browser_connection_header(name, value) {
            self.warn(CurlWarning::ConnectionHeader(name));
            return Ok(());
        }
        // The map tells `Cookie` and `cookie` apart; a server would not.
        if self.headers.keys().any(|k| k.eq_ignore_ascii_case(name)) {
            return Err(HeaderProblem::Duplicate(name.to_owned()).into());
        }
        self.headers
            .insert(name.to_owned(), Redacted::new(value.to_owned()));
        Ok(check_request_headers(&self.headers)?)
    }

    fn warn(&mut self, warning: CurlWarning) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    fn finish(self) -> Result<CurlRequest, CurlError> {
        Ok(CurlRequest {
            url: self.url.ok_or(CurlError::NoUrl)?,
            headers: self.headers,
            output_filename: self.output_filename,
            warnings: self.warnings,
        })
    }
}

/// Browsers copy headers that belong to their own connection. With their usual values they say
/// nothing about the download and are left out; with any other value header validation refuses
/// them.
fn browser_connection_header(name: &str, value: &str) -> Option<&'static str> {
    let is = |other: &str| name.eq_ignore_ascii_case(other);
    if is("accept-encoding") {
        Some("Accept-Encoding")
    } else if is("connection") && ["keep-alive", "close"].contains(&value) {
        Some("Connection")
    } else if is("te") && value == "trailers" {
        Some("TE")
    } else {
        None
    }
}

/// `--user=name:password` is not `curl` syntax; the part after `=` must not be repeated.
fn unknown_long(long: &str) -> CurlError {
    let name = long.split('=').next().unwrap_or_default();
    let looks_like_a_name = (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.');
    CurlError::UnknownOption(looks_like_a_name.then(|| format!("--{name}")))
}

fn unknown_short(letter: char) -> CurlError {
    CurlError::UnknownOption(letter.is_ascii_alphanumeric().then(|| format!("-{letter}")))
}

// ----- values ------------------------------------------------------------------------------

/// Accepts `http` and `https` addresses without credentials. The daemon parses the address again;
/// this refuses everything that a URL parser would correct silently, such as `https:///user@host`.
fn check_url(word: &str) -> Result<String, CurlError> {
    // Chromium writes `\[`, because curl reads brackets and braces as patterns.
    let mut url = String::with_capacity(word.len());
    let mut chars = word.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('\\', Some('[' | ']' | '{' | '}')) => {}
            ('\\', _) => return Err(CurlError::UnsupportedUrl),
            (c, _) if c.is_control() || c.is_whitespace() => {
                return Err(CurlError::UnsupportedUrl);
            }
            (c, _) => url.push(c),
        }
    }
    let (scheme, rest) = url.split_once("://").ok_or(CurlError::UnsupportedUrl)?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(CurlError::UnsupportedUrl);
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err(CurlError::UrlWithCredentials);
    }
    if authority.is_empty() {
        return Err(CurlError::UnsupportedUrl);
    }
    Ok(url)
}

/// Whether `name` can be used as it is on every system. The whole command is refused otherwise;
/// a path is never shortened to its last part.
fn is_plain_file_name(name: &str) -> bool {
    const RESERVED: &[&str] = &["CON", "PRN", "AUX", "NUL"];
    let forbidden = |c: char| {
        c.is_control()
            || matches!(
                c,
                '/' | '\\'
                    | ':'
                    | '*'
                    | '?'
                    | '"'
                    | '<'
                    | '>'
                    | '|'
                    | '\u{061C}'
                    | '\u{200E}'
                    | '\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
            )
    };
    let clean = |part: &str| !part.is_empty() && part.trim() == part && !part.ends_with('.');
    if name == "-"
        || name.len() > MAX_FILE_NAME_BYTES
        || name.contains(forbidden)
        || name.contains("..")
        || !clean(name)
    {
        return false;
    }
    if let Some((stem, extension)) = name.rsplit_once('.')
        && !stem.is_empty()
        && !(clean(stem) && clean(extension) && extension.len() <= MAX_EXTENSION_BYTES)
    {
        return false;
    }
    // `NUL.txt` is the device too, and so is `COM1`.
    let device = name.split('.').next().unwrap_or_default().trim();
    let numbered = device
        .get(..3)
        .filter(|port| port.eq_ignore_ascii_case("COM") || port.eq_ignore_ascii_case("LPT"))
        .and_then(|port| device.get(port.len()..))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
    !numbered && !RESERVED.iter().any(|r| device.eq_ignore_ascii_case(r))
}

// ----- quoting -----------------------------------------------------------------------------

/// Whether the text is meant for Windows `cmd`. It decides by the first sign that only one of the
/// two has: a caret outside quotes, or `""` inside a quoted string.
fn is_cmd_syntax(text: &str) -> bool {
    if text
        .get(..8)
        .is_some_and(|t| t.eq_ignore_ascii_case("curl.exe"))
    {
        return true;
    }
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '^' => return true,
            '\'' => return false,
            '\\' => {
                chars.next();
            }
            '"' => {
                loop {
                    match chars.next() {
                        None => return false,
                        Some('\\') => {
                            chars.next();
                        }
                        Some('"') => break,
                        Some(_) => {}
                    }
                }
                if chars.peek() == Some(&'"') {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Splits the text as a POSIX shell does, with `$'…'`. Variables, command substitutions and
/// patterns stay text.
fn split_posix(text: &str) -> Result<Vec<String>, CurlError> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => finish_word(&mut words, &mut word)?,
            '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => {
                return Err(CurlError::TextAfterCommand);
            }
            '#' if word.is_none() => return Err(CurlError::TextAfterCommand),
            '\\' => match chars.next().ok_or(CurlError::Unfinished)? {
                '\n' => {}
                escaped => push(word.get_or_insert_default(), escaped),
            },
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or(CurlError::Unfinished)? {
                        '\'' => break,
                        c => push(word, c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next().ok_or(CurlError::Unfinished)? {
                        '"' => break,
                        '\\' => match chars.next().ok_or(CurlError::Unfinished)? {
                            '\n' => {}
                            c @ ('$' | '`' | '"' | '\\') => push(word, c),
                            c => {
                                word.push(b'\\');
                                push(word, c);
                            }
                        },
                        c => push(word, c),
                    }
                }
            }
            '$' if chars.next_if_eq(&'\'').is_some() => {
                ansi_c(&mut chars, word.get_or_insert_default())?;
            }
            c => push(word.get_or_insert_default(), c),
        }
    }
    finish_word(&mut words, &mut word)?;
    Ok(words)
}

/// The inside of `$'…'`, up to and including the closing quote.
fn ansi_c(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    word: &mut Vec<u8>,
) -> Result<(), CurlError> {
    /// Reads up to `max` digits.
    fn number(
        chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
        radix: u32,
        max: usize,
        first: Option<u32>,
    ) -> Option<u32> {
        let mut value = first;
        for _ in 0..max {
            let Some(digit) = chars.peek().and_then(|c| c.to_digit(radix)) else {
                break;
            };
            chars.next();
            value = Some(value.unwrap_or(0).wrapping_mul(radix).wrapping_add(digit));
        }
        value
    }
    let byte = |value: Option<u32>| {
        // As in bash, `\400` keeps its low eight bits.
        value
            .map(|v| v.to_le_bytes()[0])
            .ok_or(CurlError::InvalidText)
    };
    loop {
        match chars.next().ok_or(CurlError::Unfinished)? {
            '\'' => return Ok(()),
            '\\' => match chars.next().ok_or(CurlError::Unfinished)? {
                'a' => word.push(0x07),
                'b' => word.push(0x08),
                'e' | 'E' => word.push(0x1b),
                'f' => word.push(0x0c),
                'n' => word.push(b'\n'),
                'r' => word.push(b'\r'),
                't' => word.push(b'\t'),
                'v' => word.push(0x0b),
                c @ ('\\' | '\'' | '"' | '?') => push(word, c),
                c @ '0'..='7' => word.push(byte(number(chars, 8, 2, c.to_digit(8)))?),
                'x' => word.push(byte(number(chars, 16, 2, None))?),
                c @ ('u' | 'U') => {
                    let digits = if c == 'u' { 4 } else { 8 };
                    let character = number(chars, 16, digits, None)
                        .and_then(char::from_u32)
                        .ok_or(CurlError::InvalidText)?;
                    push(word, character);
                }
                'c' => {
                    let letter = chars.next().ok_or(CurlError::Unfinished)?;
                    let letter = u8::try_from(letter).map_err(|_| CurlError::InvalidText)?;
                    word.push(letter & 0x1f);
                }
                c => {
                    word.push(b'\\');
                    push(word, c);
                }
            },
            c => push(word, c),
        }
    }
}

/// Splits the text as `cmd` and then the argument parser of a Windows program do.
fn split_cmd(text: &str) -> Result<Vec<String>, CurlError> {
    let line = strip_carets(text)?;
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' if !quoted => finish_word(&mut words, &mut word)?,
            // Backslashes are special only before a quote.
            '\\' => {
                let mut count = 1usize;
                while chars.next_if_eq(&'\\').is_some() {
                    count += 1;
                }
                let word = word.get_or_insert_default();
                if chars.peek() == Some(&'"') {
                    word.resize(word.len() + count / 2, b'\\');
                    if count % 2 == 1 {
                        chars.next();
                        word.push(b'"');
                    }
                } else {
                    word.resize(word.len() + count, b'\\');
                }
            }
            '"' if quoted && chars.next_if_eq(&'"').is_some() => {
                word.get_or_insert_default().push(b'"');
            }
            '"' => {
                word.get_or_insert_default();
                quoted = !quoted;
            }
            c => push(word.get_or_insert_default(), c),
        }
    }
    if quoted {
        return Err(CurlError::Unfinished);
    }
    finish_word(&mut words, &mut word)?;
    Ok(words)
}

/// What `cmd` does before it starts a program, except for `%NAME%`, which stays text.
fn strip_carets(text: &str) -> Result<String, CurlError> {
    let mut line = String::with_capacity(text.len());
    let mut quoted = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '^' if !quoted => {
                let mut escaped = chars.next().ok_or(CurlError::Unfinished)?;
                if escaped == '\n' {
                    // The line continues, and its first character is escaped as well.
                    escaped = chars.next().ok_or(CurlError::Unfinished)?;
                }
                line.push(escaped);
            }
            '\n' => return Err(CurlError::TextAfterCommand),
            '&' | '|' | '<' | '>' if !quoted => return Err(CurlError::TextAfterCommand),
            c => {
                if c == '"' {
                    quoted = !quoted;
                }
                line.push(c);
            }
        }
    }
    Ok(line)
}

fn push(word: &mut Vec<u8>, c: char) {
    word.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
}

fn finish_word(words: &mut Vec<String>, word: &mut Option<Vec<u8>>) -> Result<(), CurlError> {
    let Some(bytes) = word.take() else {
        return Ok(());
    };
    if bytes.contains(&0) {
        return Err(CurlError::InvalidText);
    }
    words.push(String::from_utf8(bytes).map_err(|_| CurlError::InvalidText)?);
    Ok(())
}
