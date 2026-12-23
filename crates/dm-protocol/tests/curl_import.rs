//! `T48`: a pasted `curl` command reads no file, weakens nothing and leaks no secret.
//!
//! The browser commands are the seeds of `fuzz_curl_parser`. They were written by the quoting
//! functions of Chromium (`NetworkLogView.ts`) and Firefox (`curl.js`) for one request each.

use std::fmt::Write as _;

use dm_protocol::curl::{
    CurlError, CurlRequest, CurlWarning, MAX_CURL_COMMAND_BYTES, Refusal, parse_curl_command,
};
use dm_protocol::request_headers::HeaderProblem;

const URL: &str =
    "https://downloads.example.com/files/report%20(final)!.zip?token=a%2Fb&part=[1]&sig=x^y";
const COOKIES: &str = "sid=ABC123%3D; theme=\"dark\"; pct=100%off; it's=ok";
const SENTINEL: &str = "hunter2-SENTINEL";

fn seed(name: &str) -> CurlRequest {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds/fuzz_curl_parser")
        .join(name);
    let text = std::fs::read_to_string(path).expect("seed");
    let unix = parse_curl_command(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
    // As the clipboard of Windows delivers it.
    assert_eq!(
        parse_curl_command(&text.replace('\n', "\r\n")).as_ref(),
        Ok(&unix)
    );
    unix
}

fn header<'a>(request: &'a CurlRequest, name: &str) -> Option<&'a str> {
    let value = request
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name));
    value.map(|(_, value)| value.expose_secret().as_str())
}

fn parse(command: &str) -> Result<CurlRequest, CurlError> {
    parse_curl_command(command)
}

/// Parses `curl https://example.com/f <options>`.
fn with(options: &str) -> Result<CurlRequest, CurlError> {
    parse(&format!("curl https://example.com/f {options}"))
}

#[test]
fn both_shells_give_the_same_request_for_every_browser() {
    for browser in ["chrome", "edge", "firefox"] {
        let bash = seed(&format!("{browser}.bash.txt"));
        let cmd = seed(&format!("{browser}.cmd.txt"));
        assert_eq!(bash, cmd, "{browser}");
        assert_eq!(bash.url, URL);
        assert_eq!(header(&bash, "cookie"), Some(COOKIES));
        assert_eq!(header(&bash, "x-path"), Some("ends-with\\"));
        assert_eq!(
            header(&bash, "authorization"),
            Some("Bearer eyJ.TEST-ONLY.sig")
        );
        assert_eq!(
            header(&bash, "referer"),
            Some("https://www.example.com/library?q=a&b=c")
        );
        assert_eq!(header(&bash, "accept-encoding"), None);
        assert_eq!(bash.output_filename, None);
    }
    let chrome = seed("chrome.cmd.txt");
    assert_eq!(
        header(&chrome, "sec-ch-ua"),
        Some("\"Google Chrome\";v=\"143\", \"Chromium\";v=\"143\", \"Not A(Brand\";v=\"24\"")
    );
    assert_eq!(header(&chrome, "x-empty"), Some(""));
    assert_eq!(chrome.warnings, []);
    // Firefox also copies the headers of its own connection.
    let expected = ["Accept-Encoding", "Connection", "TE"].map(CurlWarning::ConnectionHeader);
    assert_eq!(seed("firefox.bash.txt").warnings, expected);
}

#[test]
fn options_set_the_matching_headers_and_name() {
    let request =
        with("-LsS -A 'My Agent' -e 'https://r.example/;auto' -b a=1 -X GET -oreport.pdf")
            .expect("accepted");
    assert_eq!(header(&request, "user-agent"), Some("My Agent"));
    assert_eq!(header(&request, "referer"), Some("https://r.example/"));
    assert_eq!(header(&request, "cookie"), Some("a=1"));
    assert_eq!(request.output_filename.as_deref(), Some("report.pdf"));
    assert_eq!(request.warnings, []);
}

