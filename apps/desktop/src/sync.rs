//! Verrous tolérants : un thread qui panique en tenant un verrou ne doit pas faire tomber
//! l'interface au prochain affichage, avant que le brouillon soit sauvegardé.
//!
//! L'état protégé par ces verrous (niveaux, compteurs, file de passages) reste cohérent
//! champ par champ : le reprendre tel quel vaut mieux que perdre la note en cours. Le thread
//! fautif, lui, s'est arrêté et son erreur est signalée par ailleurs (piste interrompue).
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// Prend le verrou, même si un autre thread a paniqué en le tenant.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Attend sur la condition, même si le verrou a été empoisonné entre-temps.
pub fn wait<'a, T>(ready: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    ready.wait(guard).unwrap_or_else(PoisonError::into_inner)
}

/// Comme `wait`, au plus pendant `limit`.
pub fn wait_timeout<'a, T>(
    ready: &Condvar,
    guard: MutexGuard<'a, T>,
    limit: std::time::Duration,
) -> MutexGuard<'a, T> {
    ready
        .wait_timeout(guard, limit)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn verrou_repris_apres_la_panique_d_un_thread() {
        let shared = Arc::new(Mutex::new(41));
        let other = shared.clone();
        let crashed = std::thread::spawn(move || {
            let mut value = other.lock().unwrap();
            *value += 1;
            panic!("thread de capture fictif");
        })
        .join();
        assert!(crashed.is_err());
        assert!(shared.is_poisoned());
        assert_eq!(*lock(&shared), 42, "l'interface relit le dernier état");
    }
}
