//! Answers a website that asks for a name and a password (RFC 7617 Basic, RFC 7616 Digest).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dm_core::traits::BoxFuture;
use dm_net::login::{AuthRequest, SiteLogins};
use dm_net::proxy::encode_base64;
use dm_protocol::Redacted;
use md5::Md5;
use sha2::{Digest as _, Sha256};

/// A name and a password.
#[derive(Debug, Clone)]
pub struct Login {
    pub name: String,
    pub password: Redacted<String>,
}

impl Login {
    /// `name:password`. A name with a colon is not possible with Basic, so it is not here either.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (name, password) = text.split_once(':')?;
        (!name.is_empty()).then(|| Self {
            name: name.to_owned(),
            password: Redacted::new(password.to_owned()),
        })
    }
}

/// Where the logins are stored. May wait for the credential store of the system.
pub type FindLogin = Arc<dyn Fn(String) -> BoxFuture<'static, Option<Login>> + Send + Sync>;

/// Remembers how each site wants to be answered, so that it is asked only once.
pub struct LoginBook {
    find: FindLogin,
    known: Mutex<HashMap<String, Known>>,
}

impl std::fmt::Debug for LoginBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginBook").finish_non_exhaustive()
    }
}

struct Known {
    login: Login,
    way: Way,
}

enum Way {
    Basic,
    Digest(DigestChallenge, u32),
}

impl LoginBook {
    #[must_use]
    pub fn new(find: FindLogin) -> Self {
        Self {
            find,
            known: Mutex::default(),
        }
    }

    /// After a login was changed or removed.
    pub fn forget_all(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Known>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Known {
    fn header(&mut self, request: AuthRequest<'_>) -> Option<Redacted<String>> {
        let Login { name, password } = &self.login;
        let password = password.expose_secret();
        let value = match &mut self.way {
            Way::Basic => {
                format!(
                    "Basic {}",
                    encode_base64(format!("{name}:{password}").as_bytes())
                )
            }
            Way::Digest(challenge, count) => {
                *count += 1;
                let own_nonce = own_nonce()?;
                challenge.answer(name, password, request, *count, &own_nonce)
            }
        };
        Some(Redacted::new(value))
    }
}

impl SiteLogins for LoginBook {
    fn known(&self, request: AuthRequest<'_>) -> Option<Redacted<String>> {
        self.lock().get_mut(request.site)?.header(request)
    }

    fn answer<'a>(
        &'a self,
        request: AuthRequest<'a>,
        challenges: &'a [String],
    ) -> BoxFuture<'a, Option<Redacted<String>>> {
        Box::pin(async move {
            let way = best_way(challenges)?;
            let login = (self.find)(request.site.to_owned()).await?;
            let mut known = Known { login, way };
            let header = known.header(request);
            self.lock().insert(request.site.to_owned(), known);
            header
        })
    }

    fn refused(&self, site: &str) {
        self.lock().remove(site);
    }
}

/// Digest does not show the password to anybody who listens, so it goes first.
fn best_way(challenges: &[String]) -> Option<Way> {
    let all: Vec<_> = challenges.iter().flat_map(|h| read_challenges(h)).collect();
    let digest = |hash: Hash| {
        all.iter()
            .filter(|(scheme, _)| scheme == "digest")
            .filter_map(|(_, params)| DigestChallenge::read(params))
            .find(|challenge| challenge.hash == hash)
    };
    if let Some(challenge) = digest(Hash::Sha256).or_else(|| digest(Hash::Md5)) {
        return Some(Way::Digest(challenge, 0));
    }
    all.iter()
        .any(|(scheme, _)| scheme == "basic")
        .then_some(Way::Basic)
}

type Params = HashMap<String, String>;

/// The challenges in one `WWW-Authenticate` header. Their schemes and names are in lower case.
fn read_challenges(header: &str) -> Vec<(String, Params)> {
    let mut found: Vec<(String, Params)> = Vec::new();
    let mut rest = header;
    loop {
        rest = rest.trim_start_matches([' ', '\t', ',']);
        let end = rest.find([' ', '\t', ',', '=']).unwrap_or(rest.len());
        if end == 0 {
            return found;
        }
        let word = rest[..end].to_ascii_lowercase();
        let after = rest[end..].trim_start_matches([' ', '\t']);
        let Some(value) = after.strip_prefix('=') else {
            found.push((word, Params::new()));
            rest = after;
            continue;
        };
        let (value, left) = read_value(value.trim_start_matches([' ', '\t']));
        if let Some((_, params)) = found.last_mut() {
            params.entry(word).or_insert(value);
        }
        rest = left;
    }
}