#[test]
fn insecure_proxy_and_name_resolution_only_warn() {
    let request = with(&format!(
        "-k --insecure -x http://u:{SENTINEL}@proxy.example:1 --resolve a:443:127.0.0.1"
    ))
    .expect("accepted");
    assert_eq!(
        request.warnings,
        [
            CurlWarning::CertificateCheckKept,
            CurlWarning::ProxyIgnored("proxy"),
            CurlWarning::NameResolutionIgnored("resolve"),
        ]
    );
    for warning in &request.warnings {
        assert!(!warning.to_string().contains(SENTINEL));
    }
}

#[test]
fn options_that_read_files_send_data_or_carry_credentials_are_refused() {
    use Refusal::{ChoosesFolder, Credentials, ReadsFile, SecondRequest, SendsData};
    for (options, name, refusal) in [
        ("-K curl.conf", "config", ReadsFile),
        ("--config -", "config", ReadsFile),
        ("-c jar", "cookie-jar", ReadsFile),
        ("--netrc", "netrc", ReadsFile),
        ("-d @body.json", "data", SendsData),
        ("-da=b", "data", SendsData),
        ("--data-raw x", "data-raw", SendsData),
        ("--data-binary @x", "data-binary", SendsData),
        ("--data-urlencode a@x", "data-urlencode", SendsData),
        ("--json {}", "json", SendsData),
        ("-F f=@x", "form", SendsData),
        ("-T x", "upload-file", SendsData),
        ("--output-dir /etc", "output-dir", ChoosesFolder),
        ("--create-dirs", "create-dirs", ChoosesFolder),
        ("-u a:b", "user", Credentials),
        ("-sua:b", "user", Credentials),
        ("--user a:b", "user", Credentials),
        ("--next https://example.com/2", "next", SecondRequest),
        ("-: https://example.com/2", "next", SecondRequest),
    ] {
        assert_eq!(
            with(options),
            Err(CurlError::Refused(name, refusal)),
            "{options}"
        );
    }
    for file in ["-H @secrets.txt", "--header @-"] {
        assert_eq!(with(file), Err(CurlError::HeaderFile), "{file}");
    }
    for file in ["-b cookies.txt", "-b @a=b", "--cookie ''"] {
        assert_eq!(with(file), Err(CurlError::CookieFile), "{file}");
    }
    for method in ["-X POST", "--request DELETE", "-Xget"] {
        assert_eq!(with(method), Err(CurlError::OnlyGet), "{method}");
    }
}

#[test]
fn unknown_options_are_refused_by_name() {
    let unknown = |name: &str| Err(CurlError::UnknownOption(Some(name.to_owned())));
    assert_eq!(with("--remote-name"), unknown("--remote-name"));
    assert_eq!(with("-O"), unknown("-O"));
    assert_eq!(with("-LO"), unknown("-O"));
    // `curl` has no such form, and the rest may be a password.
    assert_eq!(with("--user=admin:pw"), unknown("--user"));
    assert_eq!(with("--Ünknown"), Err(CurlError::UnknownOption(None)));
    assert_eq!(with("-H"), Err(CurlError::MissingValue("header")));
    assert_eq!(with("-o a -o b"), Err(CurlError::Repeated("output")));
}

#[test]
fn an_output_that_is_not_a_plain_name_refuses_the_command() {
    for name in [
        "/etc/cron.d/pwn",
        "..\\..\\x.exe",
        "C:\\Windows\\x.dll",
        "../x",
        "a/b",
        "a\\b",
        "..",
        ".",
        "a..b",
        "C:x",
        "x.txt:stream",
        "x\u{202e}gpj.exe",
        "x\u{7}",
        "a\nb",
        "CON",
        "con.txt",
        "PRN",
        "Aux.zip",
        "NUL",
        "nul.tar.gz",
        "COM1",
        "com9.txt",
        "LPT1",
        "lpt9",
        "COM¹",
        "NUL .x",
        "",
        " ",
        "a ",
        " a",
        "a.",
        "-",
        "a*",
        "a?",
        "a|b",
        "<a>",
        "a\"b",
    ] {
        // Quoted so that the value reaches the check unchanged.
        let quoted = name.replace('\\', "\\\\").replace('\n', "\\n");
        assert_eq!(
            with(&format!("-o $'{quoted}'")),
            Err(CurlError::OutputName),
            "{name:?}"
        );
    }
    for i in 1..=9 {
        for port in ["COM", "LPT"] {
            assert_eq!(with(&format!("-o {port}{i}")), Err(CurlError::OutputName));
        }
    }
    assert_eq!(
        with(&format!("-o {}", "a".repeat(201))),
        Err(CurlError::OutputName)
    );
    for name in [
        "report.pdf",
        "a b (1).tar.gz",
        ".profile",
        "COM10",
        "Bericht für Köln.pdf",
    ] {
        let request = with(&format!("--output '{name}'")).expect(name);
        assert_eq!(request.output_filename.as_deref(), Some(name));
    }
}

