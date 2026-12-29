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
/// La autoridad propia de Crewdeck en PEM, para descargarla e instalarla (y quitar el «No seguro» del navegador).
static CA_PEM: OnceLock<String> = OnceLock::new();

pub fn ca_pem() -> Option<&'static str> {
    CA_PEM.get().map(|s| s.as_str())
}
static DATOS: OnceLock<std::path::PathBuf> = OnceLock::new();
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

// ---------- Autoridad propia (25-dic: instalar el certificado y quitar «No seguro») ----------
//
// Una autoridad que no cambia (`datos/tls/ca-llave.pem` y el nombre del equipo en `ca-equipo`) firma el certificado del
// panel. Se instala una vez en cada equipo o teléfono; el del panel se puede rehacer (direcciones nuevas, caducidad)
// sin volver a instalar nada. La llave del panel sigue siendo la misma: lo fijado en las apps sigue valiendo.
// Con restricciones de nombre: solo vale para direcciones de casa (IP privadas, .local, localhost y el nombre del equipo),
// así que su llave no serviría para hacerse pasar por ningún sitio de internet.

struct Autoridad {
    cert: rcgen::Certificate,
    llave: rcgen::KeyPair,
}

/// Los parámetros fijos de la autoridad: con la misma llave y el mismo equipo salen siempre iguales.
fn params_ca(llave: &rcgen::KeyPair, equipo: &str) -> Result<rcgen::CertificateParams, String> {
    use rcgen::{BasicConstraints, CidrSubnet, GeneralSubtree, IsCa, KeyUsagePurpose, NameConstraints};
    use sha2::{Digest, Sha256};
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, format!("Crewdeck · {equipo}"));
    dn.push(rcgen::DnType::OrganizationName, "Crewdeck (autoridad propia de este servidor)");
    p.distinguished_name = dn;
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    let mut sn = Sha256::digest(llave.public_key_der())[..16].to_vec();
    sn[0] &= 0x7f;
    p.serial_number = Some(rcgen::SerialNumber::from_slice(&sn));
    p.not_before = rcgen::date_time_ymd(2024, 1, 1);
    p.not_after = rcgen::date_time_ymd(2049, 12, 31);
    let mut dns: Vec<GeneralSubtree> = vec![GeneralSubtree::DnsName("local".into()), GeneralSubtree::DnsName("localhost".into())];
    if !equipo.is_empty() && equipo != "localhost" {
        dns.push(GeneralSubtree::DnsName(equipo.to_string()));
    }
    let v4 = |a: [u8; 4], m: [u8; 4]| GeneralSubtree::IpAddress(CidrSubnet::V4(a, m));
    let mut ips = vec![
        v4([10, 0, 0, 0], [255, 0, 0, 0]),
        v4([172, 16, 0, 0], [255, 240, 0, 0]),
        v4([192, 168, 0, 0], [255, 255, 0, 0]),
        v4([100, 64, 0, 0], [255, 192, 0, 0]),
        v4([127, 0, 0, 0], [255, 0, 0, 0]),
        v4([169, 254, 0, 0], [255, 255, 0, 0]),
    ];
    let mut ula = [0u8; 16];
    ula[0] = 0xfc;
    let mut ula_m = [0u8; 16];
    ula_m[0] = 0xfe;
    ips.push(GeneralSubtree::IpAddress(CidrSubnet::V6(ula, ula_m)));
    let mut lo = [0u8; 16];
    lo[15] = 1;
    ips.push(GeneralSubtree::IpAddress(CidrSubnet::V6(lo, [0xff; 16])));
    p.name_constraints = Some(NameConstraints { permitted_subtrees: [dns, ips].concat(), excluded_subtrees: vec![] });
    Ok(p)
}

/// ¿Vale el nombre o la IP para la autoridad? (lo demás no va en el certificado del panel: el navegador lo rechazaría).
fn permitido(x: &str, equipo: &str) -> bool {
    match x.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local() || (ip.octets()[0] == 100 && (ip.octets()[1] & 0xc0) == 64),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
        Err(_) => x == "localhost" || x.ends_with(".local") || x == "local" || (!equipo.is_empty() && (x == equipo || x.ends_with(&format!(".{equipo}")))),
    }
}

