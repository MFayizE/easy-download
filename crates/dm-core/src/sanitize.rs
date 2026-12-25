use std::path::{Component, Path, PathBuf};

use dm_protocol::PARTIAL_FILE_EXTENSION;

use crate::error::CoreError;

/// Maximum safe single-component filename length on ext4 / APFS / NTFS.
pub const MAX_FS_FILENAME_BYTES: usize = 255;

/// Suffix budget reserved for `.ddpart` (`7` bytes) + collision suffix `" (999)"` (`6` bytes).
pub const RESERVED_SUFFIX_BYTES: usize = 7 + 6;

/// Maximum sanitized final filename byte budget (`255 - 13 = 242` bytes).
pub const MAX_FINAL_FILENAME_BYTES: usize = MAX_FS_FILENAME_BYTES - RESERVED_SUFFIX_BYTES;

/// Hard stem ceiling (bytes) per `07_SECURITY_THREAT_MODEL.md` §2.2.
pub const MAX_STEM_BYTES: usize = 200;

/// Maximum retained extension byte length (excluding leading dot).
pub const MAX_EXT_BYTES: usize = 32;

const WINDOWS_RESERVED_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validated destination path guaranteed to be free of path traversal, Windows
/// reserved device names, Unicode BiDi spoofing, NTFS ADS colons, control
/// characters, and UTF-8 / 255-byte overflow.
///
/// Constructible ONLY through [`resolve_safe_dest`] or [`resolve_safe_template`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeDestPath {
    dest_dir: PathBuf,
    relative_path: PathBuf,
    filename: String,
}

impl SafeDestPath {
    /// Base destination directory approved by configuration or user.
    pub fn dest_dir(&self) -> &Path {
        &self.dest_dir
    }

    /// Validated relative path composed exclusively of `Component::Normal` segments.
    pub fn relative_path(&self) -> &Path {
        &self.relative_path
    }

    /// Sanitized final basename (`<= 242` UTF-8 bytes).
    pub fn filename(&self) -> &str {
        &self.filename
    }

    /// Full target path (`dest_dir.join(relative_path)`).
    pub fn final_path(&self) -> PathBuf {
        self.dest_dir.join(&self.relative_path)
    }

    /// Full in-progress partial path (`<final_path>.ddpart`, guaranteed `<= 255` filename bytes).
    pub fn partial_path(&self) -> PathBuf {
        let mut p = self.final_path().into_os_string();
        p.push(".");
        p.push(PARTIAL_FILE_EXTENSION);
        PathBuf::from(p)
    }

    /// The target whose partial file `partial` is, `None` when `partial` is not a partial file of
    /// a safe name inside `dest_dir`.
    pub fn from_partial(dest_dir: &Path, partial: &Path) -> Option<Self> {
        let suffix = format!(".{PARTIAL_FILE_EXTENSION}");
        let filename = partial.file_name()?.to_str()?.strip_suffix(&suffix)?;
        if filename != sanitize_filename(filename) {
            return None;
        }
        let relative_path = partial
            .strip_prefix(dest_dir)
            .ok()?
            .with_file_name(filename);
        verify_relative_normal_only(&relative_path).ok()?;
        Some(Self {
            dest_dir: dest_dir.to_path_buf(),
            relative_path,
            filename: filename.to_owned(),
        })
    }

    /// The same target with a number in its name, as [`Self::collision_path`] gives it.
    #[must_use]
    pub fn numbered(&self, index: u32) -> Self {
        let filename = self.numbered_name(index);
        Self {
            dest_dir: self.dest_dir.clone(),
            relative_path: self.relative_path.with_file_name(&filename),
            filename,
        }
    }

