//! Nacre : le shell de Silex, bâti sur brush.

/// Les commandes de fichiers, que brush n'a pas.
struct Files;

impl brush_shell::entry::ExtraBuiltins for Files {
    fn builtins<SE: brush_core::ShellExtensions>()
    -> Vec<(&'static str, brush_core::builtins::Registration<SE>)> {
        nacre_fichiers::file_builtins()
    }
}

fn main() {
    brush_shell::entry::run_on_shell_thread_with::<Files>(brush_shell::Product {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
        uri: env!("CARGO_PKG_REPOSITORY"),
    });
}
