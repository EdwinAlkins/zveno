//! Essai local : lit un lien iCal, un export (.zip, .ics) ou « - » (entrée standard) par les
//! fonctions du carnet. N'affiche que des comptes, jamais de titres.
fn main() {
    let url = std::env::args().nth(1).expect("lien");
    let t = std::time::Instant::now();
    // « - » : agenda lu sur l'entrée standard, par exemple extrait d'un export.
    let read = if url == "-" {
        let mut t = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut t)
            .map(|_| t)
            .map_err(|_| zveno::agenda::AgendaError::Format)
    } else if url.starts_with("https://") {
        zveno::agenda::fetch(&url)
    } else {
        // Export Google (.zip) ou .ics, décodé comme à l'import, sans copie.
        std::fs::read(&url)
            .map_err(|_| zveno::agenda::AgendaError::Fetch)
            .and_then(|b| zveno::agenda_file::calendars(&b))
    };
    let text = match read {
        Ok(t) => t,
        Err(e) => return println!("lecture : {e:?}"),
    };
    println!(
        "lecture : {} octets en {:?}, {} VEVENT",
        text.len(),
        t.elapsed(),
        text.matches("BEGIN:VEVENT").count()
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    for (label, h) in [("36 h", 36), ("7 j", 168), ("30 j", 720)] {
        match zveno::agenda::upcoming(&text, now, now + h * 3_600_000) {
            Ok(m) => println!("{label} : {} réunions", m.len()),
            Err(e) => println!("{label} : {e:?}"),
        }
    }
}
