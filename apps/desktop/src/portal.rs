//! Portails du bureau (XDG) : sélecteur de fichiers, utilisable sous Wayland et en bac à sable.
use carnet_core::t;
use std::path::PathBuf;
use std::time::Duration;

/// Chemin local d'une URI `file://` renvoyée par le portail.
fn file_uri_path(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt as _;
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.get(rest.find('/')?..)?;
    let (raw, mut bytes, mut i) = (rest.as_bytes(), Vec::new(), 0);
    while i < raw.len() {
        if raw[i] == b'%' {
            let hex = std::str::from_utf8(raw.get(i + 1..i + 3)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

/// Sélecteur de fichiers du bureau (portail XDG FileChooser), bloquant jusqu'au choix.
/// `globs` et `mimes` filtrent les fichiers proposés. `Ok(None)` si la personne annule.
pub fn pick_file(
    title: &str,
    filter: &str,
    globs: &[&str],
    mimes: &[&str],
) -> Result<Option<PathBuf>, String> {
    use dbus::arg::{PropMap, Variant};
    use std::cell::RefCell;
    use std::rc::Rc;
    let unavailable = || {
        t!(
            "Sélecteur de fichiers indisponible.",
            "File picker unavailable."
        )
        .to_owned()
    };
    let conn = dbus::blocking::LocalConnection::new_session().map_err(|_| unavailable())?;
    let token = format!(
        "carnet_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos())
    );
    let sender = conn.unique_name().trim_start_matches(':').replace('.', "_");
    let request = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let response: Rc<RefCell<Option<(u32, PropMap)>>> = Default::default();
    {
        let response = response.clone();
        let rule =
            dbus::message::MatchRule::new_signal("org.freedesktop.portal.Request", "Response")
                .with_path(request);
        conn.add_match(rule, move |answer: (u32, PropMap), _, _| {
            *response.borrow_mut() = Some(answer);
            false
        })
        .map_err(|_| unavailable())?;
    }
    let patterns = globs
        .iter()
        .map(|g| (0u32, (*g).to_owned()))
        .chain(mimes.iter().map(|m| (1u32, (*m).to_owned())))
        .collect::<Vec<_>>();
    let filters: Vec<(String, Vec<(u32, String)>)> = vec![(filter.to_owned(), patterns)];
    let mut options = PropMap::new();
    options.insert("handle_token".into(), Variant(Box::new(token)));
    options.insert("modal".into(), Variant(Box::new(true)));
    options.insert("filters".into(), Variant(Box::new(filters)));
    let proxy = conn.with_proxy(
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        Duration::from_secs(10),
    );
    let _: (dbus::Path,) = proxy
        .method_call(
            "org.freedesktop.portal.FileChooser",
            "OpenFile",
            ("", title, options),
        )
        .map_err(|_| unavailable())?;
    loop {
        conn.process(Duration::from_millis(500))
            .map_err(|_| unavailable())?;
        let Some((code, results)) = response.borrow_mut().take() else {
            continue;
        };
        if code != 0 {
            return Ok(None);
        }
        let uris: Option<&Vec<String>> = dbus::arg::prop_cast(&results, "uris");
        return Ok(uris.and_then(|u| u.first()).and_then(|u| file_uri_path(u)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_du_portail_decodee() {
        assert_eq!(
            file_uri_path("file:///home/a/T%C3%A9l%C3%A9chargements/x%40y.ical.zip"),
            Some(PathBuf::from("/home/a/Téléchargements/x@y.ical.zip"))
        );
        assert_eq!(file_uri_path("https://exemple.test/a"), None);
    }
}
