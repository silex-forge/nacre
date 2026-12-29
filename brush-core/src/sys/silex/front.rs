//! Le premier plan d'un pipeline de plus haut niveau du shell meneur : qui
//! y a droit, et quand il revient au shell. Logique pure, sans appel au
//! terminal (l'appelant applique ce qu'elle décide) : elle est essayée sur
//! l'hôte, par une propriété sur des suites aléatoires.
//!
//! Règle :
//!
//! - un premier plan est ouvert par un pipeline de plus haut niveau et
//!   **fermé** quand ce pipeline finit (garde) ; sa durée de vie est
//!   bornée par celle du pipeline ;
//! - ouvert, une commande lancée rejoint son groupe vivant, ou en ouvre un
//!   neuf, au premier plan dans les deux cas ; quand la dernière commande
//!   vivante part, le premier plan revient au shell ;
//! - fermé, une commande lancée par une tâche qui survit au pipeline reçoit
//!   un groupe neuf **sans** premier plan, et la dernière qui part ne rend
//!   rien au shell (il l'a repris à la fermeture) ;
//! - une commande lancée hors de tout premier plan, ou dans un travail,
//!   n'en reçoit pas (voir `process::placement_for`).
//!
//! Les appels qui changent le premier plan, liste exhaustive
//! (`scripts/silex/verifie-premier-plan.sh` échoue si un autre apparaît) :
//!
//! - donner à une commande (`CommandExt::tty_foreground`) :
//!   `process::place`, deux appels, sur la décision de `placement_for`
//!   (`Launch` d'ici) et, pour un travail, sur `fg` tapé avant son premier
//!   processus ou sur un groupe remplacé qui l'avait ;
//! - le reprendre pour le shell (`tty::set_foreground` de son groupe) :
//!   `process::take_foreground_back`, sur l'état d'ici — départ de la
//!   dernière commande comptée d'un premier plan ouvert (`Departure`,
//!   appliqué par `Leaving`), fermeture par la garde, et départ du dernier
//!   processus d'un travail que `fg` y a mis, ou échec de son lancement
//!   (`Leaving::Job`) — et
//!   `terminal::move_self_to_foreground` (fin d'un pipeline interactif,
//!   lancement refusé, prise du terminal au démarrage), sur
//!   `process::shell_may_take_foreground` ;
//! - le donner à un travail (`fg`) : `process::job_to_foreground` et
//!   `terminal::move_to_foreground` (aussi le rendu au groupe d'avant à la
//!   sortie du shell, `TerminalControl::try_release`).
//!
//! La propriété plus bas exécute cette logique (`Foreground`) ; le reste
//! (`placement_for`, `Leaving`, la garde, `shell_may_take_foreground`,
//! `fg`) y est modélisé, pas exécuté : il est éprouvé par la démonstration
//! sous Silex (`demo-tty.sh`).

use std::sync::{Mutex, PoisonError};

/// Où une commande lancée sous un premier plan va au terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    /// Rejoindre ce groupe vivant, au premier plan.
    Join(u32),
    /// Un groupe neuf, mis au premier plan avant le démarrage.
    NewInFront,
    /// Un groupe neuf, sans premier plan.
    NewBehind,
}

/// Ce qu'il faut faire quand une commande comptée part.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Departure {
    /// Le shell reprend le premier plan.
    pub(crate) take_back: bool,
    /// Groupes dont le terminal rend les places.
    pub(crate) end: Vec<u32>,
}

/// Un premier plan, partagé par les étages du pipeline qui l'a ouvert, ses
/// pipelines imbriqués et leurs tâches.
#[derive(Default)]
pub(crate) struct Foreground {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    closed: bool,
    /// Le groupe au terminal de ses commandes vivantes.
    group: Option<u32>,
    /// Ses commandes vivantes (ou en train de partir) : une commande finie
    /// mais pas encore attendue compte encore.
    live: usize,
    /// Les groupes qu'il a eus depuis la dernière fois qu'il s'est vidé.
    given: Vec<u32>,
}

impl Foreground {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Une commande va partir : où elle va. Comptée sauf `NewBehind`.
    pub(crate) fn reserve(&self) -> Launch {
        let mut state = self.state();
        if state.closed {
            return Launch::NewBehind;
        }
        state.live += 1;
        state.group.map_or(Launch::NewInFront, Launch::Join)
    }

    /// La commande comptée est partie, dans le groupe `tty`.
    pub(crate) fn joined(&self, tty: Option<u32>) {
        let mut state = self.state();
        if let Some(tty) = tty.filter(|_| !state.closed) {
            state.group = Some(tty);
            if !state.given.contains(&tty) {
                state.given.push(tty);
            }
        }
    }

    /// Une commande comptée est partie (ou n'a pas pu partir).
    pub(crate) fn left(&self) -> Departure {
        let mut state = self.state();
        state.live = state.live.saturating_sub(1);
        if state.live > 0 || state.closed {
            return Departure::default();
        }
        state.group = None;
        Departure {
            take_back: true,
            end: std::mem::take(&mut state.given),
        }
    }

    /// Le pipeline qui l'a ouvert a fini : fermé pour de bon. Le shell
    /// reprend le premier plan ; rend les groupes dont le terminal rend les
    /// places.
    pub(crate) fn close(&self) -> Vec<u32> {
        let mut state = self.state();
        state.closed = true;
        state.group = None;
        std::mem::take(&mut state.given)
    }

    /// Ouvert, et une de ses commandes vit encore (pour les essais).
    #[cfg(test)]
    pub(crate) fn busy(&self) -> bool {
        let state = self.state();
        !state.closed && state.live > 0
    }

