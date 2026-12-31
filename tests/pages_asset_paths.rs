//! Static guard for the GitHub Pages project-subpath asset layout.

const INDEX_HTML: &str = include_str!("../index.html");
const TRUNK_CONFIG: &str = include_str!("../Trunk.toml");
const CARGO_MANIFEST: &str = include_str!("../Cargo.toml");
const PUBLIC_URL: &str = "/GuzGan/";

const WORKER_ASSETS: &[&str] = &["engine/worker-bootstrap.js", "engine/engine-worker.js"];
const RODENT_ASSETS: &[&str] = &["rodent.js", "rodent.wasm", "rodent.data"];
const LEGAL_ASSETS: &[&str] = &["LICENSE"];
const FONT_LICENSE_SOURCE: &str = "assets/fonts/LICENSE-DejaVu.txt";
const PAGES_WORKFLOW: &str = include_str!("../.github/workflows/pages.yml");

fn has_copy_file_asset(path: &str) -> bool {
    copy_file_declaration(path).is_some()
}

fn copy_file_declaration(path: &str) -> Option<&str> {
    INDEX_HTML.lines().find(|line| {
        line.contains("data-trunk")
            && line.contains("rel=\"copy-file\"")
            && line.contains(&format!("href=\"{path}\""))
    })
}

fn browser_url(base: &str, relative_path: &str) -> String {
    format!("{base}{relative_path}")
}

fn css_declaration_block(selector: &str) -> &'static str {
    let start = INDEX_HTML
        .find(selector)
        .unwrap_or_else(|| panic!("missing CSS selector {selector}"));
    let rest = &INDEX_HTML[start..];
    let open = rest.find('{').expect("selector has a declaration block");
    let close = rest[open..]
        .find('}')
        .expect("declaration block must be closed");
    &rest[open..=open + close]
}

#[test]
fn page_suppresses_browser_touch_gestures_on_the_canvas() {
    // Match the selector without line breaks so CRLF checkouts behave the same.
    let page_root = css_declaration_block("html,");
    assert!(
        page_root.contains("overscroll-behavior: none;"),
        "the page root must not chain swipe/overscroll gestures at the display edge"
    );
    assert!(
        page_root.contains("touch-action: none;"),
        "the page root must not interpret drags as browser pan/zoom gestures"
    );

    let canvas = css_declaration_block("#guzgan-canvas");
    assert!(
        canvas.contains("touch-action: none;"),
        "the canvas must handle touch drags exclusively so edge drags never leave the app"
    );

    for block in [page_root, canvas] {
        assert!(
            block.contains("user-select: none;")
                && block.contains("-webkit-user-select: none;")
                && block.contains("-webkit-touch-callout: none;"),
            "touch drags near the display edge must not trigger text selection or the touch callout"
        );
    }
}

#[test]
fn page_background_is_black_to_match_the_canvas() {
    assert!(
        INDEX_HTML.contains("<meta name=\"theme-color\" content=\"#000\" />"),
        "the browser chrome theme color must match the black canvas"
    );
    assert!(
        INDEX_HTML.contains("background: #000;"),
        "the page canvas background must be black"
    );
    assert!(
        !INDEX_HTML.contains("#181818"),
        "the old gray page background must not remain"
    );
}

#[test]
fn trunk_and_html_use_the_repository_pages_base() {
    assert!(
        TRUNK_CONFIG.contains("public_url = \"/GuzGan/\""),
        "Trunk must publish assets below the GuzGan project path"
    );
    assert!(
        INDEX_HTML.contains("<base data-trunk-public-url />"),
        "the generated document base must carry Trunk's public URL"
    );
    assert!(
        INDEX_HTML.contains("rel=\"rust\" data-target-name=\"guzgan_web\""),
        "Trunk must select the uniquely named WebRunner library target"
    );
}