/// A word or a text in quotes, and what comes after it.
fn read_value(text: &str) -> (String, &str) {
    let Some(quoted) = text.strip_prefix('"') else {
        let end = text.find([' ', '\t', ',']).unwrap_or(text.len());
        return (text[..end].to_owned(), &text[end..]);
    };
    let mut value = String::new();
    let mut chars = quoted.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return (value, &quoted[at + 1..]),
            '\\' => value.extend(chars.next().map(|(_, c)| c)),
            c => value.push(c),
        }
    }
    (value, "")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hash {
    Md5,
    Sha256,
}

impl Hash {
    fn hex(self, text: &str) -> String {
        match self {
            Self::Md5 => hex(&Md5::digest(text)),
            Self::Sha256 => hex(&Sha256::digest(text)),
        }
    }
}

#[derive(Debug, Clone)]
struct DigestChallenge {
    hash: Hash,
    /// How the server named the algorithm, if it did.
    algorithm: Option<String>,
    /// `-sess`: the nonces are a part of the first hash.
    session: bool,
    realm: String,
    nonce: String,
    opaque: Option<String>,
    /// `qop=auth`. Very old servers do not know it.
    with_count: bool,
}

impl DigestChallenge {
    fn read(params: &Params) -> Option<Self> {
        let algorithm = params.get("algorithm").cloned();
        let name = algorithm.as_deref().unwrap_or("MD5").to_ascii_uppercase();
        let (hash, session) = match name.as_str() {
            "MD5" => (Hash::Md5, false),
            "MD5-SESS" => (Hash::Md5, true),
            "SHA-256" => (Hash::Sha256, false),
            "SHA-256-SESS" => (Hash::Sha256, true),
            _ => return None,
        };
        let with_count = match params.get("qop") {
            None => false,
            Some(offered) => {
                // `auth-int` alone also wants the content, which a download does not have.
                if !offered.split(',').any(|q| q.trim() == "auth") {
                    return None;
                }
                true
            }
        };
        Some(Self {
            hash,
            algorithm,
            session,
            realm: params.get("realm").cloned().unwrap_or_default(),
            nonce: params.get("nonce")?.clone(),
            opaque: params.get("opaque").cloned(),
            with_count,
        })
    }

