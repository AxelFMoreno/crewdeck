//! HTTPS en la red de casa (revisión externa, punto 7).
//!
//! El panel escucha en el mismo puerto de siempre y entiende las dos cosas: si lo primero que llega es un saludo TLS,
//! va cifrado; si no, es HTTP normal. Por HTTP sin cifrar, desde otro equipo, las páginas se redirigen a `https://`
//! (así la contraseña y los códigos ya no viajan en claro); la API sigue respondiendo por HTTP para las apps y agentes
//! de versiones anteriores. Desde el propio equipo (127.0.0.1: el túnel de Cloudflare, la app de Android en modo
//! servidor) no cambia nada.
//!
//! El certificado es propio (el navegador avisa la primera vez, como en Proxmox o un router). Su llave no cambia
//! nunca (`datos/tls/llave.pem`); el certificado se rehace si cambian las direcciones del equipo. Lo que se fija en la
//! app de Android, en el agente de equipo y en el QR es la huella de la llave (`sha256//…`, como `curl --pinnedpubkey`),
//! así que sigue valiendo aunque se rehaga el certificado.

use std::collections::{BTreeSet, HashSet};
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};

static HUELLA: OnceLock<String> = OnceLock::new();
/// El mismo TLS del panel, para los puertos de «Mis apps» (intermediario.rs).
static ACEPTADOR: OnceLock<tokio_rustls::TlsAcceptor> = OnceLock::new();

pub fn aceptador() -> Option<tokio_rustls::TlsAcceptor> {
    ACEPTADOR.get().cloned()
}
static CIFRADAS: Mutex<Option<HashSet<SocketAddr>>> = Mutex::new(None);

/// `sha256//<base64>` de la llave pública del panel (None si HTTPS no está listo).
pub fn huella() -> Option<&'static str> {
    HUELLA.get().map(String::as_str)
}

fn es_cifrada(d: &SocketAddr) -> bool {
    CIFRADAS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(d))
}

// ---------- Certificado ----------

#[derive(Debug)]
struct Certificados {
    actual: RwLock<Arc<rustls::sign::CertifiedKey>>,
}

impl rustls::server::ResolvesServerCert for Certificados {
    fn resolve(&self, _: rustls::server::ClientHello<'_>) -> Option<Arc<rustls::sign::CertifiedKey>> {
        Some(self.actual.read().unwrap_or_else(|e| e.into_inner()).clone())
    }
}

/// Los nombres y direcciones que lleva el certificado: el nombre del equipo (y `.local`), localhost y sus IP.
fn nombres() -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    v.insert("localhost".to_string());
    v.insert("127.0.0.1".to_string());
    if let Some(h) = sysinfo::System::host_name().map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')) {
        if !h.contains('.') {
            v.insert(format!("{h}.local"));
        }
        v.insert(h);
    }
    let redes = sysinfo::Networks::new_with_refreshed_list();
    for (_, d) in redes.iter() {
        for n in d.ip_networks() {
            let ip = n.addr;
            if !ip.is_unspecified() && !ip.is_multicast() && !matches!(ip, std::net::IpAddr::V6(x) if (x.segments()[0] & 0xffc0) == 0xfe80) {
                v.insert(ip.to_string());
            }
        }
    }
    v
}

fn crear(llave: &rcgen::KeyPair, n: &BTreeSet<String>) -> Result<rustls::sign::CertifiedKey, String> {
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, "Crewdeck");
    dn.push(rcgen::DnType::OrganizationName, "Crewdeck (certificado propio de este servidor)");
    p.distinguished_name = dn;
    p.subject_alt_names = n
        .iter()
        .filter_map(|x| match x.parse::<std::net::IpAddr>() {
            Ok(ip) => Some(rcgen::SanType::IpAddress(ip)),
            Err(_) => x.clone().try_into().ok().map(rcgen::SanType::DnsName),
        })
        .collect();
    // Fijas: un certificado propio no caduca por sorpresa (el navegador ya avisa de que es propio).
    p.not_before = rcgen::date_time_ymd(2024, 1, 1);
    p.not_after = rcgen::date_time_ymd(2099, 12, 31);
    let cert = p.self_signed(llave).map_err(|e| e.to_string())?;
    let der = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(llave.serialize_der()));
    let firma = rustls::crypto::ring::sign::any_supported_type(&der).map_err(|e| e.to_string())?;
    Ok(rustls::sign::CertifiedKey::new(vec![cert.der().clone()], firma))
}

