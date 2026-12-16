//! Task 4.3: the validator against the real example modules.
//!
//! Needs the artifacts from `harness/build.sh` (trampolined modules in
//! `../out/lifted/<example>/merged.wasm`) and the raw example and provider wasm built
//! by `cargo build --release --target wasm32-unknown-unknown` in
//! `../../shopify-function-wasm-api`. The tests fail with a clear message if
//! those are missing, instead of silently passing.

use std::path::PathBuf;

use admit::{admit, Limits, Provider};

const EXAMPLES: [&str; 6] = [
    "echo",
    "cart-checkout-validation-wasm-api",
    "log",
    "log-len",
    "log-past-capacity",
    "panic",
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(path: PathBuf) -> Vec<u8> {
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!("{}: {e}\nRun lift-experiment/harness/build.sh first.", path.display())
    })
}

fn provider_bytes() -> Vec<u8> {
    read(root().join(
        "../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/shopify_function_provider.wasm",
    ))
}

#[test]
fn accepts_every_trampolined_example() {
    let provider = Provider::from_wasm(&provider_bytes()).unwrap();
    for ex in EXAMPLES {
        let bytes = read(root().join(format!("out/lifted/{ex}/merged.wasm")));
        if let Err(v) = admit(&bytes, &provider, &Limits::default()) {
            panic!("{ex} was rejected: {v:#?}");
        }
    }
}

#[test]
fn rejects_the_untrampolined_examples() {
    // Before trampolining, the imports have no leading underscore and are not
    // what the provider exports.
    let provider = Provider::from_wasm(&provider_bytes()).unwrap();
    for ex in EXAMPLES {
        let bytes = read(root().join(format!(
            "../shopify-function-wasm-api/target/wasm32-unknown-unknown/release/examples/{ex}.wasm"
        )));
        let err = admit(&bytes, &provider, &Limits::default())
            .expect_err(&format!("{ex} untrampolined should be rejected"));
        assert!(
            err.iter().any(|v| v.rule == admit::Rule::ImportNotProvided)
                || err.iter().any(|v| v.rule == admit::Rule::Validation),
            "{ex}: {err:?}"
        );
    }
}

#[test]
fn rejects_the_provider_itself_as_a_function_module() {
    let bytes = provider_bytes();
    let provider = Provider::from_wasm(&bytes).unwrap();
    let err = admit(&bytes, &provider, &Limits::default()).unwrap_err();
    assert!(err.iter().any(|v| v.rule == admit::Rule::ExportNotAllowed), "{err:?}");
}

#[test]
fn the_provider_reference_lists_the_functions_the_guests_import() {
    let provider = Provider::from_wasm(&provider_bytes()).unwrap();
    let names: Vec<&str> = provider.function_names().collect();
    for want in ["_shopify_function_alloc", "_shopify_function_input_get", "_shopify_function_output_new_utf8_str"] {
        assert!(names.contains(&want), "provider reference is missing {want}: {names:?}");
    }
}
