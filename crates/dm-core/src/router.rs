use std::path::{Path, PathBuf};

use dm_protocol::v1::{PriorityMode, RoutingRuleSpec};
use regex::{Regex, RegexBuilder};
use url::Url;

use crate::error::CoreError;
use crate::sanitize::{
    SafeDestPath, TemplateVars, resolve_safe_dest, resolve_safe_template_with_category,
};
use crate::traits::{RouteDecision, RouteInput, SmartRouter};

/// Maximum compiled regex NFA/DFA size bound (`1 MiB`) to prevent resource abuse.
const MAX_REGEX_SIZE_BYTES: usize = 1_048_576;
/// Maximum allowed raw URL regex pattern length (`512` bytes).
pub const MAX_REGEX_PATTERN_BYTES: usize = 512;

#[derive(Debug, Clone)]
struct CompiledRule {
    spec: RoutingRuleSpec,
    url_regex: Option<Regex>,
}

/// Ordered rule-based Smart Router matching `domain + MIME + ext + regex + size`
/// and safely rendering filename templates through [`resolve_safe_template`].
#[derive(Debug, Clone)]
pub struct RuleRouter {
    default_dest_dir: PathBuf,
    default_category: String,
    rules: Vec<CompiledRule>,
}

impl RuleRouter {
    /// Builds a [`RuleRouter`] by validating regex patterns and sorting rules
    /// by ascending `priority` (lower number = evaluated first).
    pub fn new(
        default_dest_dir: PathBuf,
        default_category: impl Into<String>,
        mut specs: Vec<RoutingRuleSpec>,
    ) -> Result<Self, CoreError> {
        specs.sort_by_key(|r| r.priority);

        let mut rules = Vec::with_capacity(specs.len());
        for spec in specs {
            if !spec.enabled {
                continue;
            }
            let url_regex = match &spec.match_url_regex {
                Some(pattern) if !pattern.is_empty() => {
                    if pattern.len() > MAX_REGEX_PATTERN_BYTES {
                        return Err(CoreError::InvalidRule {
                            name: spec.name.clone(),
                            reason: format!(
                                "URL regex exceeds maximum length of {MAX_REGEX_PATTERN_BYTES} bytes"
                            ),
                        });
                    }
                    let compiled = RegexBuilder::new(pattern)
                        .size_limit(MAX_REGEX_SIZE_BYTES)
                        .build()
                        .map_err(|e| CoreError::InvalidRule {
                            name: spec.name.clone(),
                            reason: e.to_string(),
                        })?;
                    Some(compiled)
                }
                _ => None,
            };
            rules.push(CompiledRule { spec, url_regex });
        }

        Ok(Self {
            default_dest_dir,
            default_category: default_category.into(),
            rules,
        })
    }

    fn rule_matches(rule: &CompiledRule, input: &RouteInput<'_>, domain: &str, ext: &str) -> bool {
        let s = &rule.spec;

        if let Some(ref glob) = s.match_domain_glob
            && !glob_match_ascii_ci(glob, domain)
        {
            return false;
        }
        if let Some(ref glob) = s.match_mime_glob {
            let mime = input.content_type.unwrap_or("");
            if !glob_match_ascii_ci(glob, mime) {
                return false;
            }
        }
        if let Some(ref glob) = s.match_ext_glob
            && !glob_match_ascii_ci(glob, ext)
        {
            return false;
        }
        if let Some(ref re) = rule.url_regex
            && !re.is_match(input.url)
        {
            return false;
        }
        if let Some(min_sz) = s.min_size_bytes
            && input.total_bytes.is_none_or(|sz| sz < min_sz)
        {
            return false;
        }
        if let Some(max_sz) = s.max_size_bytes
            && input.total_bytes.is_none_or(|sz| sz > max_sz)
        {
            return false;
        }
        true
    }
}

impl SmartRouter for RuleRouter {
    fn route(&self, input: &RouteInput<'_>) -> Result<RouteDecision, CoreError> {
        let domain = Url::parse(input.url)
            .ok()
            .and_then(|u| u.host_str().map(ToOwned::to_owned))
            .unwrap_or_else(|| "unknown-host".to_owned());

        let (name_stem, ext) = extract_name_and_ext(input.raw_filename);

        if let Some(dest_override) = input.explicit_dest_dir {
            let dest = resolve_safe_dest(dest_override, input.raw_filename)?;
            return Ok(RouteDecision {
                dest,
                category: self.default_category.clone(),
                priority_mode: input
                    .requested_priority
                    .unwrap_or(PriorityMode::NormalSegmented),
                matched_rule_id: None,
            });
        }

        for rule in &self.rules {
            if Self::rule_matches(rule, input, &domain, &ext) {
                let target_dir = Path::new(&rule.spec.target_dir);
                let vars = TemplateVars {
                    domain: &domain,
                    date: input.date_iso,
                    name: &name_stem,
                    ext: &ext,
                };
                let dest: SafeDestPath = resolve_safe_template_with_category(
                    target_dir,
                    &rule.spec.filename_template,
                    &vars,
                    &rule.spec.category,
                )?;
                return Ok(RouteDecision {
                    dest,
                    category: rule.spec.category.clone(),
                    priority_mode: input.requested_priority.unwrap_or(rule.spec.priority_mode),
                    matched_rule_id: rule.spec.id.clone(),
                });
            }
        }

        let dest = resolve_safe_dest(&self.default_dest_dir, input.raw_filename)?;
        Ok(RouteDecision {
            dest,
            category: self.default_category.clone(),
            priority_mode: input
                .requested_priority
                .unwrap_or(PriorityMode::NormalSegmented),
            matched_rule_id: None,
        })
    }
}

