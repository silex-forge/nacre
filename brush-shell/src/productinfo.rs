//! Information about this shell project.

/// The formal name of this product.
pub const PRODUCT_NAME: &str = "brush";

const PRODUCT_HOMEPAGE: &str = env!("CARGO_PKG_HOMEPAGE");
const PRODUCT_REPO: &str = env!("CARGO_PKG_REPOSITORY");

/// The URI to display as the product's homepage.
#[allow(clippy::const_is_empty)]
pub const PRODUCT_DISPLAY_URI: &str = if !PRODUCT_HOMEPAGE.is_empty() {
    PRODUCT_HOMEPAGE
} else {
    PRODUCT_REPO
};

/// Marks builds that aren't from a release (e.g. "+canary" for builds of `main`). Set through the
/// `BRUSH_VERSION_SUFFIX` environment variable at build time; empty for releases.
const PRODUCT_VERSION_SUFFIX: &str = match option_env!("BRUSH_VERSION_SUFFIX") {
    Some(suffix) => suffix,
    None => "",
};

/// The version of the product, in string form, as shown to users. Scripts see the unsuffixed
/// version through `BRUSH_VERSION`.
pub const PRODUCT_VERSION: &str =
    const_format::concatcp!(env!("CARGO_PKG_VERSION"), PRODUCT_VERSION_SUFFIX);

/// Info regarding the specific version of sources used to build this product.
pub const PRODUCT_GIT_VERSION: &str = git_version::git_version!(
    prefix = "git:",
    cargo_prefix = "cargo:",
    fallback = "unknown:",
    args = ["--always", "--dirty=-modified", "--match", ""]
);

/// A shell built on brush that goes by a name and a version of its own.
#[derive(Clone, Copy, Debug)]
pub struct Product {
    /// The name the shell shows (`--version`, `--help`, its default prompt).
    pub name: &'static str,
    /// Its version.
    pub version: &'static str,
    /// Where to find it.
    pub uri: &'static str,
}

static DERIVED: std::sync::OnceLock<Product> = std::sync::OnceLock::new();

/// Makes the shell go by `product`'s name rather than brush's. To be called
/// before the shell runs; the first call wins.
pub(crate) fn set_derived_product(product: Product) {
    let _ = DERIVED.set(product);
}

/// The product built on brush that this shell runs as, if any.
pub(crate) fn derived_product() -> Option<Product> {
    DERIVED.get().copied()
}

/// The name this shell goes by.
pub(crate) fn product_name() -> &'static str {
    derived_product().map_or(PRODUCT_NAME, |product| product.name)
}

/// What `--version` prints: a product built on brush also says which brush.
pub(crate) fn get_version_str() -> String {
    match derived_product() {
        // The revision is that of the sources of the product, not of brush.
        Some(product) => std::format!(
            "{} {} ({PRODUCT_GIT_VERSION}), built on {PRODUCT_NAME} {PRODUCT_VERSION}",
            product.name,
            product.version
        ),
        None => std::format!("{PRODUCT_NAME} {}", crate::args::VERSION),
    }
}

pub(crate) fn get_product_display_str() -> String {
    match derived_product() {
        Some(product) => std::format!(
            "{} version {} ({PRODUCT_GIT_VERSION}), built on {PRODUCT_NAME} {PRODUCT_VERSION} - {}",
            product.name,
            product.version,
            product.uri
        ),
        None => std::format!(
            "{PRODUCT_NAME} version {PRODUCT_VERSION} ({PRODUCT_GIT_VERSION}) - {PRODUCT_DISPLAY_URI}"
        ),
    }
}