    /// Le shell, dans une tâche sous ce premier plan, peut le reprendre :
    /// ouvert et sans commande vivante. Fermé, il l'a repris à la
    /// fermeture, et le reprendre encore le volerait à la commande
    /// suivante.
    pub(crate) fn shell_may_take_back(&self) -> bool {
        let state = self.state();
        !state.closed && state.live == 0
    }
}

#[cfg(test)]
mod tests {
    use super::{Foreground, Launch};
    use std::sync::Arc;

    /// Qui tient le premier plan au terminal simulé.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Holder {
        Shell,
        Group(u32),
    }

    /// Une commande partie : son premier plan, comptée ou non, son groupe.
    struct Member {
        front: usize,
        counted: bool,
        group: u32,
    }

    /// Générateur pseudo-aléatoire (xorshift), reproductible.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % n as u64).unwrap()
        }
    }

    /// Pour des suites aléatoires d'ouvertures, fermetures, arrivées et
    /// départs de commandes (des tâches survivantes comprises), deux
    /// invariants : le premier plan n'est jamais tenu que par le shell ou
    /// par le groupe vivant du premier plan ouvert (jamais deux détenteurs,
    /// jamais un premier plan fermé) ; sans premier plan ouvert, ou ouvert
    /// sans commande vivante, le détenteur est le shell ; ouvert avec une
    /// commande vivante, c'est son groupe (aucune tâche, survivante ou non,
    /// ne le reprend pour le shell).
    #[test]
    fn the_shell_or_the_open_foreground_holds_it_never_two() {
        for seed in 1..=200u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let mut fronts: Vec<Arc<Foreground>> = Vec::new();
            let mut open: Option<usize> = None;
            let mut members: Vec<Member> = Vec::new();
            let mut holder = Holder::Shell;
            let mut next = 1u32;
            for step in 0..400 {
                match rng.below(5) {
                    0 if open.is_none() => {
                        fronts.push(Arc::new(Foreground::default()));
                        open = Some(fronts.len() - 1);
                    }
                    1 => {
                        if let Some(f) = open.take() {
                            let _ = fronts[f].close();
                            holder = Holder::Shell;
                        }
                    }
                    2 if !fronts.is_empty() => {
                        // Une commande, lancée par n'importe quelle tâche :
                        // celle du pipeline ouvert ou une survivante.
                        let f = rng.below(fronts.len());
                        let launch = fronts[f].reserve();
                        let group = match launch {
                            // Le terminal garde un groupe tant qu'il a un
                            // membre ; oublié, un neuf le remplace.
                            Launch::Join(g) if members.iter().any(|m| m.group == g) => g,
                            _ => {
                                next += 1;
                                next
                            }
                        };
                        let counted = launch != Launch::NewBehind;
                        if counted {
                            fronts[f].joined(Some(group));
                            holder = Holder::Group(group);
                        }
                        members.push(Member {
                            front: f,
                            counted,
                            group,
                        });
                    }
                    3 if !members.is_empty() => {
                        let m = members.swap_remove(rng.below(members.len()));
                        if m.counted && fronts[m.front].left().take_back {
                            holder = Holder::Shell;
                        }
                    }
                    // Une tâche du shell, sous n'importe quel premier plan,
                    // veut le reprendre (fin d'un pipeline interactif).
                    4 if !fronts.is_empty()
                        && fronts[rng.below(fronts.len())].shell_may_take_back() =>
                    {
                        holder = Holder::Shell;
                    }
                    _ => {}
                }
                let live_in_open = open.map_or(0, |f| {
                    members.iter().filter(|m| m.front == f && m.counted).count()
                });
                match holder {
                    Holder::Shell => {}
                    Holder::Group(g) => assert!(
                        open.is_some_and(|f| members
                            .iter()
                            .any(|m| m.group == g && m.front == f && m.counted)),
                        "graine {seed}, pas {step} : {g} tient le premier plan sans être un groupe vivant du premier plan ouvert"
                    ),
                }
                if live_in_open == 0 {
                    assert_eq!(holder, Holder::Shell, "graine {seed}, pas {step}");
                } else {
                    assert!(
                        matches!(holder, Holder::Group(_)),
                        "graine {seed}, pas {step} : le shell a repris le clavier d'une commande vivante"
                    );
                }
            }
            // Tout ferme, tout part : le shell.
            if let Some(f) = open.take() {
                let _ = fronts[f].close();
                holder = Holder::Shell;
            }
            for m in members {
                if m.counted && fronts[m.front].left().take_back {
                    holder = Holder::Shell;
                }
            }
            assert_eq!(holder, Holder::Shell, "graine {seed}");
        }
    }

    #[test]
    fn a_closed_foreground_gives_nothing_and_takes_nothing_back() {
        let front = Foreground::default();
        assert_eq!(front.reserve(), Launch::NewInFront);
        front.joined(Some(7));
        assert_eq!(front.reserve(), Launch::Join(7));
        assert!(front.busy());
        assert_eq!(front.close(), vec![7]);
        assert!(!front.busy());
        assert_eq!(front.reserve(), Launch::NewBehind);
        assert_eq!(front.left(), super::Departure::default());
        assert_eq!(front.left(), super::Departure::default());
    }

    #[test]
    fn the_last_one_out_gives_the_foreground_back_and_the_places() {
        let front = Foreground::default();
        assert_eq!(front.reserve(), Launch::NewInFront);
        front.joined(Some(3));
        let out = front.left();
        assert!(out.take_back);
        assert_eq!(out.end, vec![3]);
        assert_eq!(
            front.reserve(),
            Launch::NewInFront,
            "un groupe neuf ensuite"
        );
    }
}
