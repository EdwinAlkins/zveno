//! Textes de l'interface, au format Fluent : un fichier par langue dans `i18n/`.
//!
//! L'anglais est la référence : `tr!` refuse de compiler un texte ou une variable qui n'y est
//! pas. Un essai vérifie les autres langues. Ce qui touche au contenu des réunions (consignes de
//! l'IA, gabarits, documents produits) reste écrit dans le code avec [`zveno_core::t!`].
use std::borrow::Cow;
use std::sync::LazyLock;

use i18n_embed::fluent::FluentLanguageLoader;
use i18n_embed::{I18nAssets, LanguageLoader};
use zveno_core::lang::{Lang, lang};

const fn source(lang: Lang) -> &'static str {
    match lang {
        Lang::Fr => include_str!("../i18n/fr/zveno.ftl"),
        Lang::En => include_str!("../i18n/en/zveno.ftl"),
    }
}

/// Fichiers compris dans l'exécutable.
struct Files;

impl I18nAssets for Files {
    fn get_files(&self, path: &str) -> Vec<Cow<'_, [u8]>> {
        let found = Lang::ALL.into_iter().find(|l| path == file(*l));
        found
            .map(|l| source(l).as_bytes().into())
            .into_iter()
            .collect()
    }

    fn filenames_iter(&self) -> Box<dyn Iterator<Item = String> + '_> {
        Box::new(Lang::ALL.into_iter().map(file))
    }
}

fn file(lang: Lang) -> String {
    format!("{}/zveno.ftl", lang.key())
}

fn load(lang: Lang) -> FluentLanguageLoader {
    let id = |l: Lang| l.key().parse().expect("identifiant de langue");
    let loader = FluentLanguageLoader::new("zveno", id(Lang::En));
    // L'anglais comble un texte absent, sans se charger deux fois.
    let mut languages = vec![id(lang), id(Lang::En)];
    languages.dedup();
    loader
        .load_languages(&Files, &languages)
        .expect("textes vérifiés par les essais");
    // Marques invisibles autour des variables : utiles seulement pour l'arabe et l'hébreu.
    loader.set_use_isolating(false);
    loader
}

/// Textes de la langue courante, y compris celle fixée par [`zveno_core::lang::with`].
pub(crate) fn loader() -> &'static FluentLanguageLoader {
    static FR: LazyLock<FluentLanguageLoader> = LazyLock::new(|| load(Lang::Fr));
    static EN: LazyLock<FluentLanguageLoader> = LazyLock::new(|| load(Lang::En));
    match lang() {
        Lang::Fr => &FR,
        Lang::En => &EN,
    }
}

/// `tr!("settings")` rend un `&'static str`, lu une seule fois par langue : rien à recalculer à
/// chaque image. `tr!("model-file", name = nom)` compose une `String`.
macro_rules! tr {
    ($id:literal) => {{
        static TEXT: [::std::sync::OnceLock<String>; 2] =
            [const { ::std::sync::OnceLock::new() }; 2];
        TEXT[::zveno_core::lang::lang() as usize]
            .get_or_init(|| ::i18n_embed_fl::fl!($crate::i18n::loader(), $id))
            .as_str()
    }};
    ($id:literal, $($args:tt)+) => {
        ::i18n_embed_fl::fl!($crate::i18n::loader(), $id, $($args)+)
    };
}
pub(crate) use tr;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use zveno_core::lang;

    /// Identifiant de chaque texte et variables qu'il utilise.
    fn texts(lang: Lang) -> BTreeMap<&'static str, BTreeSet<&'static str>> {
        let mut texts = BTreeMap::<_, BTreeSet<_>>::new();
        let mut current = "";
        for line in source(lang).lines().filter(|l| !l.starts_with('#')) {
            if line.starts_with(|c: char| c.is_ascii_lowercase()) {
                current = line.split_once(" = ").expect("identifiant = texte").0;
                assert!(!texts.contains_key(current), "{current} en double");
                texts.insert(current, BTreeSet::new());
            }
            for rest in line.split('$').skip(1) {
                let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && !"-_".contains(c));
                let known = texts.get_mut(current).expect("texte avant ses variables");
                known.insert(&rest[..end.unwrap_or(rest.len())]);
            }
        }
        texts
    }

    #[test]
    fn chaque_langue_a_les_memes_textes_et_variables() {
        let reference = texts(Lang::En);
        assert!(!reference.is_empty());
        for lang in Lang::ALL {
            let texts = texts(lang);
            for (id, variables) in &reference {
                assert_eq!(texts.get(id), Some(variables), "{id} en {}", lang.name());
            }
            assert_eq!(
                texts.len(),
                reference.len(),
                "texte en trop en {}",
                lang.name()
            );
            // Fluent écarte sans rien dire un texte mal écrit.
            let id = lang.key().parse().unwrap();
            let read = lang::with(lang, || loader().with_message_iter(&id, |m| m.count()));
            assert_eq!(read, reference.len(), "texte illisible en {}", lang.name());
        }
    }

    #[test]
    fn aucun_texte_abandonne() {
        fn read(dir: &std::path::Path, code: &mut String) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    read(&path, code);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    code.push_str(&std::fs::read_to_string(path).unwrap());
                }
            }
        }
        let mut code = String::new();
        read(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut code,
        );
        for id in texts(Lang::En).keys() {
            assert!(code.contains(&format!("\"{id}\"")), "{id} ne sert plus");
        }
    }

    #[test]
    fn pluriels_et_langue_du_fil() {
        let shown = |lang, n: usize| lang::with(lang, || tr!("live-suggestions", count = n));
        assert_eq!(shown(Lang::Fr, 0), "0 proposition à relire");
        assert_eq!(shown(Lang::Fr, 2), "2 propositions à relire");
        assert_eq!(shown(Lang::En, 0), "0 suggestions to review");
        assert_eq!(shown(Lang::En, 1), "1 suggestion to review");
        let size = |lang| lang::with(lang, || crate::inference::model::human(2_700_000_000));
        assert_eq!(
            (size(Lang::Fr), size(Lang::En)),
            ("2,7 Go".into(), "2.7 GB".into())
        );
        for (lang, text) in [(Lang::Fr, "Réglages"), (Lang::En, "Settings")] {
            assert_eq!(lang::with(lang, || tr!("settings")), text);
        }
    }
}
