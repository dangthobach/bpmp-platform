use std::fs;
use std::path::PathBuf;

use bpmn_compiler::{BpmnCompiler, CompilerLimits, SourceDocument};
use bpmp_domain_core::CompilationProfile;

#[test]
fn compiles_all_golden_bpmn_fixtures() {
    let golden_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("tests")
        .join("golden");

    if !golden_dir.exists() {
        return;
    }

    let compiler = BpmnCompiler::with_profile(
        CompilerLimits::new(512 * 1024, 128).expect("valid limits"),
        CompilationProfile::Standard,
    );

    let mut checked = 0usize;
    for entry in fs::read_dir(&golden_dir).expect("read tests/golden") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|s| s.to_str()) != Some("bpmn") {
            continue;
        }
        let bytes = fs::read(&path).expect("read golden bpmn");
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("golden.bpmn");
        let result = compiler.compile(
            SourceDocument {
                name,
                bytes: &bytes,
            },
            "tenant-golden",
            "1",
        );
        assert!(
            result.is_ok(),
            "golden fixture {name} failed to compile: {:?}",
            result.err()
        );
        checked += 1;
    }

    assert!(
        checked > 0 || fs::read_dir(&golden_dir).unwrap().count() > 0,
        "expected golden directory to be readable"
    );
}
