#![no_main]

use std::path::{Component, Path};

use arbitrary::Arbitrary;
use dm_core::sanitize::{TemplateVars, resolve_safe_dest, resolve_safe_template};
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct Input {
    raw_filename: String,
    template: String,
    domain: String,
    date: String,
    name: String,
    ext: String,
}

fuzz_target!(|input: Input| {
    let base = Path::new("/safe/downloads");

    if let Ok(safe) = resolve_safe_dest(base, &input.raw_filename) {
        let final_p = safe.final_path();
        assert!(final_p.starts_with(base));
        if let Ok(rel) = final_p.strip_prefix(base) {
            for comp in rel.components() {
                assert!(matches!(comp, Component::Normal(_)));
            }
        }
        if let Some(name) = final_p.file_name().and_then(|n| n.to_str()) {
            assert!(name.len() <= 255);
            assert!(!name.contains(':'));
            assert!(!name.contains('\0'));
            assert!(!name.contains('\u{202E}'));
        }
    }

    let vars = TemplateVars {
        domain: &input.domain,
        date: &input.date,
        name: &input.name,
        ext: &input.ext,
    };
    if let Ok(safe) = resolve_safe_template(base, &input.template, &vars) {
        let final_p = safe.final_path();
        assert!(final_p.starts_with(base));
        if let Ok(rel) = final_p.strip_prefix(base) {
            for comp in rel.components() {
                assert!(matches!(comp, Component::Normal(_)));
            }
        }
    }
});
