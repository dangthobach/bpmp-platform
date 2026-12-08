use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let moddle_path = manifest_dir
        .join("..")
        .join("..")
        .join("..")
        .join("contracts")
        .join("bpmn")
        .join("bpmp-moddle.json");

    println!("cargo:rerun-if-changed={}", moddle_path.display());

    let raw = fs::read_to_string(&moddle_path).expect("read contracts/bpmn/bpmp-moddle.json");
    assert!(
        raw.contains("urn:bpmp:bpmn:v1"),
        "contracts/bpmn/bpmp-moddle.json must declare canonical uri urn:bpmp:bpmn:v1"
    );

    let mut type_names = Vec::new();
    let mut in_types = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("\"types\"") {
            in_types = true;
            continue;
        }
        if in_types && trimmed.starts_with("\"name\":") && !trimmed.contains("isAttr") {
            if let Some(rest) = trimmed.strip_prefix("\"name\":") {
                let name = rest.trim().trim_end_matches(',').trim().trim_matches('"');
                if name.chars().next().is_some_and(char::is_uppercase)
                    && !type_names.iter().any(|existing: &String| existing == name)
                {
                    type_names.push(name.to_owned());
                }
            }
        }
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let mut generated = String::new();
    generated.push_str("pub const BPMP_MODDLE_URI: &str = \"urn:bpmp:bpmn:v1\";\n");
    generated.push_str("pub const BPMP_MODDLE_TYPES: &[&str] = &[\n");
    for name in &type_names {
        generated.push_str(&format!("    \"{name}\",\n"));
    }
    generated.push_str("];\n");

    fs::write(out_dir.join("bpmp_moddle_types.rs"), generated)
        .expect("write generated bpmp_moddle_types.rs");
}