    fn answer(
        &self,
        name: &str,
        password: &str,
        request: AuthRequest<'_>,
        count: u32,
        own_nonce: &str,
    ) -> String {
        let Self { realm, nonce, .. } = self;
        let mut who = self.hash.hex(&format!("{name}:{realm}:{password}"));
        if self.session {
            who = self.hash.hex(&format!("{who}:{nonce}:{own_nonce}"));
        }
        let what = self
            .hash
            .hex(&format!("{}:{}", request.method, request.target));
        let response = if self.with_count {
            format!("{who}:{nonce}:{count:08x}:{own_nonce}:auth:{what}")
        } else {
            format!("{who}:{nonce}:{what}")
        };
        let mut parts = vec![
            if name.is_ascii() {
                format!("username={}", quoted(name))
            } else {
                format!("username*=UTF-8''{}", percent_encoded(name))
            },
            format!("realm={}", quoted(realm)),
            format!("nonce={}", quoted(nonce)),
            format!("uri={}", quoted(request.target)),
            format!("response={}", quoted(&self.hash.hex(&response))),
        ];
        if let Some(algorithm) = &self.algorithm {
            parts.push(format!("algorithm={algorithm}"));
        }
        if let Some(opaque) = &self.opaque {
            parts.push(format!("opaque={}", quoted(opaque)));
        }
        if self.with_count {
            parts.push(format!("qop=auth, nc={count:08x}"));
        }
        if self.with_count || self.session {
            parts.push(format!("cnonce={}", quoted(own_nonce)));
        }
        format!("Digest {}", parts.join(", "))
    }
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn percent_encoded(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

fn own_nonce() -> Option<String> {
    let mut bytes = [0; 16];
    aws_lc_rs::rand::fill(&mut bytes).ok()?;
    Some(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    dm_storage::encode_hex_lower(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const REQUEST: AuthRequest<'static> = AuthRequest {
        site: "http://www.example.org",
        method: "GET",
        target: "/dir/index.html",
    };

    fn challenge(header: &str) -> DigestChallenge {
        let all = read_challenges(header);
        assert_eq!(all[0].0, "digest");
        DigestChallenge::read(&all[0].1).unwrap()
    }

    fn response_of(header: &str) -> String {
        let all = read_challenges(header);
        all[0].1["response"].clone()
    }

    /// The examples of RFC 7616, section 3.9.1.
    #[test]
    fn digest_answers_as_in_the_standard() {
        let own = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";
        for (algorithm, expected) in [
            ("MD5", "8ca523f5e9506fed4657c9700eebdbec"),
            (
                "SHA-256",
                "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1",
            ),
        ] {
            let asked = challenge(&format!(
                "Digest realm=\"http-auth@example.org\", qop=\"auth, auth-int\", \
                 algorithm={algorithm}, nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", \
                 opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\""
            ));
            let header = asked.answer("Mufasa", "Circle of Life", REQUEST, 1, own);
            assert_eq!(response_of(&header), expected);
            for part in [
                "username=\"Mufasa\"",
                "uri=\"/dir/index.html\"",
                &format!("algorithm={algorithm}"),
                "qop=auth",
                "nc=00000001",
                &format!("cnonce=\"{own}\""),
                "opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\"",
            ] {
                assert!(header.contains(part), "{part} in {header}");
            }
        }
    }

    /// RFC 2069 has no count and no nonce of the client.
    #[test]
    fn an_old_server_gets_the_old_answer() {
        let asked = challenge("Digest realm=\"r\", nonce=\"n\"");
        let header = asked.answer("u", "p", REQUEST, 1, "c");
        let who = Hash::Md5.hex("u:r:p");
        let what = Hash::Md5.hex("GET:/dir/index.html");
        assert_eq!(
            response_of(&header),
            Hash::Md5.hex(&format!("{who}:n:{what}"))
        );
        assert!(!header.contains("nc=") && !header.contains("cnonce"));
    }

    #[test]
    fn challenges_are_read_in_every_spelling() {
        let all = read_challenges(
            "Negotiate, Basic realm=\"a, \\\"b\\\"\" , DIGEST Realm = x,nonce=\"n\", stale=TRUE,",
        );
        let names: Vec<_> = all.iter().map(|(scheme, _)| scheme.as_str()).collect();
        assert_eq!(names, ["negotiate", "basic", "digest"]);
        assert_eq!(all[1].1["realm"], "a, \"b\"");
        assert_eq!(all[2].1["realm"], "x");
        assert_eq!(all[2].1["stale"], "TRUE");
        for broken in [
            "",
            ",,,",
            "=",
            "Digest realm=\"open",
            "a=b",
            "\"\"",
            "Digest =x",
        ] {
            let _ = read_challenges(broken);
        }
    }

    fn book(calls: Arc<Mutex<Vec<String>>>) -> LoginBook {
        LoginBook::new(Arc::new(move |site| {
            calls.lock().unwrap().push(site.clone());
            Box::pin(async move {
                (site == "https://a.test").then(|| Login::parse("Aladdin:open sesame").unwrap())
            })
        }))
    }

    fn ask(site: &str) -> AuthRequest<'_> {
        AuthRequest { site, ..REQUEST }
    }

    #[tokio::test]
    async fn a_login_stays_with_its_site_and_is_looked_up_once() {
        let calls = Arc::<Mutex<Vec<String>>>::default();
        let book = book(Arc::clone(&calls));
        let basic = ["Basic realm=\"x\"".to_owned()];
        assert!(book.known(ask("https://a.test")).is_none());
        let header = book.answer(ask("https://a.test"), &basic).await.unwrap();
        // The example of RFC 7617.
        assert_eq!(header.expose_secret(), "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert_eq!(book.known(ask("https://a.test")).unwrap(), header);
        for other in ["http://a.test", "https://a.test:8443", "https://b.test"] {
            assert!(book.known(ask(other)).is_none(), "{other}");
            assert!(book.answer(ask(other), &basic).await.is_none(), "{other}");
        }
        assert_eq!(calls.lock().unwrap().len(), 4);

        book.refused("https://a.test");
        assert!(book.known(ask("https://a.test")).is_none());
    }

    #[tokio::test]
    async fn digest_goes_first_and_counts() {
        let book = book(Arc::default());
        let offers = [
            "Basic realm=\"x\"".to_owned(),
            "Digest realm=\"x\", nonce=\"n\", qop=\"auth\"".to_owned(),
            "Digest realm=\"x\", nonce=\"n\", qop=\"auth\", algorithm=SHA-256".to_owned(),
        ];
        let first = book.answer(ask("https://a.test"), &offers).await.unwrap();
        let first = first.expose_secret();
        assert!(first.starts_with("Digest ") && first.contains("algorithm=SHA-256"));
        assert!(first.contains("nc=00000001"));
        let second = book.known(ask("https://a.test")).unwrap();
        assert!(second.expose_secret().contains("nc=00000002"));
        assert!(!format!("{second:?}").contains("Aladdin"));

        let unknown = [
            "Bearer x".to_owned(),
            "Digest algorithm=SHA-512, nonce=\"n\"".to_owned(),
        ];
        assert!(book.answer(ask("https://a.test"), &unknown).await.is_none());
    }

    #[test]
    fn a_login_needs_a_name() {
        assert_eq!(
            Login::parse("a:b:c").unwrap().password.expose_secret(),
            "b:c"
        );
        assert_eq!(Login::parse("a:").unwrap().password.expose_secret(), "");
        assert!(Login::parse(":b").is_none());
        assert!(Login::parse("ab").is_none());
    }
}