/// La llave del panel: se crea una vez y no cambia (la huella fijada en las apps depende de ella).
fn llave(datos: &Path) -> Result<rcgen::KeyPair, String> {
    let d = datos.join("tls");
    let r = d.join("llave.pem");
    if let Ok(t) = std::fs::read_to_string(&r) {
        return rcgen::KeyPair::from_pem(&t).map_err(|e| format!("La llave de HTTPS está dañada ({}): {e}", r.display()));
    }
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let k = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(|e| e.to_string())?;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = d.join("llave.pem.tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(k.serialize_pem().as_bytes()).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &r).map_err(|e| e.to_string())?;
    Ok(k)
}

pub fn huella_de(llave: &rcgen::KeyPair) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    format!("sha256//{}", base64::engine::general_purpose::STANDARD.encode(Sha256::digest(llave.public_key_der())))
}

/// Prepara HTTPS: llave, certificado y la configuración de rustls. Rehace el certificado si cambian las direcciones.
#[allow(deprecated)] // ring: la alternativa (aws-lc) necesita cmake en el compilador y en Android
pub fn preparar(datos: &Path) -> Result<tokio_rustls::TlsAcceptor, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let k = llave(datos)?;
    let _ = HUELLA.set(huella_de(&k));
    let mut n = nombres();
    let certs = Arc::new(Certificados { actual: RwLock::new(Arc::new(crear(&k, &n)?)) });
    let mut conf = rustls::ServerConfig::builder().with_no_client_auth().with_cert_resolver(certs.clone());
    // Solo HTTP/1.1: axum va sin HTTP/2 (con «h2» el navegador negociaría algo que el servidor no habla).
    conf.alpn_protocols = vec![b"http/1.1".to_vec()];
    let c2 = certs.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(600));
        let nuevos = nombres();
        if nuevos != n {
            match crear(&k, &nuevos) {
                Ok(c) => {
                    *c2.actual.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(c);
                    n = nuevos;
                }
                Err(m) => eprintln!("HTTPS: no se pudo rehacer el certificado: {m}"),
            }
        }
    });
    let t = tokio_rustls::TlsAcceptor::from(Arc::new(conf));
    let _ = ACEPTADOR.set(t.clone());
    Ok(t)
}

// ---------- Escucha doble (TLS o HTTP en el mismo puerto) ----------

pub enum Flujo {
    Plano(TcpStream),
    Cifrado(Box<tokio_rustls::server::TlsStream<TcpStream>>, SocketAddr),
}

impl Drop for Flujo {
    fn drop(&mut self) {
        if let Flujo::Cifrado(_, d) = self {
            if let Some(s) = CIFRADAS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                s.remove(d);
            }
        }
    }
}

