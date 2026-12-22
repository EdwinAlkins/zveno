//! S02 · client HTTPS réel contre un serveur TLS local, certificat de test, clé fictive.
//! Aucun accès à Internet : seule l'adresse de bouclage est utilisée.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rcgen::{CertifiedKey, KeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use zveno::inference::{
    Budget, Client, Exchange, ExchangeError, HttpRequest, HttpsExchange, MAX_RESPONSE_BYTES,
    MemorySecrets, Roots, Secret, SynthesisRequest, Transport, TransportError, wire_body,
};

const SECRET: &str = "CLE-FICTIVE-HTTPS-91c2";

enum Reply {
    Respond {
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    },
    /// Lire la requête puis fermer sans répondre.
    Close,
    /// Lire la requête puis attendre sans répondre.
    Stall(Duration),
}

/// Requête vue par le serveur.
struct Seen {
    head: String,
    body: Vec<u8>,
}

struct Server {
    port: u16,
    handle: std::thread::JoinHandle<(Vec<Seen>, usize)>,
}

fn certificate() -> CertifiedKey<KeyPair> {
    rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap()
}

/// Sert les réponses dans l'ordre, puis compte pendant 500 ms les connexions supplémentaires.
fn serve(cert: &CertifiedKey<KeyPair>, replies: Vec<Reply>) -> Server {
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(cert.cert.der().to_vec())],
            PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into()),
        )
        .unwrap(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in replies {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let conn = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(conn, tcp);
            let Some(request) = read_request(&mut tls) else {
                continue;
            };
            seen.push(request);
            match reply {
                Reply::Respond {
                    status,
                    headers,
                    body,
                } => {
                    let mut head = format!(
                        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n",
                        body.len()
                    );
                    for (name, value) in headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    head.push_str("\r\n");
                    let _ = tls.write_all(head.as_bytes());
                    let _ = tls.write_all(&body);
                    let _ = tls.flush();
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                }
                Reply::Close => {}
                Reply::Stall(duration) => std::thread::sleep(duration),
            }
        }
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_millis(500);
        let mut extra = 0;
        while Instant::now() < deadline {
            if listener.accept().is_ok() {
                extra += 1;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        (seen, extra)
    });
    Server { port, handle }
}

fn read_request(stream: &mut impl Read) -> Option<Seen> {
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8(data[..head_end].to_vec()).ok()?;
    let length: usize = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse().unwrap())
        })
        .unwrap_or(0);
    while data.len() < head_end + length {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
    }
    Some(Seen {
        head,
        body: data[head_end..head_end + length].to_vec(),
    })
}

fn exchange(trusted: &CertifiedKey<KeyPair>, timeout: Duration) -> HttpsExchange {
    HttpsExchange::new(Roots::Specific(vec![trusted.cert.der().to_vec()]), timeout)
}

fn request(port: u16, reserve: u128) -> SynthesisRequest {
    SynthesisRequest {
        sources: Vec::new(),
        progress: Default::default(),
        body: "[S1 v1] texte fictif accentué 🐚\n".into(),
        destination: format!("https://localhost:{port}/v1/synthese"),
        model: "modele-fictif".into(),
        reserve_micro_euros: reserve,
    }
}

fn client(port: u16, exchange: HttpsExchange) -> Client<MemorySecrets, HttpsExchange> {
    Client::new(
        vec![format!("localhost:{port}")],
        MemorySecrets::new(Some(SECRET)),
        Budget::new(100),
        exchange,
    )
}

#[test]
fn corps_et_cle_recus_tels_quels_par_le_serveur_tls() {
    let cert = certificate();
    let server = serve(
        &cert,
        vec![Reply::Respond {
            status: 200,
            headers: vec![],
            body: br#"{"propositions":[]}"#.to_vec(),
        }],
    );
    let guarded = client(server.port, exchange(&cert, Duration::from_secs(10)));
    let sent = request(server.port, 30);
    assert_eq!(
        guarded.send(&sent).unwrap(),
        br#"{"propositions":[]}"#.to_vec()
    );
    let (seen, extra) = server.handle.join().unwrap();
    assert_eq!((seen.len(), extra), (1, 0));
    let head = seen[0].head.to_ascii_lowercase();
    assert!(head.starts_with("post /v1/synthese http/1.1\r\n"), "{head}");
    assert!(head.contains(&format!(
        "authorization: bearer {}",
        SECRET.to_ascii_lowercase()
    )));
    assert!(head.contains("content-type: application/json"));
    assert!(!head.contains("cookie"));
    assert_eq!(seen[0].body, wire_body(&sent));
    assert_eq!(guarded.budget().ledger().spent, 30);
}