#[test]
fn addresses_are_http_without_credentials_and_only_one() {
    for url in [
        "file:///etc/passwd",
        "ftp://example.com/",
        "example.com/x",
        "https:/x",
        "https://",
        "https:///u:p@host/",
        "'https:\\\\u:p@host/'",
        "'https://a\\b/'",
        "'https://a b/'",
        "$'https://a\\tb/'",
        "javascript:alert(1)",
        "//example.com/",
        "-",
    ] {
        let result = parse(&format!("curl {url}"));
        assert!(
            matches!(
                result,
                Err(CurlError::UnsupportedUrl | CurlError::TextAfterCommand)
            ),
            "{url}: {result:?}"
        );
    }
    for url in [
        "https://admin:pw@example.com/",
        "http://admin@example.com",
        "HTTPS://@h/",
    ] {
        assert_eq!(
            parse(&format!("curl {url}")),
            Err(CurlError::UrlWithCredentials),
            "{url}"
        );
    }
    // An `@` after the host is no credential.
    assert!(parse("curl 'https://example.com/@scope/pkg?mail=a@b'").is_ok());
    assert_eq!(with("https://example.com/2"), Err(CurlError::SeveralUrls));
    assert_eq!(
        with("--url https://example.com/2"),
        Err(CurlError::SeveralUrls)
    );
    assert_eq!(
        with("-- https://example.com/2"),
        Err(CurlError::SeveralUrls)
    );
    assert_eq!(parse("curl -L"), Err(CurlError::NoUrl));
}

#[test]
fn headers_pass_the_rules_of_every_other_request() {
    for name in [
        "Host",
        "content-length",
        "Transfer-Encoding",
        "Upgrade",
        "Expect",
        "Range",
        "If-Range",
        "Proxy-Authorization",
        "proxy-connection",
    ] {
        let result = with(&format!("-H '{name}: 5'"));
        let disallowed = HeaderProblem::Disallowed(name.to_owned());
        assert_eq!(result, Err(CurlError::Header(disallowed)), "{name}");
    }
    for unusual in ["-H 'Connection: Upgrade'", "-H 'TE: gzip'"] {
        assert!(matches!(
            with(unusual),
            Err(CurlError::Header(HeaderProblem::Disallowed(_)))
        ));
    }
    for (options, problem) in [
        (
            "-H 'A: 1' -H 'a: 2'",
            HeaderProblem::Duplicate("a".to_owned()),
        ),
        (
            "-b a=1 -H 'cookie: b=2'",
            HeaderProblem::Duplicate("cookie".to_owned()),
        ),
        ("-H $'A: 1\\r\\nB: 2'", HeaderProblem::InvalidValue),
        ("-H 'A: é'", HeaderProblem::InvalidValue),
        ("-H 'no colon'", HeaderProblem::InvalidName),
        ("-H 'a b: c'", HeaderProblem::InvalidName),
        ("-H ': c'", HeaderProblem::InvalidName),
    ] {
        assert_eq!(with(options), Err(CurlError::Header(problem)), "{options}");
    }
    let many: Vec<String> = (0..33).map(|i| format!("-H 'x-{i}: 1'")).collect();
    let many = many.join(" ");
    assert_eq!(with(&many), Err(CurlError::Header(HeaderProblem::TooMany)));
    let long = format!("-H 'x: {}'", "a".repeat(16 * 1024));
    assert_eq!(with(&long), Err(CurlError::Header(HeaderProblem::TooLarge)));
}

