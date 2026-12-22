//! S05 et T02 · Réglages sans variable de modèle : invitation à installer le modèle de
//! synthèse et celui de transcription, puis modèles téléchargés reconnus. Processus à part :
//! il règle l'environnement.

mod common;

use eframe::egui;
use zveno::storage::Store;
use zveno::ui::Carnet;
use zveno::ui::settings::SettingsTab;

fn shown(ctx: &egui::Context, carnet: &mut Carnet) -> Vec<String> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100.0, 900.0),
        )),
        ..Default::default()
    };
    let out = ctx.run_ui(input, |ui| carnet.frame(ui));
    let texts = out
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    out.drop_without_applying_deltas();
    texts
}

#[test]
fn modele_a_installer_puis_reconnu() {
    let dir = common::scratch("s05", "modele");
    let elsewhere = common::scratch("s05", "autres-applications");
    // SAFETY: seul test de ce binaire, aucun autre fil ne lit l'environnement ici.
    unsafe {
        std::env::set_var("CARNET_LLAMA", "/bin/true");
        std::env::remove_var("CARNET_LLAMA_MODELE");
        std::env::set_var("CARNET_WHISPER", "/bin/true");
        std::env::remove_var("CARNET_MODELE");
        // Aucun modèle d'une autre application (Meetily) ne doit être trouvé.
        std::env::set_var("XDG_DATA_HOME", &elsewhere);
    }
    let (store, book) = Store::open(&dir).unwrap();
    let mut carnet = Carnet::new(store, book, || {});
    carnet.attach_data_dir(dir.clone());
    carnet.settings();
    carnet.set_settings_tab(SettingsTab::Assistant);
    let ctx = egui::Context::default();
    let texts = shown(&ctx, &mut carnet);
    for expected in ["Installer le modèle Qwen3.5 4B", "Télécharger le modèle"] {
        assert!(
            texts.iter().any(|t| t == expected),
            "{expected} : {texts:?}"
        );
    }
    assert!(!texts.iter().any(|t| t.contains("non configuré")));

    let models = dir.join("modeles");
    std::fs::create_dir_all(&models).unwrap();
    std::fs::write(
        models.join("Qwen3.5-4B-Q4_K_M.gguf"),
        b"GGUF\x03\x00\x00\x00",
    )
    .unwrap();
    carnet.attach_data_dir(dir.clone());
    let texts = shown(&ctx, &mut carnet);
    assert!(
        texts
            .iter()
            .any(|t| t == "Modèle : Qwen3.5-4B-Q4_K_M.gguf · téléchargé par Zveno"),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|t| t == "Télécharger le modèle"));

    // Transcription : carte d'installation dans Réglages → Audio, puis modèle reconnu.
    carnet.set_settings_tab(SettingsTab::Audio);
    let texts = shown(&ctx, &mut carnet);
    for expected in [
        "Installer le modèle Whisper large-v3-turbo",
        "Télécharger le modèle",
        "Choisir un fichier .bin…",
    ] {
        assert!(
            texts.iter().any(|t| t == expected),
            "{expected} : {texts:?}"
        );
    }
    std::fs::write(
        models.join("ggml-large-v3-turbo-q5_0.bin"),
        b"lmgg\x00\x00\x00\x00",
    )
    .unwrap();
    carnet.attach_data_dir(dir.clone());
    let texts = shown(&ctx, &mut carnet);
    assert!(
        texts
            .iter()
            .any(|t| t == "Modèle : ggml-large-v3-turbo-q5_0.bin"),
        "{texts:?}"
    );
    assert!(!texts.iter().any(|t| t == "Télécharger le modèle"));
}