impl AsyncRead for Flujo {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Flujo::Plano(s) => Pin::new(s).poll_read(cx, buf),
            Flujo::Cifrado(s, _) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Flujo {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Flujo::Plano(s) => Pin::new(s).poll_write(cx, buf),
            Flujo::Cifrado(s, _) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Flujo::Plano(s) => Pin::new(s).poll_flush(cx),
            Flujo::Cifrado(s, _) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Flujo::Plano(s) => Pin::new(s).poll_shutdown(cx),
            Flujo::Cifrado(s, _) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Acepta conexiones y decide por el primer byte (0x16 = saludo TLS). Los saludos van en su propia tarea: uno lento
/// no frena a los demás.
pub struct Doble {
    rx: tokio::sync::mpsc::Receiver<(Flujo, SocketAddr)>,
    local: SocketAddr,
}

impl Doble {
    pub fn nuevo(escucha: TcpListener, tls: Option<tokio_rustls::TlsAcceptor>) -> Self {
        let local = escucha.local_addr().unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
        let (tx, rx) = tokio::sync::mpsc::channel(256);
        tokio::spawn(async move {
            let cupo = Arc::new(tokio::sync::Semaphore::new(512));
            loop {
                let (s, d) = match escucha.accept().await {
                    Ok(x) => x,
                    Err(_) => {
                        // Sin descriptores libres u otro error pasajero: esperar un poco.
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                let _ = s.set_nodelay(true);
                let Some(tls) = tls.clone() else {
                    if tx.send((Flujo::Plano(s), d)).await.is_err() {
                        return;
                    }
                    continue;
                };
                let Ok(permiso) = cupo.clone().try_acquire_owned() else { continue };
                let tx = tx.clone();
                tokio::spawn(async move {
                    let mut b = [0u8; 1];
                    let primero = tokio::time::timeout(Duration::from_secs(20), s.peek(&mut b)).await;
                    let flujo = match primero {
                        Ok(Ok(1)) if b[0] == 0x16 => match tokio::time::timeout(Duration::from_secs(20), tls.accept(s)).await {
                            Ok(Ok(t)) => {
                                CIFRADAS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(d);
                                Flujo::Cifrado(Box::new(t), d)
                            }
                            _ => return,
                        },
                        Ok(Ok(n)) if n > 0 => Flujo::Plano(s),
                        _ => return,
                    };
                    drop(permiso);
                    let _ = tx.send((flujo, d)).await;
                });
            }
        });
        Doble { rx, local }
    }
}

impl axum::serve::Listener for Doble {
    type Io = Flujo;
    type Addr = SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.rx.recv().await {
            Some(x) => x,
            // La tarea de aceptar no termina nunca; por si acaso, no devolver nada (el servidor se queda quieto).
            None => std::future::pending().await,
        }
    }
    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(self.local)
    }
}

// ---------- Capa: marcar lo cifrado y llevar las páginas a https ----------

pub async fn capa(axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<SocketAddr>, mut req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    use axum::http::{header, HeaderValue, Method, StatusCode};
    let cifrada = es_cifrada(&dir);
    if cifrada {
        req.headers_mut().insert("x-forwarded-proto", HeaderValue::from_static("https"));
    } else if !dir.ip().is_loopback() && !dir.ip().to_canonical().is_loopback() {
        // Nadie de la red puede decir que vino por https.
        req.headers_mut().remove("x-forwarded-proto");
        if huella().is_some() && (req.method() == Method::GET || req.method() == Method::HEAD) && !req.uri().path().starts_with("/api/") {
            if let Some(host) = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).filter(|h| host_valido(h)) {
                let destino = format!("https://{host}{}", req.uri().path_and_query().map(|p| p.as_str()).unwrap_or("/"));
                if let Ok(v) = HeaderValue::from_str(&destino) {
                    let mut r = axum::response::Response::new(axum::body::Body::empty());
                    *r.status_mut() = StatusCode::PERMANENT_REDIRECT;
                    r.headers_mut().insert(header::LOCATION, v);
                    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    return r;
                }
            }
        }
    }
    next.run(req).await
}

/// Un Host normal (nombre o IP, con puerto opcional): nada que permita mandar a otro sitio con caracteres raros.
fn host_valido(h: &str) -> bool {
    !h.is_empty() && h.len() <= 260 && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn llave_estable_y_certificado() {
        let d = std::env::temp_dir().join(format!("crewdeck-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let a = llave(&d).unwrap();
        let b = llave(&d).unwrap();
        assert_eq!(huella_de(&a), huella_de(&b), "la llave se guarda y se reutiliza");
        assert!(huella_de(&a).starts_with("sha256//") && huella_de(&a).len() == 8 + 44);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(d.join("tls/llave.pem")).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = rustls::crypto::ring::default_provider().install_default();
        let n: BTreeSet<String> = ["localhost", "127.0.0.1", "192.168.0.115", "crewdeck.local"].iter().map(|x| x.to_string()).collect();
        assert_eq!(crear(&a, &n).unwrap().cert.len(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hosts() {
        assert!(host_valido("192.168.0.115:8080") && host_valido("crewdeck.local") && host_valido("[fd00::1]:8080"));
        assert!(!host_valido("evil.com/@x") && !host_valido("a b") && !host_valido("") && !host_valido("x\r\nSet-Cookie: a"));
    }
}