    fn numbered_name(&self, index: u32) -> String {
        let number = format!(" ({})", index.clamp(1, 999));
        let (stem, ext) = split_sanitized_stem_ext(&self.filename);
        let ext = ext.map(|ext| format!(".{ext}")).unwrap_or_default();
        // The number must not make a long name longer than a name can be.
        let room = MAX_STEM_BYTES.min(MAX_FINAL_FILENAME_BYTES - ext.len()) - number.len();
        format!("{}{number}{ext}", clamp_utf8(stem, room))
    }

    /// Deterministic non-clobbering collision candidate (`stem (n).ext`) within
    /// the same parent directory (`1 <= n <= 999`).
    pub fn collision_path(&self, index: u32) -> PathBuf {
        self.dest_dir
            .join(self.relative_path.with_file_name(self.numbered_name(index)))
    }
}

/// Interpolated variables for Smart Router filename templates (`{domain}/{date}/{name}.{ext}`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemplateVars<'a> {
    pub domain: &'a str,
    pub date: &'a str,
    pub name: &'a str,
    pub ext: &'a str,
}

/// Resolves an untrusted raw filename (from URL path or `Content-Disposition`)
/// into a validated [`SafeDestPath`] strictly confined inside `dest_dir`.
pub fn resolve_safe_dest(dest_dir: &Path, raw_filename: &str) -> Result<SafeDestPath, CoreError> {
    if dest_dir.as_os_str().is_empty() {
        return Err(CoreError::InvalidPath(
            "destination directory cannot be empty".to_owned(),
        ));
    }

    let filename = sanitize_filename(raw_filename);
    let relative_path = PathBuf::from(&filename);
    verify_relative_normal_only(&relative_path)?;

    Ok(SafeDestPath {
        dest_dir: dest_dir.to_path_buf(),
        relative_path,
        filename,
    })
}

/// Renders a Smart Router template (`{domain}/{date}/{name}.{ext}`) safely:
/// 1. Sanitizes **every** interpolated variable individually BEFORE substitution
///    (eliminating `../`, `\`, `:`, BiDi, and NUL injection).
/// 2. Sanitizes every directory segment and the final filename.
/// 3. Verifies the rendered relative path contains strictly `Component::Normal`
///    segments confined inside `dest_dir`.
pub fn resolve_safe_template(
    dest_dir: &Path,
    template: &str,
    vars: &TemplateVars<'_>,
) -> Result<SafeDestPath, CoreError> {
    resolve_safe_template_with_category(dest_dir, template, vars, "General")
}

/// Like [`resolve_safe_template`], also expanding `{category}`, `{host}`, `{title}`, `{year}`,
/// `{month}`, and `{day}` tokens safely.
pub fn resolve_safe_template_with_category(
    dest_dir: &Path,
    template: &str,
    vars: &TemplateVars<'_>,
    category: &str,
) -> Result<SafeDestPath, CoreError> {
    if dest_dir.as_os_str().is_empty() {
        return Err(CoreError::InvalidPath(
            "destination directory cannot be empty".to_owned(),
        ));
    }

    let safe_domain = sanitize_token(vars.domain, "unknown-host");
    let safe_date = sanitize_token(vars.date, "undated");
    let safe_name = sanitize_token(vars.name, "download");
    let safe_ext = sanitize_ext_token(vars.ext);
    let safe_category = sanitize_token(category, "General");
    let tokens = Tokens {
        domain: &safe_domain,
        date: &safe_date,
        name: &safe_name,
        ext: &safe_ext,
        category: &safe_category,
    };

    let normalized_template = template.replace('\\', "/");
    let mut raw_segments: Vec<&str> = normalized_template
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    if raw_segments.is_empty() {
        raw_segments.push("{name}.{ext}");
    }

    let last_raw = raw_segments.pop().unwrap_or("{name}.{ext}");
    let mut rel = PathBuf::new();

    for dir_tpl in raw_segments {
        let rendered = tokens.render(dir_tpl);
        let dir_seg = sanitize_dir_segment(&rendered);
        if !dir_seg.is_empty() {
            rel.push(dir_seg);
        }
    }

    let rendered_file = tokens.render(last_raw);
    let filename = sanitize_filename(&rendered_file);
    rel.push(&filename);
    verify_relative_normal_only(&rel)?;

    Ok(SafeDestPath {
        dest_dir: dest_dir.to_path_buf(),
        relative_path: rel,
        filename,
    })
}

