//! Verrous tolérants : un thread qui panique en tenant un verrou ne doit pas faire tomber
//! l'interface au prochain affichage, avant que le brouillon soit sauvegardé.
//!
//! L'état protégé par ces verrous (niveaux, compteurs, file de passages) reste cohérent
//! champ par champ : le reprendre tel quel vaut mieux que perdre la note en cours. Le thread
//! fautif, lui, s'est arrêté et son erreur est signalée par ailleurs (piste interrompue).
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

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

/// Thread de fond qui surveille un signal d'arrêt. Le lâcher demande l'arrêt et attend la fin.
pub(crate) struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// `None` si le système refuse le thread.
    pub fn spawn(name: &str, run: impl FnOnce(Arc<AtomicBool>) + Send + 'static) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let seen = stop.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || run(seen))
            .ok()?;
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }

    /// Demande l'arrêt sans attendre.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Demande l'arrêt et laisse le thread finir seul : il peut être bloqué.
    pub fn abandon(mut self) {
        self.thread = None;
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn travailleur_arrete_puis_attendu_ou_abandonne() {
        let (send, ended) = std::sync::mpsc::channel();
        let worker = Worker::spawn("essai", move |stop| {
            while !stop.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            send.send(()).unwrap();
        });
        drop(worker);
        assert!(ended.try_recv().is_ok(), "la fin est attendue");

        // Un thread bloqué ne retient pas celui qui l'abandonne.
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        let (send, stopped) = std::sync::mpsc::channel();
        let worker = Worker::spawn("essai", move |stop| {
            let _ = blocked.recv();
            send.send(stop.load(Ordering::SeqCst)).unwrap();
        })
        .unwrap();
        worker.abandon();
        release.send(()).unwrap();
        assert_eq!(stopped.recv(), Ok(true), "l'arrêt est demandé");
    }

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
