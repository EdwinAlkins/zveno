//! Langue de l'application : interface, documents produits et réponses de l'IA.
//!
//! Les deux versions d'un texte sont écrites côte à côte avec [`t!`](crate::t) et
//! [`tf!`](crate::tf) : en oublier une ne compile pas. Le français reste la langue par
//! défaut des bibliothèques et des tests, l'exécutable choisit au démarrage.
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lang {
    #[default]
    Fr,
    En,
}

impl Lang {
    pub const ALL: [Self; 2] = [Self::Fr, Self::En];

    /// Clé stable des préférences, aussi comprise par les moteurs locaux.
    pub fn key(self) -> &'static str {
        match self {
            Self::Fr => "fr",
            Self::En => "en",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.key() == key)
    }

    /// Nom de la langue, écrit dans cette langue.
    pub fn name(self) -> &'static str {
        match self {
            Self::Fr => "Français",
            Self::En => "English",
        }
    }

    /// Langue du système : la première variable renseignée l'emporte, comme pour la libc.
    /// Toute langue autre que le français donne l'anglais.
    pub fn system() -> Self {
        Self::from_locale(
            ["LC_ALL", "LC_MESSAGES", "LANG"]
                .into_iter()
                .filter_map(|key| std::env::var(key).ok())
                .find(|v| !v.is_empty())
                .as_deref(),
        )
    }

    fn from_locale(locale: Option<&str>) -> Self {
        let language = locale.unwrap_or_default().split(['_', '.', '@']).next();
        if language == Some("fr") {
            Self::Fr
        } else {
            Self::En
        }
    }
}

static ENGLISH: AtomicBool = AtomicBool::new(false);

thread_local! {
    static FIXED: Cell<Option<Lang>> = const { Cell::new(None) };
}

/// Langue choisie, ou celle fixée pour ce fil par [`with`].
pub fn lang() -> Lang {
    FIXED.get().unwrap_or_else(|| {
        if ENGLISH.load(Ordering::Relaxed) {
            Lang::En
        } else {
            Lang::Fr
        }
    })
}

pub fn set(lang: Lang) {
    ENGLISH.store(lang == Lang::En, Ordering::Relaxed);
}

/// Garde une seule langue pendant `run`, sur ce fil : un long travail de fond ne mélange pas
/// deux langues si la personne en change entre-temps.
pub fn with<T>(lang: Lang, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Lang>);
    impl Drop for Restore {
        fn drop(&mut self) {
            FIXED.set(self.0);
        }
    }
    let _restore = Restore(FIXED.replace(Some(lang)));
    run()
}

/// Texte fixe : `t!("Rechercher", "Search")`.
#[macro_export]
macro_rules! t {
    ($fr:expr, $en:expr $(,)?) => {
        match $crate::lang::lang() {
            $crate::lang::Lang::Fr => $fr,
            $crate::lang::Lang::En => $en,
        }
    };
}

/// Texte composé : `tf!("{} notes", "{} notes", n)`. Les deux formats sont vérifiés.
#[macro_export]
macro_rules! tf {
    ($fr:literal, $en:literal $($args:tt)*) => {
        match $crate::lang::lang() {
            $crate::lang::Lang::Fr => ::std::format!($fr $($args)*),
            $crate::lang::Lang::En => ::std::format!($en $($args)*),
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn langue_du_systeme() {
        for (locale, expected) in [
            (Some("fr_FR.UTF-8"), Lang::Fr),
            (Some("fr"), Lang::Fr),
            (Some("en_US.UTF-8"), Lang::En),
            (Some("frp_FR"), Lang::En),
            (Some("de_DE"), Lang::En),
            (Some("C"), Lang::En),
            (None, Lang::En),
        ] {
            assert_eq!(Lang::from_locale(locale), expected, "{locale:?}");
        }
    }

    #[test]
    fn langue_fixee_pour_un_fil_puis_rendue() {
        let n = 2;
        assert_eq!(t!("Rechercher", "Search"), "Rechercher");
        with(Lang::En, || {
            assert_eq!(tf!("{n} résultats", "{n} results"), "2 results");
            with(Lang::Fr, || assert_eq!(lang(), Lang::Fr));
            assert_eq!(lang(), Lang::En);
            let other = std::thread::spawn(lang).join().unwrap();
            assert_eq!(other, Lang::Fr);
        });
        assert_eq!(lang(), Lang::Fr);
        for lang in Lang::ALL {
            assert_eq!(Lang::from_key(lang.key()), Some(lang));
        }
    }
}