#[test]
fn redirection_non_suivie_par_ureq() {
    let cert = certificate();
    let server = serve(
        &cert,
        vec![Reply::Respond {
            status: 307,
            headers: vec![("Location", "/ailleurs".into())],
            body: Vec::new(),
        }],
    );
    let guarded = client(server.port, exchange(&cert, Duration::from_secs(10)));
    assert_eq!(
        guarded.send(&request(server.port, 30)),
        Err(TransportError::Redirected)
    );
    let (seen, extra) = server.handle.join().unwrap();
    assert_eq!((seen.len(), extra), (1, 0), "aucune seconde requête");
}

#[test]
fn certificat_inconnu_ou_port_ferme_rien_ne_part() {
    let cert = certificate();
    let server = serve(&cert, vec![Reply::Close]);
    let stranger = certificate();
    let guarded = client(server.port, exchange(&stranger, Duration::from_secs(10)));
    assert_eq!(
        guarded.send(&request(server.port, 30)),
        Err(TransportError::Offline)
    );
    assert_eq!(guarded.budget().ledger().spent, 0);
    let (seen, _) = server.handle.join().unwrap();
    assert!(seen.is_empty(), "aucune requête HTTP après l'échec TLS");

    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let secret = Secret::new(SECRET);
    let url = format!("https://localhost:{port}/v1");
    let result = exchange(&cert, Duration::from_secs(5)).post(&HttpRequest {
        url: &url,
        authorization: &secret,
        body: b"{}".to_vec(),
    });
    assert_eq!(result.err(), Some(ExchangeError::NotSent));
}

#[test]
fn reponse_perdue_ou_trop_lente_imputee_sans_relance() {
    let cert = certificate();
    let server = serve(
        &cert,
        vec![Reply::Close, Reply::Stall(Duration::from_secs(3))],
    );
    let guarded = client(server.port, exchange(&cert, Duration::from_secs(1)));
    assert_eq!(
        guarded.send(&request(server.port, 30)),
        Err(TransportError::Interrupted)
    );
    let start = Instant::now();
    assert_eq!(
        guarded.send(&request(server.port, 30)),
        Err(TransportError::Interrupted)
    );
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(guarded.budget().ledger().spent, 60);
    let (seen, extra) = server.handle.join().unwrap();
    assert_eq!((seen.len(), extra), (2, 0));
}

#[test]
fn reponse_trop_grande_tronquee_pour_etre_refusee() {
    let cert = certificate();
    let server = serve(
        &cert,
        vec![Reply::Respond {
            status: 200,
            headers: vec![],
            body: vec![b' '; MAX_RESPONSE_BYTES + 100],
        }],
    );
    let secret = Secret::new(SECRET);
    let url = format!("https://localhost:{}/v1", server.port);
    let response = exchange(&cert, Duration::from_secs(10))
        .post(&HttpRequest {
            url: &url,
            authorization: &secret,
            body: b"{}".to_vec(),
        })
        .unwrap();
    assert_eq!(response.body.len(), MAX_RESPONSE_BYTES + 1);
    server.handle.join().unwrap();
}

#[test]
fn quota_transmet_le_delai_sans_nouvelle_requete() {
    let cert = certificate();
    let server = serve(
        &cert,
        vec![Reply::Respond {
            status: 429,
            headers: vec![("Retry-After", "35".into())],
            body: b"ignore".to_vec(),
        }],
    );
    let guarded = client(server.port, exchange(&cert, Duration::from_secs(10)));
    assert_eq!(
        guarded.send(&request(server.port, 30)),
        Err(TransportError::RateLimited {
            retry_after_s: Some(35)
        })
    );
    let (seen, extra) = server.handle.join().unwrap();
    assert_eq!((seen.len(), extra), (1, 0));
}
