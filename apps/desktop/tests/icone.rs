//! B01 · Icône de la barre du haut sur un bus D-Bus privé, avec un faux observateur d'icônes.
//! Aucun bureau, aucun périphérique.
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;

use dbus::arg::{PropMap, RefArg, Variant};
use dbus::blocking::{Connection, LocalConnection};
use dbus::channel::{MatchingReceiver, Sender};
use dbus::message::MatchRule;
use zveno::tray::{Tray, TrayCommand, TrayPhase, TrayState};

type Node = (i32, PropMap, Vec<Variant<Box<dyn RefArg>>>);

fn labels(conn: &Connection, name: &str) -> Vec<String> {
    let proxy = conn.with_proxy(name, "/MenuBar", Duration::from_secs(2));
    let (_, (_, _, children)): (u32, Node) = proxy
        .method_call(
            "com.canonical.dbusmenu",
            "GetLayout",
            (0i32, -1i32, Vec::<String>::new()),
        )
        .unwrap();
    children
        .iter()
        .map(|child| {
            let mut fields = child.0.as_iter().unwrap();
            let _id = fields.next();
            let props = fields.next().unwrap();
            // a{sv} en suite clé, valeur.
            let mut it = props.as_iter().unwrap();
            let mut label = String::new();
            while let (Some(k), Some(v)) = (it.next(), it.next()) {
                if k.as_str() == Some("label") {
                    label = v
                        .as_iter()
                        .unwrap()
                        .next()
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .into();
                }
            }
            label
        })
        .collect()
}

#[test]
fn icone_menu_et_clics_sur_un_bus_prive() {
    let mut daemon = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("dbus-daemon");
    let mut address = String::new();
    BufReader::new(daemon.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    let address = address.trim().to_owned();

    // Faux observateur : retient le nom enregistré par l'icône.
    let (registered_tx, registered) = channel();
    let (watching_tx, watching) = channel();
    let watcher_address = address.clone();
    std::thread::spawn(move || {
        let conn = LocalConnection::new_address(&watcher_address).unwrap();
        conn.request_name("org.kde.StatusNotifierWatcher", false, true, true)
            .unwrap();
        watching_tx.send(()).unwrap();
        conn.start_receive(
            MatchRule::new_method_call(),
            Box::new(move |msg, conn| {
                if msg.member().as_deref() == Some("RegisterStatusNotifierItem") {
                    let name: String = msg.read1().unwrap();
                    registered_tx.send(name).unwrap();
                    conn.send(msg.method_return()).unwrap();
                }
                true
            }),
        );
        loop {
            conn.process(Duration::from_millis(100)).unwrap();
        }
    });

    // Bus privé arrêté même si une vérification échoue.
    struct Daemon(std::process::Child);
    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _daemon = Daemon(daemon);
    watching.recv_timeout(Duration::from_secs(5)).unwrap();
    let tray = Tray::start_on(Some(address.clone()), || {}).expect("icône enregistrée");
    let name = registered.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(name.starts_with("org.kde.StatusNotifierItem-"));
    let client = Connection::new_address(&address).unwrap();

    assert_eq!(
        labels(&client, &name),
        ["Ouvrir Zveno", "Enregistrer…", "Quitter"]
    );
    let item = client.with_proxy(name.as_str(), "/StatusNotifierItem", Duration::from_secs(2));
    use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
    let icon: String = item.get("org.kde.StatusNotifierItem", "IconName").unwrap();
    assert_eq!(icon, "audio-input-microphone-symbolic");
    // Au repos aussi : l'extension Ubuntu AppIndicators masque les icônes « Passive ».
    let status: String = item.get("org.kde.StatusNotifierItem", "Status").unwrap();
    assert_eq!(status, "Active");

    tray.publish(TrayState {
        phase: TrayPhase::Active,
        note: true,
    });
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(
        labels(&client, &name),
        [
            "Ouvrir Zveno",
            "Marquer ce moment",
            "Pause",
            "Arrêter",
            "Quitter"
        ]
    );
    let icon: String = item.get("org.kde.StatusNotifierItem", "IconName").unwrap();
    assert_eq!(icon, "media-record-symbolic");

    let menu = client.with_proxy(name.as_str(), "/MenuBar", Duration::from_secs(2));
    let _: () = menu
        .method_call(
            "com.canonical.dbusmenu",
            "Event",
            (3i32, "clicked", Variant(0i32), 0u32),
        )
        .unwrap();
    assert_eq!(
        tray.commands.recv_timeout(Duration::from_secs(2)),
        Ok(TrayCommand::Pause)
    );
    // Un clic sur une entrée absente de l'état courant ne produit rien.
    let _: () = menu
        .method_call(
            "com.canonical.dbusmenu",
            "Event",
            (2i32, "clicked", Variant(0i32), 0u32),
        )
        .unwrap();
    let _: () = item
        .method_call("org.kde.StatusNotifierItem", "Activate", (0i32, 0i32))
        .unwrap();
    assert_eq!(
        tray.commands.recv_timeout(Duration::from_secs(2)),
        Ok(TrayCommand::Open)
    );
    drop(tray);
}
