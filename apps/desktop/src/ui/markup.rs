//! Raccourci de marquage : Ctrl+B entoure la sélection de `**`, ou les retire.

/// Indices en caractères, comme les curseurs d'egui. Renvoie le texte et la nouvelle sélection.
pub fn toggle_bold(text: &str, start: usize, end: usize) -> (String, usize, usize) {
    let (start, end) = (start.min(end), start.max(end));
    let chars: Vec<char> = text.chars().collect();
    let end = end.min(chars.len());
    let start = start.min(end);
    let selected: String = chars[start..end].iter().collect();
    let before: String = chars[..start].iter().collect();
    let after: String = chars[end..].iter().collect();

    // Marques déjà autour de la sélection : on les retire.
    if before.ends_with("**") && after.starts_with("**") {
        let mut out = before[..before.len() - 2].to_owned();
        out.push_str(&selected);
        out.push_str(&after[2..]);
        return (out, start - 2, end - 2);
    }
    // Marques incluses dans la sélection : on les retire aussi.
    if selected.len() >= 4 && selected.starts_with("**") && selected.ends_with("**") {
        let inner = &selected[2..selected.len() - 2];
        let count = inner.chars().count();
        return (format!("{before}{inner}{after}"), start, start + count);
    }
    (format!("{before}**{selected}**{after}"), start + 2, end + 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_then_unwraps_accented_selection() {
        let (text, s, e) = toggle_bold("garder mémoire", 7, 14);
        assert_eq!((text.as_str(), s, e), ("garder **mémoire**", 9, 16));
        let (text, s, e) = toggle_bold(&text, s, e);
        assert_eq!((text.as_str(), s, e), ("garder mémoire", 7, 14));
    }

    #[test]
    fn empty_selection_inserts_markers_around_cursor() {
        assert_eq!(toggle_bold("ab", 1, 1), ("a****b".into(), 3, 3));
    }

    #[test]
    fn selection_including_markers_is_unwrapped_and_reversed_range_accepted() {
        assert_eq!(toggle_bold("x **é** y", 7, 2), ("x é y".into(), 2, 3));
    }
}
