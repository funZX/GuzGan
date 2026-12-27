//! Regression guards for target-specific browser and native capabilities.

const CARGO_MANIFEST: &str = include_str!("../Cargo.toml");
const SOUND_SOURCE: &str = include_str!("../src/sound.rs");

#[derive(serde::Deserialize)]
struct Manifest {
    target: std::collections::BTreeMap<String, Target>,
}

#[derive(serde::Deserialize)]
struct Target {
    dependencies: std::collections::BTreeMap<String, Dependency>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Dependency {
    Version(String),
    Detailed(DetailedDependency),
}

#[derive(serde::Deserialize)]
struct DetailedDependency {
    #[serde(default)]
    features: Vec<String>,
}

#[test]
fn cpal_is_declared_for_native_targets_but_not_wasm() {
    let manifest: Manifest =
        toml::from_str(CARGO_MANIFEST).expect("Cargo.toml parses into target dependencies");
    let native_dependencies = &manifest
        .target
        .get(r#"cfg(not(target_arch = "wasm32"))"#)
        .expect("native target dependencies are declared")
        .dependencies;
    let wasm_dependencies = &manifest
        .target
        .get(r#"cfg(target_arch = "wasm32")"#)
        .expect("wasm target dependencies are declared")
        .dependencies;

    assert!(
        native_dependencies.get("cpal").is_some(),
        "native builds retain the CPAL audio backend"
    );
    assert!(
        wasm_dependencies.get("cpal").is_none(),
        "wasm builds must not pull in the native CPAL backend"
    );
    let web_sys_features = match wasm_dependencies
        .get("web-sys")
        .expect("wasm web-sys features are declared")
    {
        Dependency::Detailed(dependency) => &dependency.features,
        Dependency::Version(version) => panic!("web-sys needs feature details, got {version}"),
    };
    assert!(
        web_sys_features.iter().any(|feature| feature == "AudioContext"),
        "the browser target retains the Web Audio API"
    );
}

#[test]
fn sound_backends_are_gated_to_their_target() {
    // Windows checkouts may use CRLF; normalize before matching multi-line snippets.
    let sound_source = SOUND_SOURCE.replace("\r\n", "\n");
    assert!(
        sound_source.contains("#[cfg(not(target_arch = \"wasm32\"))]\nuse cpal::traits"),
        "CPAL imports must remain native-only"
    );
    assert!(
        sound_source.contains("#[cfg(target_arch = \"wasm32\")]\nmod browser"),
        "the browser sound backend must remain wasm-only"
    );
    assert!(
        sound_source.contains("#[cfg(target_arch = \"wasm32\")]\npub use browser::SoundPlayer"),
        "wasm must expose the browser Web Audio player"
    );
}