#[test]
fn fork_worker_and_rodent_assets_resolve_under_the_project_path() {
    let fork_asset_layout = WORKER_ASSETS.iter().chain(RODENT_ASSETS.iter());

    for path in fork_asset_layout {
        assert!(
            has_copy_file_asset(path),
            "Trunk copy-file declaration is missing for {path}"
        );
        let url = browser_url(PUBLIC_URL, path);
        assert!(
            url.starts_with(PUBLIC_URL),
            "{path} resolved outside the GitHub Pages project path: {url}"
        );
    }

    for path in WORKER_ASSETS {
        let declaration =
            copy_file_declaration(path).expect("Worker copy-file declaration exists");
        assert!(
            declaration.contains("data-target-path=\"engine\""),
            "{path} must be copied to dist/engine/"
        );
    }

    for path in RODENT_ASSETS {
        let declaration =
            copy_file_declaration(path).expect("Rodent copy-file declaration exists");
        assert!(
            !declaration.contains("data-target-path="),
            "{path} must remain at the Pages output root"
        );
    }

    for path in LEGAL_ASSETS {
        assert!(
            has_copy_file_asset(path),
            "Trunk copy-file declaration is missing for legal asset {path}"
        );
        assert!(
            browser_url(PUBLIC_URL, path).starts_with(PUBLIC_URL),
            "legal asset escaped the GitHub Pages project path: {path}"
        );
    }

    assert!(
        INDEX_HTML.contains("href=\"LICENSE.txt\""),
        "the published page must link to the deployed license text"
    );
    assert!(
        PAGES_WORKFLOW.contains("mv dist/LICENSE dist/LICENSE.txt"),
        "the Pages deployment must publish LICENSE as LICENSE.txt for in-browser viewing"
    );
    assert!(
        INDEX_HTML.contains("href=\"3rd%20Party%20License.txt\""),
        "the published page must link to the deployed third-party license text"
    );
    assert!(
        PAGES_WORKFLOW.contains("rodent-iv/LICENSE")
            && PAGES_WORKFLOW.contains("dist/3rd Party License.txt"),
        "the Pages deployment must copy the fork license as 3rd Party License.txt"
    );

    let font_license =
        copy_file_declaration(FONT_LICENSE_SOURCE).expect("font license copy-file declaration");
    assert!(
        !font_license.contains("data-target-path="),
        "the DejaVu notice should be copied to the Pages output root"
    );
    assert_eq!(
        browser_url(PUBLIC_URL, "LICENSE-DejaVu.txt"),
        "/GuzGan/LICENSE-DejaVu.txt"
    );
    assert!(
        INDEX_HTML.contains("href=\"LICENSE-DejaVu.txt\""),
        "the published page must link to the embedded font license notice"
    );

    assert_eq!(
        browser_url(PUBLIC_URL, WORKER_ASSETS[0]),
        "/GuzGan/engine/worker-bootstrap.js"
    );
    assert_eq!(
        browser_url(PUBLIC_URL, WORKER_ASSETS[1]),
        "/GuzGan/engine/engine-worker.js"
    );
    assert_eq!(browser_url(PUBLIC_URL, RODENT_ASSETS[0]), "/GuzGan/rodent.js");
    assert_eq!(browser_url(PUBLIC_URL, RODENT_ASSETS[1]), "/GuzGan/rodent.wasm");
    assert_eq!(browser_url(PUBLIC_URL, RODENT_ASSETS[2]), "/GuzGan/rodent.data");
}

#[test]
fn rust_asset_selects_the_unique_web_runner_library_target() {
    // Windows checkouts may use CRLF; normalize before matching multi-line snippets.
    let manifest = CARGO_MANIFEST.replace("\r\n", "\n");
    assert!(
        manifest.contains("[lib]\nname = \"guzgan_web\""),
        "the WebRunner library target must have a unique name"
    );
    assert!(
        INDEX_HTML.contains(
            "rel=\"rust\" data-target-name=\"guzgan_web\" data-bindgen-target=\"web\""
        ),
        "Trunk must select the WebRunner library target explicitly"
    );
}