/// Sanitizes an arbitrary untrusted string into a safe cross-platform single
/// filename (`<= 242` UTF-8 bytes, safe under `str::floor_char_boundary`,
/// neutralized against reserved Windows device stems, BiDi overrides, ADS `:`,
/// traversal, and trailing dots/spaces).
pub fn sanitize_filename(raw: &str) -> String {
    // Take only the trailing basename across both POSIX `/` and Windows `\`.
    let basename = raw
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or("");

    let stripped = strip_dangerous_chars(basename);
    let trimmed = trim_edges(&stripped);

    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "download".to_owned();
    }

    let (raw_stem, raw_ext) = split_raw_stem_ext(trimmed);

    let ext = raw_ext.and_then(|e| {
        let clean_e = trim_edges(e);
        if clean_e.is_empty() {
            None
        } else {
            let clamped_e = clamp_utf8(clean_e, MAX_EXT_BYTES);
            let final_e = trim_edges(clamped_e);
            if final_e.is_empty() {
                None
            } else {
                Some(final_e.to_owned())
            }
        }
    });

    let mut stem = trim_edges(raw_stem).to_owned();
    if stem.is_empty() || stem == "." || stem == ".." {
        "download".clone_into(&mut stem);
    }

    // Neutralize Windows reserved device names (e.g. `CON`, `CON.txt`, `nul.tar.gz`)
    // even on Unix so portable folders remain cross-platform safe.
    if is_windows_reserved_stem(&stem) {
        stem.insert(0, '_');
    }

    let ext_total_bytes = ext.as_ref().map_or(0, |e| 1 + e.len());
    let stem_budget = MAX_STEM_BYTES.min(MAX_FINAL_FILENAME_BYTES.saturating_sub(ext_total_bytes));

    let clamped_stem = trim_edges(clamp_utf8(&stem, stem_budget));
    let mut final_stem = if clamped_stem.is_empty() || clamped_stem == "." || clamped_stem == ".." {
        "download".to_owned()
    } else {
        clamped_stem.to_owned()
    };

    if is_windows_reserved_stem(&final_stem) {
        final_stem.insert(0, '_');
        let re_clamped = trim_edges(clamp_utf8(&final_stem, stem_budget)).to_owned();
        final_stem = re_clamped;
    }

    match ext {
        Some(e) => format!("{final_stem}.{e}"),
        None => final_stem,
    }
}

/// What the `{...}` of a template stand for. Every value is sanitized already.
struct Tokens<'a> {
    domain: &'a str,
    date: &'a str,
    name: &'a str,
    /// Empty for a file without an extension.
    ext: &'a str,
    category: &'a str,
}

impl Tokens<'_> {
    fn value(&self, token: &str) -> Option<&str> {
        Some(match token {
            "domain" | "host" => self.domain,
            "date" => self.date,
            "year" => date_part(self.date, 0, "0000"),
            "month" => date_part(self.date, 1, "00"),
            "day" => date_part(self.date, 2, "00"),
            "name" | "title" => self.name,
            "ext" => self.ext,
            "category" => self.category,
            _ => return None,
        })
    }

    /// Goes through `template` once, so that a file that is called `{date}.zip` keeps its name.
    /// Unknown tokens stay as they are.
    fn render(&self, template: &str) -> String {
        let mut out = String::with_capacity(template.len());
        let mut rest = template;
        while let Some(start) = rest.find('{') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            let token = after.split_once('}');
            if let Some((value, tail)) = token.and_then(|(t, tail)| Some((self.value(t)?, tail))) {
                // Without an extension the dot before it goes as well.
                if value.is_empty() && out.ends_with('.') {
                    out.pop();
                }
                out.push_str(value);
                rest = tail;
            } else {
                out.push('{');
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }
}

