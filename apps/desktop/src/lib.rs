//! Adaptateurs du bureau, partagés par l'exécutable et ses tests d'intégration.

pub mod agenda;
pub mod agenda_file;
pub mod autostart;
pub mod capture;
pub mod export;
pub mod former_name;
mod i18n;
pub mod inference;
pub mod instance;
pub mod log;
pub mod mcp;
pub mod notify;
pub mod portal;
mod process;
pub mod speech;
pub mod storage;
pub mod sync;
pub mod system;
#[cfg(test)]
mod testing;
pub mod tray;
pub mod ui;
pub mod updates;
mod web;
mod zip;
