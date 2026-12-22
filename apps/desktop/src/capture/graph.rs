//! Contrôle indépendant des niveaux. Une consultation lente de pactl ne doit jamais
//! retarder la pause, la fermeture des lecteurs ni l'écoute des événements logind.
use super::{Selection, sources};
use carnet_core::t;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

pub(super) type Faults = [Option<&'static str>; 2];

pub(super) fn fault(
    source: &sources::Source,
    current: &sources::Inventory,
) -> Option<&'static str> {
    match current.sources.iter().find(|s| s.name == source.name) {
        None => Some(t!("Source débranchée", "Source unplugged")),
        Some(s) if s != source => Some(t!("Port ou profil modifié", "Port or profile changed")),
        _ => None,
    }
}

pub(super) fn changed(selection: &Selection, current: &sources::Inventory) -> Faults {
    [
        fault(&selection.mic, current),
        fault(&selection.monitor, current).or_else(|| {
            (selection.default_sink != current.default_sink)
                .then_some(t!("Sortie par défaut modifiée", "Default output changed"))
        }),
    ]
}

pub(super) struct Watch {
    next: Instant,
    pending: Option<Receiver<Result<sources::Inventory, sources::InventoryError>>>,
}

impl Watch {
    pub fn new() -> Self {
        Self {
            next: Instant::now() + Duration::from_secs(1),
            pending: None,
        }
    }

    pub fn poll(&mut self, selection: &Selection) -> Faults {
        match self.inventory() {
            Some(Ok(current)) => changed(selection, &current),
            Some(Err(error)) => [Some(error); 2],
            None => [None; 2],
        }
    }

    pub fn inventory(&mut self) -> Option<Result<sources::Inventory, &'static str>> {
        if let Some(pending) = &self.pending {
            let result = match pending.try_recv() {
                Ok(Ok(inventory)) => Ok(inventory),
                Err(TryRecvError::Empty) => return None,
                _ => Err(t!("Serveur audio indisponible", "Audio server unavailable")),
            };
            self.pending = None;
            self.next = Instant::now() + Duration::from_secs(1);
            return Some(result);
        }
        if Instant::now() >= self.next {
            let (send, receive) = mpsc::sync_channel(1);
            std::thread::spawn(move || {
                let _ = send.send(sources::probe());
            });
            self.pending = Some(receive);
        }
        None
    }
}
