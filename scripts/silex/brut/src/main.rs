//! Programme d'essai de demo-tty.sh : met le terminal sans écho ni lignes,
//! puis finit sans jamais remettre les réglages : arrêté par `^C`, ou mort
//! d'une faute (`nacre-brut faute`). Le shell doit réparer.

#[cfg(target_os = "silex")]
fn main() -> std::io::Result<()> {
    use std::os::silex::tty::{self, ECHO, ICANON};

    let mut raw = tty::attr()?;
    raw.lflag &= !(ICANON | ECHO);
    tty::set_attr(tty::When::Now, &raw)?;
    println!("brut: ready");
    if std::env::args().nth(1).as_deref() == Some("faute") {
        // SAFETY: jamais une écriture valable : la page de cette adresse
        // n'est pas projetée, la faute arrête ce programme, comme voulu.
        unsafe { std::ptr::without_provenance_mut::<u8>(0x1000).write_volatile(1) };
    }
    loop {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(not(target_os = "silex"))]
fn main() {
    eprintln!("nacre-brut: for Silex only");
}