#[test]
fn shell_syntax_is_never_expanded() {
    let request = with("-H \"x: $(id) `id` $HOME\" -H 'y: %PATH%'").expect("quoted text");
    assert_eq!(header(&request, "x"), Some("$(id) `id` $HOME"));
    assert_eq!(header(&request, "y"), Some("%PATH%"));
    let cmd = parse("curl.exe \"https://example.com/f\" -H \"x: %PATH%\"").expect("cmd");
    assert_eq!(header(&cmd, "x"), Some("%PATH%"));
    for tail in [
        "; rm -rf ~",
        "&& id",
        "| sh",
        "> /etc/passwd",
        "\nid",
        "& id",
        "$(id)",
        "# x",
        "< x",
    ] {
        assert_eq!(with(tail), Err(CurlError::TextAfterCommand), "{tail}");
    }
    for tail in ["& calc", "| more", "> x", "\ncalc"] {
        let command = format!("curl ^\"https://example.com/f^\" {tail}");
        assert_eq!(parse(&command), Err(CurlError::TextAfterCommand), "{tail}");
    }
    // An address with `&` and no quotes is two commands for the shell as well.
    assert_eq!(
        parse("curl https://a.example/?a=1&b=2"),
        Err(CurlError::TextAfterCommand)
    );
}

#[test]
fn unfinished_oversized_and_foreign_text_is_refused() {
    for unfinished in [
        "curl 'https://a/",
        "curl \"https://a/",
        "curl $'https://a/",
        "curl https://a/ \\",
        "curl $'\\",
        "curl ^\"https://a/",
        "curl ^\"https://a/^\" ^",
    ] {
        assert_eq!(
            parse(unfinished),
            Err(CurlError::Unfinished),
            "{unfinished}"
        );
    }
    for foreign in [
        "",
        "wget https://a/",
        "echo curl https://a/",
        "'curl x' https://a/",
        "https://a/",
    ] {
        assert_eq!(parse(foreign), Err(CurlError::NotCurl), "{foreign}");
    }
    for invalid in [
        "curl $'\\xff'",
        "curl $'\\0'",
        "curl $'\\ud800'",
        "curl $'\\x'",
        "curl a\0b",
    ] {
        assert_eq!(parse(invalid), Err(CurlError::InvalidText), "{invalid:?}");
    }
    let padding = " ".repeat(MAX_CURL_COMMAND_BYTES);
    assert_eq!(
        parse(&format!("curl https://a/{padding}")),
        Err(CurlError::TooLarge)
    );
}

/// Every way to fail after a secret has been read, and every way to put one in the wrong place.
#[test]
fn no_message_contains_a_secret() {
    let mut messages = String::new();
    for options in [
        format!("-u admin:{SENTINEL}"),
        format!("-uadmin:{SENTINEL}"),
        format!("--user=admin:{SENTINEL}"),
        format!("--proxy-user admin:{SENTINEL}"),
        format!("--oauth2-bearer {SENTINEL}"),
        format!("--{SENTINEL}"),
        format!("-H '{SENTINEL}'"),
        format!("-H 'Authorization: Bearer {SENTINEL}' -K x"),
        format!("-H 'Authorization: {SENTINEL}' -H 'authorization: {SENTINEL}'"),
        format!("-H 'Host: {SENTINEL}'"),
        format!("-H 'Authorization: {SENTINEL}é'"),
        format!("-b {SENTINEL}"),
        format!("-b 'a={SENTINEL}' -b 'a={SENTINEL}'"),
        format!("-b 'a={SENTINEL}' --unknown"),
        format!("-b 'a={SENTINEL}' 'open"),
        format!("-X {SENTINEL}"),
        format!("-o ../{SENTINEL}"),
        format!("-d {SENTINEL}"),
        format!("https://user:{SENTINEL}@example.com/"),
        format!("; echo {SENTINEL}"),
    ] {
        let error = with(&options).expect_err(&options);
        let _ = write!(messages, "{error}\n{error:?}\n");
    }
    let accepted = with(&format!("-b 'a={SENTINEL}' -H 'Authorization: {SENTINEL}'"));
    let _ = write!(messages, "{accepted:?}");
    assert!(!messages.contains(SENTINEL), "{messages}");
    assert!(messages.contains("stored credential"));
}
