//! Nacre : le shell de Silex, bâti sur brush.

fn main() {
    brush_shell::entry::run_on_shell_thread_as(brush_shell::Product {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
        uri: env!("CARGO_PKG_REPOSITORY"),
    });
}
