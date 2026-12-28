//! Aperçu Markdown réduit, sans aucune ressource distante.
//!
//! Le texte est découpé en lignes typées. Images et liens deviennent du texte : rien n'est
//! chargé, aucun chargeur d'image n'est installé dans egui (N03).

use carnet_core::actions::Action;
use carnet_core::tf;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Heading { level: u8, text: String },
    Item(String),
    Action(Box<Action>),
    Code(String),
    Paragraph(String),
    Blank,
}

/// Comme [`lines`], avec les actions reconnues à leur place.
pub fn with_actions(markdown: &str, actions: &[Action]) -> Vec<Line> {
    let mut out = Vec::new();
    let mut from = 0;
    for action in actions {
        out.extend(lines(&markdown[from..action.range.start]));
        out.push(Line::Action(Box::new(action.clone())));
        let rest = &markdown[action.range.end..];
        from = action.range.end + rest.find('\n').map_or(rest.len(), |at| at + 1);
    }
    out.extend(lines(&markdown[from..]));
    out
}

/// Découpe la note en lignes d'aperçu. Les blocs de code ``` sont rendus tels quels.
pub fn lines(markdown: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let mut in_code = false;
    for raw in markdown.lines() {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            out.push(Line::Code(line.to_owned()));
            continue;
        }
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            out.push(Line::Heading {
                level: hashes as u8,
                text: inline(trimmed[hashes..].trim()),
            });
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            out.push(Line::Item(inline(item)));
        } else if trimmed.is_empty() {
            out.push(Line::Blank);
        } else {
            out.push(Line::Paragraph(inline(trimmed)));
        }
    }
    out
}

/// Remplace images et liens par du texte. Les marques `**` restent : l'affichage les met en gras.
pub fn inline(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let image = start > 0 && rest[..start].ends_with('!');
        let before = if image {
            &rest[..start - 1]
        } else {
            &rest[..start]
        };
        let Some(close) = rest[start..].find("](").map(|i| start + i) else {
            break;
        };
        let Some(end) = rest[close + 2..].find(')').map(|i| close + 2 + i) else {
            break;
        };
        out.push_str(before);
        let label = &rest[start + 1..close];
        let target = &rest[close + 2..end];
        if image {
            out.push_str(&tf!(
                "[image non chargée : {label}]",
                "[image not loaded: {label}]"
            ));
        } else {
            out.push_str(&format!("{label} ‹{target}›"));
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Morceaux d'une ligne : texte et gras (`**…**`). Une marque sans fermeture reste du texte.
pub fn spans(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("**") {
        let Some(len) = rest[start + 2..].find("**") else {
            break;
        };
        if start > 0 {
            out.push((rest[..start].to_owned(), false));
        }
        out.push((rest[start + 2..start + 2 + len].to_owned(), true));
        rest = &rest[start + 4 + len..];
    }
    if !rest.is_empty() {
        out.push((rest.to_owned(), false));
    }
    out
}

/// Ligne entière en italique, `_…_` ou `*…*` : renvoie son texte.
pub fn emphasis(text: &str) -> Option<&str> {
    ['_', '*'].into_iter().find_map(|m| {
        let inner = text.strip_prefix(m)?.strip_suffix(m)?;
        (!inner.is_empty() && !inner.starts_with(m)).then_some(inner)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distant_images_and_links_become_text() {
        let text =
            "Voir ![schéma](https://exemple.invalid/a.png) et [doc](http://exemple.invalid).";
        assert_eq!(
            inline(text),
            "Voir [image non chargée : schéma] et doc ‹http://exemple.invalid›."
        );
    }

    #[test]
    fn headings_items_code_and_bold() {
        let md = "# Point PDF\n\n- **Décision** : sondage\n```\n# pas un titre\n```\nTexte";
        assert_eq!(
            lines(md),
            vec![
                Line::Heading {
                    level: 1,
                    text: "Point PDF".into()
                },
                Line::Blank,
                Line::Item("**Décision** : sondage".into()),
                Line::Code("# pas un titre".into()),
                Line::Paragraph("Texte".into()),
            ]
        );
    }

    #[test]
    fn gras_et_italique() {
        assert_eq!(
            spans("a **b** c **d"),
            vec![
                ("a ".into(), false),
                ("b".into(), true),
                (" c **d".into(), false)
            ]
        );
        assert_eq!(emphasis("_À relire._"), Some("À relire."));
        assert_eq!(emphasis("**gras**"), None);
        assert_eq!(emphasis("_"), None);
    }

    #[test]
    fn malformed_links_are_kept_verbatim() {
        assert_eq!(
            inline("crochet [ouvert sans fin"),
            "crochet [ouvert sans fin"
        );
        assert_eq!(inline("[a](sans fin"), "[a](sans fin");
    }
}