/// One part of `2026-12-25`, or `unknown` (which has the right length) when it is no such date.
fn date_part<'a>(date: &'a str, index: usize, unknown: &'a str) -> &'a str {
    date.split('-')
        .nth(index)
        .filter(|part| part.len() == unknown.len() && part.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(unknown)
}

fn sanitize_token(raw: &str, fallback: &str) -> String {
    let cleaned: String = strip_dangerous_chars(raw)
        .chars()
        .filter(|&c| c != '/' && c != '\\')
        .collect();
    // Collapse `..` sequences inside interpolated variables so they can never
    // combine into traversal segments.
    let no_dotdot = cleaned.replace("..", "_");
    let trimmed = trim_edges(&no_dotdot);
    if trimmed.is_empty() || trimmed == "." {
        fallback.to_owned()
    } else {
        clamp_utf8(trimmed, 128).to_owned()
    }
}

fn sanitize_ext_token(raw: &str) -> String {
    let trimmed_dot = raw.trim().trim_start_matches('.');
    let cleaned: String = strip_dangerous_chars(trimmed_dot)
        .chars()
        .filter(|&c| c != '/' && c != '\\' && c != '.')
        .collect();
    let trimmed = trim_edges(&cleaned);
    clamp_utf8(trimmed, MAX_EXT_BYTES).to_owned()
}

fn sanitize_dir_segment(raw: &str) -> String {
    let cleaned: String = strip_dangerous_chars(raw)
        .chars()
        .filter(|&c| c != '/' && c != '\\')
        .collect();
    let no_dotdot = cleaned.replace("..", "_");
    let trimmed = trim_edges(&no_dotdot);
    if trimmed.is_empty() || trimmed == "." {
        return String::new();
    }
    let mut seg = clamp_utf8(trimmed, 128).to_owned();
    seg = trim_edges(&seg).to_owned();
    if seg.is_empty() {
        return String::new();
    }
    if is_windows_reserved_stem(&seg) {
        seg.insert(0, '_');
    }
    seg
}

fn strip_dangerous_chars(input: &str) -> String {
    input.chars().filter(|&c| !is_forbidden_char(c)).collect()
}

fn is_forbidden_char(c: char) -> bool {
    let cp = u32::from(c);
    // ASCII control characters (including NUL, CR, LF, DEL)
    if cp <= 0x1F || cp == 0x7F {
        return true;
    }
    // Unicode BiDi overrides, embeddings, isolates & marks (spoofing defense)
    if matches!(
        cp,
        0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069 | 0x061C
    ) {
        return true;
    }
    // Cross-platform filesystem / NTFS ADS forbidden characters
    matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

fn trim_edges(s: &str) -> &str {
    s.trim().trim_end_matches(['.', ' '])
}

fn clamp_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        s
    } else {
        // Uses `str::floor_char_boundary` (stabilized in Rust 1.91, MSRV 1.95)
        // so multi-byte CJK/Devanagari/emoji stems never panic.
        let end = s.floor_char_boundary(max_bytes);
        &s[..end]
    }
}

fn split_raw_stem_ext(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < name.len() => (&name[..idx], Some(&name[idx + 1..])),
        _ => (name, None),
    }
}

fn split_sanitized_stem_ext(name: &str) -> (&str, Option<&str>) {
    split_raw_stem_ext(name)
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    let primary = stem.split('.').next().unwrap_or(stem).trim();
    WINDOWS_RESERVED_STEMS
        .iter()
        .any(|reserved| primary.eq_ignore_ascii_case(reserved))
}

