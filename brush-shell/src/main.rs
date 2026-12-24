//! Main entry for the `brush` shell.

/// Pile du fil qui porte le shell sous Silex : le fil principal n'y a que
/// 256 Kio (64 pages, fixées par le noyau), que la récursion de l'évaluation
/// arithmétique ou des fonctions déborde avant les limites de bash. La pile
/// est débitée d'un coup au quota du processus.
#[cfg(target_os = "silex")]
const SILEX_STACK: usize = 2 << 20;

fn main() {
    #[cfg(target_os = "silex")]
    {
        let shell = std::thread::Builder::new()
            .name("brush".into())
            .stack_size(SILEX_STACK)
            .spawn(brush_shell::entry::run);
        match shell.map(std::thread::JoinHandle::join) {
            Ok(Ok(())) => {}
            // La panique a déjà été dite ; même code que celle du fil principal.
            Ok(Err(_)) => std::process::exit(101),
            Err(err) => {
                eprintln!("brush: no thread to run the shell on: {err}");
                std::process::exit(1);
            }
        }
    }
    #[cfg(not(target_os = "silex"))]
    brush_shell::entry::run();
}