fn autoridad(datos: &Path) -> Result<Autoridad, String> {
    let d = datos.join("tls");
    let (r, re) = (d.join("ca-llave.pem"), d.join("ca-equipo"));
    let (llave, equipo) = match (std::fs::read_to_string(&r), std::fs::read_to_string(&re)) {
        (Ok(t), Ok(eq)) => (rcgen::KeyPair::from_pem(&t).map_err(|e| format!("La llave de la autoridad está dañada ({}): {e}", r.display()))?, eq.trim().to_string()),
        _ => {
            std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
            let k = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(|e| e.to_string())?;
            let eq = sysinfo::System::host_name().map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')).unwrap_or_default();
            escribir_600(&d.join("ca-llave.pem"), k.serialize_pem().as_bytes())?;
            std::fs::write(&re, &eq).map_err(|e| e.to_string())?;
            (k, eq)
        }
    };
    let cert = params_ca(&llave, &equipo)?.self_signed(&llave).map_err(|e| e.to_string())?;
    // El PEM que se descarga es el guardado (la firma ECDSA cambia en cada arranque; la autoridad es la misma).
    let rp = d.join("ca.crt");
    let pem = match std::fs::read_to_string(&rp) {
        Ok(p) if p.contains("BEGIN CERTIFICATE") => p,
        _ => {
            let p = cert.pem();
            std::fs::write(&rp, &p).map_err(|e| e.to_string())?;
            p
        }
    };
    let _ = CA_PEM.set(pem);
    Ok(Autoridad { cert, llave })
}

fn escribir_600(ruta: &Path, b: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = ruta.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
    f.write_all(b).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, ruta).map_err(|e| e.to_string())
}

/// Fecha civil de hoy ± días (sin depender de `time`): para la vigencia del certificado del panel.
fn fecha_desde_hoy(dias: i64) -> (i32, u8, u8) {
    let hoy = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64 / 86400).unwrap_or(0) + dias;
    // Howard Hinnant, «civil_from_days».
    let z = hoy + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let y = (yoe + era * 400 + if m <= 2 { 1 } else { 0 }) as i32;
    (y, m, d)
}