fn extract_name_and_ext(raw_filename: &str) -> (String, String) {
    let base = raw_filename
        .split(['/', '\\'])
        .rfind(|s| !s.is_empty())
        .unwrap_or("download");
    match base.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < base.len() => {
            (base[..idx].to_owned(), base[idx + 1..].to_owned())
        }
        _ => (base.to_owned(), String::new()),
    }
}

/// Linear-time case-insensitive glob matcher supporting `*` and `?` (no
/// exponential backtracking).
pub fn glob_match_ascii_ci(pattern: &str, text: &str) -> bool {
    let p: Vec<u8> = pattern.bytes().map(|b| b.to_ascii_lowercase()).collect();
    let t: Vec<u8> = text.bytes().map(|b| b.to_ascii_lowercase()).collect();

    let (mut pat_idx, mut txt_idx) = (0usize, 0usize);
    let mut star_pat: Option<usize> = None;
    let mut backtrack_txt: usize = 0;

    while txt_idx < t.len() {
        if pat_idx < p.len() && (p[pat_idx] == b'?' || p[pat_idx] == t[txt_idx]) {
            pat_idx += 1;
            txt_idx += 1;
        } else if pat_idx < p.len() && p[pat_idx] == b'*' {
            star_pat = Some(pat_idx);
            pat_idx += 1;
            backtrack_txt = txt_idx;
        } else if let Some(sp) = star_pat {
            pat_idx = sp + 1;
            backtrack_txt += 1;
            txt_idx = backtrack_txt;
        } else {
            return false;
        }
    }

    while pat_idx < p.len() && p[pat_idx] == b'*' {
        pat_idx += 1;
    }
    pat_idx == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_matches_ordered_rules_and_renders_safe_template() {
        let rules = vec![
            RoutingRuleSpec {
                id: Some("r-iso".to_owned()),
                priority: 10,
                enabled: true,
                name: "Linux ISOs".to_owned(),
                match_domain_glob: Some("*.ubuntu.com".to_owned()),
                match_mime_glob: None,
                match_ext_glob: Some("iso".to_owned()),
                match_url_regex: None,
                min_size_bytes: Some(100_000_000),
                max_size_bytes: None,
                target_dir: "/data/isos".to_owned(),
                filename_template: "{domain}/{date}/{name}.{ext}".to_owned(),
                category: "ISOs".to_owned(),
                priority_mode: PriorityMode::NormalSegmented,
            },
            RoutingRuleSpec {
                id: Some("r-vid".to_owned()),
                priority: 20,
                enabled: true,
                name: "Videos".to_owned(),
                match_domain_glob: None,
                match_mime_glob: Some("video/*".to_owned()),
                match_ext_glob: None,
                match_url_regex: None,
                min_size_bytes: None,
                max_size_bytes: None,
                target_dir: "/data/videos".to_owned(),
                filename_template: "{name}.{ext}".to_owned(),
                category: "Video".to_owned(),
                priority_mode: PriorityMode::HeadTailPreview,
            },
        ];

        let router = RuleRouter::new(PathBuf::from("/data/default"), "General", rules)
            .expect("build router");

        let iso_decision = router
            .route(&RouteInput {
                url: "https://releases.ubuntu.com/24.04/ubuntu-24.04.iso",
                raw_filename: "ubuntu-24.04.iso",
                content_type: Some("application/octet-stream"),
                total_bytes: Some(5_000_000_000),
                date_iso: "2026-12-19",
                explicit_dest_dir: None,
                requested_priority: None,
            })
            .expect("route iso");
        assert_eq!(iso_decision.category, "ISOs");
        assert_eq!(iso_decision.matched_rule_id.as_deref(), Some("r-iso"));
        assert_eq!(
            iso_decision.dest.relative_path(),
            Path::new("releases.ubuntu.com/2026-12-19/ubuntu-24.04.iso")
        );

        let vid_decision = router
            .route(&RouteInput {
                url: "https://cdn.example.org/clip.mp4",
                raw_filename: "clip.mp4",
                content_type: Some("video/mp4"),
                total_bytes: Some(25_000_000),
                date_iso: "2026-12-19",
                explicit_dest_dir: None,
                requested_priority: None,
            })
            .expect("route video");
        assert_eq!(vid_decision.category, "Video");
        assert_eq!(vid_decision.priority_mode, PriorityMode::HeadTailPreview);
    }

    #[test]
    fn glob_matcher_is_case_insensitive_and_linear_on_adversarial_stars() {
        assert!(glob_match_ascii_ci("*.Example.COM", "cdn.example.com"));
        assert!(glob_match_ascii_ci("video/*", "VIDEO/mp4"));
        assert!(!glob_match_ascii_ci("a*a*a*a*a*a*b", &"a".repeat(200)));
    }
}