fn verify_relative_normal_only(rel: &Path) -> Result<(), CoreError> {
    let mut count = 0usize;
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => count += 1,
            _ => {
                return Err(CoreError::InvalidPath(format!(
                    "non-normal path component in `{}`",
                    rel.display()
                )));
            }
        }
    }
    if count == 0 {
        return Err(CoreError::InvalidPath(
            "sanitized relative path is empty".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn reserved_windows_device_names_are_prefixed() {
        let dir = Path::new("/downloads");
        for raw in [
            "CON",
            "con.txt",
            "NUL.tar.gz",
            "prn",
            "AUX",
            "COM1.log",
            "lpt9.exe",
        ] {
            let safe = resolve_safe_dest(dir, raw).expect("resolve reserved");
            assert!(
                safe.filename().starts_with('_'),
                "expected `_` prefix for `{raw}`, got `{}`",
                safe.filename()
            );
        }
    }

    #[test]
    fn bidi_ads_colons_and_path_traversal_are_neutralized() {
        let dir = Path::new("/downloads");

        let bidi = resolve_safe_dest(dir, "invoice\u{202E}fdp.exe").expect("bidi");
        assert!(!bidi.filename().contains('\u{202E}'));

        let ads = resolve_safe_dest(dir, "report.pdf:Zone.Identifier:$DATA").expect("ads");
        assert!(!ads.filename().contains(':'));

        let trav = resolve_safe_dest(dir, "../../etc/passwd").expect("traversal");
        assert_eq!(trav.filename(), "passwd");
        assert_eq!(trav.relative_path(), Path::new("passwd"));

        let win_trav = resolve_safe_dest(dir, r"C:\Windows\System32\evil.dll").expect("win trav");
        assert_eq!(win_trav.filename(), "evil.dll");
    }

    #[test]
    fn multibyte_utf8_clamping_never_panics_and_stays_under_255_bytes() {
        let dir = Path::new("/downloads");
        for unit in ["漢", "नम", "🚀"] {
            let huge = format!("{}.tar.gz", unit.repeat(120));
            let safe = resolve_safe_dest(dir, &huge).expect("multibyte clamp");
            assert!(safe.filename().len() <= MAX_FINAL_FILENAME_BYTES);

            let partial_name = safe
                .partial_path()
                .file_name()
                .expect("partial filename")
                .to_string_lossy()
                .into_owned();
            assert!(partial_name.len() <= MAX_FS_FILENAME_BYTES);

            let collision_name = safe
                .collision_path(999)
                .file_name()
                .expect("collision filename")
                .to_string_lossy()
                .into_owned();
            assert!(collision_name.len() <= MAX_FS_FILENAME_BYTES);
        }
    }

    #[test]
    fn smart_router_template_neutralizes_per_variable_injection() {
        let dir = Path::new("/downloads");
        let vars = TemplateVars {
            domain: "../../evil.com",
            date: "2026-12-19\\..\\..\\pwn",
            name: "..\\..\\CON\0bad",
            ext: "exe:evil",
        };
        let safe = resolve_safe_template(dir, "{domain}/{date}/{name}.{ext}", &vars)
            .expect("safe template");

        for comp in safe.relative_path().components() {
            assert!(matches!(comp, Component::Normal(_)));
        }
        let rel_str = safe.relative_path().to_string_lossy();
        assert!(!rel_str.contains(".."));
        assert!(!rel_str.contains(':'));
        assert!(!rel_str.contains('\0'));
    }

    #[test]
    fn a_template_knows_the_category_and_the_parts_of_the_date() {
        let render = |template: &str, name: &str, ext: &str, category: &str| {
            let vars = TemplateVars {
                domain: "example.com",
                date: "2026-12-25",
                name,
                ext,
            };
            let dest = Path::new("/downloads");
            let safe = resolve_safe_template_with_category(dest, template, &vars, category)
                .expect("template resolves");
            safe.relative_path().to_string_lossy().replace('\\', "/")
        };
        assert_eq!(
            render(
                "{category}/{year}/{month}-{day}/{host} {title}.{ext}",
                "a",
                "zip",
                "Video"
            ),
            "Video/2026/12-25/example.com a.zip"
        );
        // The name of a file is not a template.
        assert_eq!(
            render("{name}.{ext}", "{date} {category} {ext}", "zip", "Video"),
            "{date} {category} {ext}.zip"
        );
        assert_eq!(render("{name}.{ext}", "README", "", "Video"), "README");
        assert_eq!(render("{{name}} {x}.{ext}", "a", "zip", ""), "{a} {x}.zip");
        // A category cannot lead out of the folder.
        assert_eq!(
            render("{category}/{name}.{ext}", "a", "zip", "../../etc"),
            "__etc/a.zip"
        );
    }

    #[test]
    fn a_date_that_is_none_has_unknown_parts() {
        assert_eq!(date_part("2026-12-25", 1, "00"), "12");
        for date in ["undated", "", "2026", "2026-1-2"] {
            assert_eq!(date_part(date, 1, "00"), "00", "{date}");
        }
        assert_eq!(date_part("undated", 0, "0000"), "0000");
    }

    proptest! {
        #[test]
        fn arbitrary_unicode_filenames_never_panic_or_escape_dest_dir(raw in ".*") {
            let dir = Path::new("/safe-root");
            let safe = resolve_safe_dest(dir, &raw).expect("always resolves safely");
            prop_assert!(safe.filename().len() <= MAX_FINAL_FILENAME_BYTES);
            prop_assert!(!safe.filename().is_empty());
            prop_assert!(!safe.filename().contains(':'));
            prop_assert!(!safe.filename().contains('/'));
            prop_assert!(!safe.filename().contains('\\'));
            prop_assert!(!safe.filename().contains('\0'));
            prop_assert!(!safe.filename().ends_with('.'));
            prop_assert!(!safe.filename().ends_with(' '));
            for comp in safe.relative_path().components() {
                prop_assert!(matches!(comp, Component::Normal(_)));
            }
            let partial_len = safe.partial_path().file_name().expect("fname").to_string_lossy().len();
            prop_assert!(partial_len <= MAX_FS_FILENAME_BYTES);
        }

        #[test]
        fn arbitrary_template_vars_stay_confined_normal_only(
            domain in ".*",
            date in ".*",
            name in ".*",
            ext in ".*",
        ) {
            let dir = Path::new("/safe-root");
            let vars = TemplateVars {
                domain: &domain,
                date: &date,
                name: &name,
                ext: &ext,
            };
            let safe = resolve_safe_template(dir, "{domain}/{date}/{name}.{ext}", &vars)
                .expect("template resolves");
            for comp in safe.relative_path().components() {
                prop_assert!(matches!(comp, Component::Normal(_)));
            }
            prop_assert!(safe.filename().len() <= MAX_FINAL_FILENAME_BYTES);
        }
    }

    #[test]
    fn a_partial_file_gives_its_target_back() {
        let dir = Path::new("downloads");
        for (name, second) in [
            ("setup.exe", "setup (2).exe"),
            ("README", "README (2)"),
            (&format!("{}.bin", "ü".repeat(200)), ""),
        ] {
            let target = resolve_safe_dest(dir, name).expect("target");
            let numbered = target.numbered(2);
            assert_eq!(numbered.final_path(), target.collision_path(2));
            if !second.is_empty() {
                assert_eq!(numbered.filename(), second);
            }
            for t in [target, numbered] {
                let back = SafeDestPath::from_partial(dir, &t.partial_path()).expect("back");
                assert_eq!(back.final_path(), t.final_path());
                assert_eq!(back.filename(), t.filename());
            }
        }
        for foreign in [
            "elsewhere/a.bin.ddpart",
            "downloads/a.bin",
            "downloads/CON.ddpart",
        ] {
            assert!(
                SafeDestPath::from_partial(dir, Path::new(foreign)).is_none(),
                "{foreign}"
            );
        }
    }
}