fn crear(llave: &rcgen::KeyPair, n: &BTreeSet<String>, ca: &Autoridad) -> Result<rustls::sign::CertifiedKey, String> {
    let equipo = std::fs::read_to_string(DATOS.get().map(|d| d.join("tls/ca-equipo")).unwrap_or_default()).unwrap_or_default().trim().to_string();
    let n: BTreeSet<String> = n.iter().filter(|x| permitido(x, &equipo)).cloned().collect();
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).map_err(|e| e.to_string())?;
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, "Crewdeck");
    dn.push(rcgen::DnType::OrganizationName, "Crewdeck (certificado propio de este servidor)");
    p.distinguished_name = dn;
    p.is_ca = rcgen::IsCa::ExplicitNoCa;
    p.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    p.subject_alt_names = n
        .iter()
        .filter_map(|x| match x.parse::<std::net::IpAddr>() {
            Ok(ip) => Some(rcgen::SanType::IpAddress(ip)),
            Err(_) => x.clone().try_into().ok().map(rcgen::SanType::DnsName),
        })
        .collect();
    // Firmado por la autoridad: vigencia corta (Apple no acepta más de 825 días aunque la autoridad sea propia); se rehace
    // solo antes de caducar.
    let (a, m, d) = fecha_desde_hoy(-1);
    p.not_before = rcgen::date_time_ymd(a, m, d);
    let (a, m, d) = fecha_desde_hoy(800);
    p.not_after = rcgen::date_time_ymd(a, m, d);
    let cert = p.signed_by(llave, &ca.cert, &ca.llave).map_err(|e| e.to_string())?;
    let der = rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(llave.serialize_der()));
    let firma = rustls::crypto::ring::sign::any_supported_type(&der).map_err(|e| e.to_string())?;
    Ok(rustls::sign::CertifiedKey::new(vec![cert.der().clone(), ca.cert.der().clone()], firma))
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
    let _ = DATOS.set(datos.to_path_buf());
    let ca = autoridad(datos)?;
    let mut n = nombres();
    let certs = Arc::new(Certificados { actual: RwLock::new(Arc::new(crear(&k, &n, &ca)?)) });
    let mut conf = rustls::ServerConfig::builder().with_no_client_auth().with_cert_resolver(certs.clone());
    // Solo HTTP/1.1: axum va sin HTTP/2 (con «h2» el navegador negociaría algo que el servidor no habla).
    conf.alpn_protocols = vec![b"http/1.1".to_vec()];
    let c2 = certs.clone();
    let mut hecho = std::time::Instant::now();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(600));
        let nuevos = nombres();
        // Direcciones nuevas, o cada 30 días (vigencia de 800: nunca caduca con el servidor encendido).
        if nuevos != n || hecho.elapsed() > Duration::from_secs(30 * 86400) {
            match crear(&k, &nuevos, &ca) {
                Ok(c) => {
                    *c2.actual.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(c);
                    n = nuevos;
                    hecho = std::time::Instant::now();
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

/// Saludos (aún sin TLS terminado) a la vez por IP.
const SALUDOS_POR_IP: usize = 32;
static SALUDOS: std::sync::Mutex<Option<std::collections::HashMap<std::net::IpAddr, usize>>> = std::sync::Mutex::new(None);

struct PorIp(std::net::IpAddr);

impl PorIp {
    fn tomar(ip: std::net::IpAddr) -> Option<PorIp> {
        let mut g = SALUDOS.lock().unwrap_or_else(|e| e.into_inner());
        let n = g.get_or_insert_with(Default::default).entry(ip).or_insert(0);
        if *n >= SALUDOS_POR_IP {
            return None;
        }
        *n += 1;
        Some(PorIp(ip))
    }
}

impl Drop for PorIp {
    fn drop(&mut self) {
        let mut g = SALUDOS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = g.as_mut() {
            if let Some(n) = m.get_mut(&self.0) {
                *n -= 1;
                if *n == 0 {
                    m.remove(&self.0);
                }
            }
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
                // Revisión externa (baja): una sola IP no se queda con todo el cupo de saludos a medias.
                let Some(de_ip) = PorIp::tomar(d.ip()) else { continue };
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _de_ip = de_ip;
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
        let n: BTreeSet<String> = ["localhost", "127.0.0.1", "192.168.0.33", "crewdeck.local"].iter().map(|x| x.to_string()).collect();
        let ca = autoridad(&d).unwrap();
        assert_eq!(crear(&a, &n, &ca).unwrap().cert.len(), 2);
        assert_eq!(std::fs::metadata(d.join("tls/ca-llave.pem")).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hosts() {
        assert!(host_valido("192.168.0.33:8080") && host_valido("crewdeck.local") && host_valido("[fd00::1]:8080"));
        assert!(!host_valido("evil.com/@x") && !host_valido("a b") && !host_valido("") && !host_valido("x\r\nSet-Cookie: a"));
    }
}

#[cfg(test)]
mod pruebas_ca {
    use super::*;

    #[test]
    fn fechas_y_nombres_permitidos() {
        let (a, m, d) = fecha_desde_hoy(0);
        assert!(a >= 2025 && (1..=12).contains(&m) && (1..=31).contains(&d));
        assert!(permitido("192.168.1.20", "mi-servidor") && permitido("100.64.0.30", "mi-servidor") && permitido("mi-servidor", "mi-servidor"));
        assert!(permitido("mi-servidor.local", "mi-servidor") && permitido("fd00::1", "x") && permitido("localhost", ""));
        assert!(!permitido("8.8.8.8", "mi-servidor") && !permitido("google.com", "mi-servidor") && !permitido("2001:db8::1", "x"));
    }

    #[test]
    fn la_autoridad_firma_el_del_panel() {
        let dir = std::env::temp_dir().join(format!("crewdeck-ca-{}", std::process::id()));
        let _ = rustls::crypto::ring::default_provider().install_default();
        let ca = autoridad(&dir).unwrap();
        let pem1 = ca_pem().unwrap().to_string();
        assert!(pem1.contains("BEGIN CERTIFICATE"));
        let k = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let n: BTreeSet<String> = ["localhost", "192.168.0.10", "8.8.8.8"].iter().map(|s| s.to_string()).collect();
        let c = crear(&k, &n, &ca).unwrap();
        assert_eq!(c.cert.len(), 2, "el del panel y la autoridad");
        // La misma autoridad al volver a arrancar (misma llave, mismo nombre).
        let ca2 = autoridad(&dir).unwrap();
        assert_eq!(ca.llave.public_key_der(), ca2.llave.public_key_der());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
