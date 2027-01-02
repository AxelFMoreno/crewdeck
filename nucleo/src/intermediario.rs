//! Intermediario de «Mis apps» (Plan de la fase 5, X4; origen propio por app, auditoría 2026-12): abre las apps fijadas
//! dentro del panel también por dominio y VPN, y solo pasa tráfico hacia los destinos que fijó un administrador
//! (`accesos::destino_intermediario`).
//!
//! - **Por la red de casa o la VPN (sin dominio): cada app en su propio puerto** (`puerto(e)+1 …`, uno fijo por app y
//!   guardado), así que cada una es **otro origen**: su JavaScript no puede leer ni manejar el panel ni las demás apps
//!   (ni su almacenamiento local). La sesión es solo de esa app (cookie `crewdeck_a<id>`, HttpOnly y SameSite=Strict):
//!   no sirve para la API de Crewdeck ni para otra app, y se revoca al quitar el acceso o cerrar la sesión.
//! - **Por el dominio de «Mis apps»** (túnel): un solo dominio para todas, en `/a/{id}/…` (como antes). Comparten
//!   origen; la web lo dice. Para aislarlas por dominio haría falta un subdominio por app (pendiente: DNS y certificado).
//! - El panel pide `POST /api/accesos/{id}/abrir` → `{url, aislada}`: una entrada de un solo uso (60 s).
//! - Cada conexión lleva **una** petición (HTTP/1.1, `Connection: close`) o un websocket. Se reescriben solo las
//!   cabeceras. Hacia la app: sin ninguna cookie `crewdeck_*`, sin las cookies de otras apps, y lo que cambia algo solo
//!   si viene de su propio origen (Origin y Sec-Fetch-Site). De la app: `Set-Cookie` sin `Domain=`, sin nombres de
//!   Crewdeck, y las HttpOnly guardadas con el prefijo de la app (`ca<id>_`): las cookies no se separan por puerto,
//!   y así el servidor de una app nunca recibe las de sesión de otra.

use crate::api::{error, usuario_actual, Estado, R};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// Sesión del puerto compartido (dominio de «Mis apps»).
const COOKIE: &str = "crewdeck_apps";
const COOKIE_APP: &str = "crewdeck_app";
/// Sesión de una app en su propio puerto: `crewdeck_a<id>`.
const COOKIE_UNA: &str = "crewdeck_a";
const SESION: Duration = Duration::from_secs(12 * 3600);
const ENTRADA: Duration = Duration::from_secs(60);
const MAX_CABECERA: usize = 64 * 1024;
/// Puertos para las apps: `puerto(e)+1 ..= puerto(e)+PUERTOS` (el cortafuegos abre el rango entero).
pub const PUERTOS: u16 = 100;
/// Ajuste con el puerto fijo de cada app: {"<id>": puerto}.
const AJUSTE_PUERTOS: &str = "apps_puertos";

#[derive(Clone)]
struct Sesion {
    usuario: i64,
    /// `Some(app)`: sesión de esa app en su puerto. `None`: del puerto compartido.
    app: Option<i64>,
    hasta: Instant,
    /// Huella de la sesión del panel con la que se abrió: si esa se cierra o caduca (cerrar sesión, «cerrar las otras
    /// sesiones», cambiar la contraseña), esta deja de valer (segunda auditoría 2026-12).
    panel: String,
}

struct Entrada {
    usuario: i64,
    acceso: i64,
    hasta: Instant,
    /// Para su propio puerto (no el compartido).
    propio: bool,
    panel: String,
}

/// Topes por usuario (sin ellos, repetir abrir+entrar llenaba la memoria del núcleo).
const MAX_SESIONES_USUARIO: usize = 50;
const MAX_ENTRADAS_USUARIO: usize = 20;

/// huella → sesión. Entradas: huella → entrada de un solo uso.
static SESIONES: Mutex<Option<HashMap<String, Sesion>>> = Mutex::new(None);
static ENTRADAS: Mutex<Option<HashMap<String, Entrada>>> = Mutex::new(None);
/// Entradas que sí llegaron a Crewdeck (huella → usuario, hasta cuándo se recuerda). Por el dominio de «Mis apps», si
/// Cloudflare Access corta el paso dentro de la ventana, la entrada nunca llega: así el panel lo sabe y lo explica.
static USADAS: Mutex<Option<HashMap<String, (i64, Instant)>>> = Mutex::new(None);
/// App → (su puerto, la tarea que escucha).
static ESCUCHAS: Mutex<Option<HashMap<i64, (u16, tokio::task::AbortHandle)>>> = Mutex::new(None);
/// Una sola asignación de puerto a la vez (dos «abrir» a la vez creaban dos escuchas y una quedaba huérfana).
static ASIGNANDO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Dirección donde escuchan el panel y las apps.
static IP: std::sync::OnceLock<std::net::IpAddr> = std::sync::OnceLock::new();
/// Ajuste con los puertos que alguna vez tuvo una app (no se reutilizan mientras quede rango).
const AJUSTE_USADOS: &str = "apps_puertos_usados";
/// Ajuste con las apps que recibieron un puerto que ya usó otra (la web avisa).
const AJUSTE_HEREDADOS: &str = "apps_puertos_heredados";
/// Ajuste con la clave que firma las cookies que el intermediario guarda por cada app.
const AJUSTE_CLAVE: &str = "apps_clave_cookies";

fn huella(t: &str) -> String {
    hex::encode(Sha256::digest(t.as_bytes()))
}

fn aleatorio() -> String {
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

pub fn puerto(e: &Estado) -> u16 {
    std::env::var("CREWDECK_PUERTO_APPS").ok().and_then(|p| p.parse().ok()).unwrap_or(e.0.config.puerto.wrapping_add(1))
}

// ---------- Lado del panel ----------

/// `POST /api/accesos/{id}/abrir` → `{url, aislada, heredado}` (dirección de un solo uso en el origen de las apps).
pub async fn abrir(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let panel = crate::api::huella_sesion_panel(&e, &h).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Inicia sesión"))?;
    crate::accesos::destino_intermediario(&e, id, u.id).map_err(|m| error(StatusCode::FORBIDDEN, m))?;
    let host = h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    let sin_puerto = host.rsplit_once(':').filter(|(a, _)| !a.ends_with(']') || host.starts_with('[')).map(|x| x.0.to_string()).unwrap_or(host.clone());
    let por_dominio = e.0.datos.ajuste("tunel_dominio").is_some_and(|d| !d.is_empty() && d == sin_puerto);
    let mut heredado = false;
    let base = if por_dominio {
        let apps = e.0.datos.ajuste("tunel_dominio_apps").filter(|d| !d.is_empty()).ok_or_else(|| {
            error(StatusCode::CONFLICT, "Para abrir apps por el dominio falta el dominio de «Mis apps» (Ajustes → Acceso desde fuera)")
        })?;
        format!("https://{apps}")
    } else {
        if sin_puerto.is_empty() || !sin_puerto.chars().all(|c| c.is_ascii_alphanumeric() || ".-[]:".contains(c)) {
            return Err(error(StatusCode::BAD_REQUEST, "Dirección no válida"));
        }
        // Cada app en su propio puerto: su propio origen.
        let p = asegurar_escucha(&e, id).await.map_err(|m| error(StatusCode::SERVICE_UNAVAILABLE, &m))?;
        heredado = heredados(&e).contains(&id);
        let https = h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https");
        format!("{}://{sin_puerto}:{p}", if https { "https" } else { "http" })
    };
    let c = aleatorio();
    {
        let mut g = ENTRADAS.lock().unwrap_or_else(|x| x.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        m.retain(|_, x| x.hasta > Instant::now());
        recortar(m, u.id, MAX_ENTRADAS_USUARIO, |x| x.usuario, |x| x.hasta);
        m.insert(huella(&c), Entrada { usuario: u.id, acceso: id, hasta: Instant::now() + ENTRADA, propio: !por_dominio, panel });
    }
    Ok(Json(json!({ "url": format!("{base}/_crewdeck/entrar?c={c}"), "aislada": !por_dominio, "heredado": heredado, "entrada": huella(&c) })))
}

/// `GET /api/accesos/entrada/{h}`: ¿llegó ya a Crewdeck la entrada `h` (de este usuario)?
pub async fn entrada(State(e): State<Estado>, h: HeaderMap, Path(x): Path<String>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let usada = USADAS.lock().unwrap_or_else(|x| x.into_inner()).as_mut().is_some_and(|m| {
        m.retain(|_, (_, hasta)| *hasta > Instant::now());
        m.get(&x).is_some_and(|(de, _)| *de == u.id)
    });
    let pendiente = !usada && ENTRADAS.lock().unwrap_or_else(|x| x.into_inner()).as_ref().is_some_and(|m| m.get(&x).is_some_and(|y| y.usuario == u.id && y.hasta > Instant::now()));
    Ok(Json(json!({ "usada": usada, "pendiente": pendiente })))
}

/// `/_crewdeck/volver?a=<id>` en el puerto compartido: tras pasar Cloudflare Access a pantalla completa, de vuelta a la
/// app en el panel. El destino es siempre el dominio del panel (no sirve para redirigir a otro sitio).
fn volver(e: &Estado, ruta: &str) -> Option<String> {
    volver_a(e.0.datos.ajuste("tunel_dominio"), ruta)
}

fn volver_a(panel: Option<String>, ruta: &str) -> Option<String> {
    let id = ruta.strip_prefix("/_crewdeck/volver?a=")?;
    let id = id.split('&').next().filter(|x| !x.is_empty() && x.len() <= 12 && x.chars().all(|c| c.is_ascii_digit()))?;
    let panel = panel.filter(|d| crate::tunel::dominio_valido(d))?;
    Some(format!("https://{panel}/#/app/{id}"))
}

/// Deja sitio para una más de este usuario: si ya tiene `max`, fuera las que caducan antes.
fn recortar<T>(m: &mut HashMap<String, T>, usuario: i64, max: usize, de: impl Fn(&T) -> i64, hasta: impl Fn(&T) -> Instant) {
    let mut suyas: Vec<(Instant, String)> = m.iter().filter(|(_, x)| de(x) == usuario).map(|(k, x)| (hasta(x), k.clone())).collect();
    if suyas.len() < max {
        return;
    }
    suyas.sort();
    let sobran = suyas.len() + 1 - max;
    for (_, k) in suyas.into_iter().take(sobran) {
        m.remove(&k);
    }
}

/// `POST /api/accesos/{id}/sesiones/cerrar` (administrador): cierra todas las sesiones abiertas de esa app.
pub async fn cerrar_sesiones(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    crate::api::admin(&e, &h)?;
    let n = olvidar_sesiones_app(id);
    Ok(Json(json!({ "cerradas": n })))
}

/// Al cerrar sesión, cambiar la contraseña o quitar un usuario: fuera sus sesiones de apps.
pub(crate) fn olvidar_usuario(usuario: i64) {
    olvidar_usuario_salvo(usuario, None);
}

/// «Cerrar las otras sesiones»: fuera las sesiones de apps de ese usuario salvo las nacidas de la sesión `panel`.
pub(crate) fn olvidar_usuario_salvo(usuario: i64, panel: Option<&str>) {
    if let Some(m) = SESIONES.lock().unwrap_or_else(|x| x.into_inner()).as_mut() {
        m.retain(|_, x| x.usuario != usuario || panel.is_some_and(|p| p == x.panel));
    }
    if let Some(m) = ENTRADAS.lock().unwrap_or_else(|x| x.into_inner()).as_mut() {
        m.retain(|_, x| x.usuario != usuario || panel.is_some_and(|p| p == x.panel));
    }
}

fn olvidar_sesiones_app(app: i64) -> usize {
    let mut g = SESIONES.lock().unwrap_or_else(|x| x.into_inner());
    let Some(m) = g.as_mut() else { return 0 };
    let antes = m.len();
    m.retain(|_, x| x.app != Some(app));
    antes - m.len()
}

/// Al quitar un acceso de «Mis apps» o cambiar su dirección: fuera sus sesiones, sus entradas y su puerto. El puerto
/// no se le da a otra mientras quede rango (el navegador guarda por origen su almacenamiento local, y la siguiente lo
/// heredaría), y las cookies que guardó van firmadas con su puerto: con el nuevo ya no valen.
pub(crate) fn olvidar_app(e: &Estado, app: i64) {
    olvidar_sesiones_app(app);
    olvidar_protegidas(e, app);
    if let Some(m) = ENTRADAS.lock().unwrap_or_else(|x| x.into_inner()).as_mut() {
        m.retain(|_, x| x.acceso != app);
    }
    if let Some((_, t)) = ESCUCHAS.lock().unwrap_or_else(|x| x.into_inner()).as_mut().and_then(|m| m.remove(&app)) {
        t.abort();
    }
    let mut mapa = puertos_guardados(e);
    if let Some(p) = mapa.remove(&app) {
        let mut u = usados(e);
        u.insert(p);
        guardar_lista(e, AJUSTE_USADOS, &u);
        guardar_puertos(e, &mapa);
    }
    let mut h = heredados(e);
    if h.remove(&app) {
        guardar_lista(e, AJUSTE_HEREDADOS, &h);
    }
}

fn puertos_guardados(e: &Estado) -> HashMap<i64, u16> {
    e.0.datos
        .ajuste(AJUSTE_PUERTOS)
        .and_then(|s| serde_json::from_str::<HashMap<String, u16>>(&s).ok())
        .map(|m| m.into_iter().filter_map(|(k, v)| Some((k.parse().ok()?, v))).collect())
        .unwrap_or_default()
}

fn guardar_puertos(e: &Estado, m: &HashMap<i64, u16>) {
    let v: HashMap<String, u16> = m.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    let _ = e.0.datos.poner_ajuste(AJUSTE_PUERTOS, &serde_json::to_string(&v).unwrap_or_default());
}

fn lista<T: serde::de::DeserializeOwned + std::hash::Hash + Eq>(e: &Estado, clave: &str) -> std::collections::HashSet<T> {
    e.0.datos.ajuste(clave).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn guardar_lista<T: serde::Serialize + Ord + Clone>(e: &Estado, clave: &str, v: &std::collections::HashSet<T>) {
    let mut x: Vec<T> = v.iter().cloned().collect();
    x.sort();
    let _ = e.0.datos.poner_ajuste(clave, &serde_json::to_string(&x).unwrap_or_default());
}

/// Puertos que alguna vez tuvo una app (también los que tienen ahora).
fn usados(e: &Estado) -> std::collections::HashSet<u16> {
    let mut u: std::collections::HashSet<u16> = lista(e, AJUSTE_USADOS);
    u.extend(puertos_guardados(e).values().copied());
    u
}

fn heredados(e: &Estado) -> std::collections::HashSet<i64> {
    lista(e, AJUSTE_HEREDADOS)
}

/// Orden en que se prueban los puertos para una app sin puerto: primero los que nunca tuvo nadie; solo si no queda
/// ninguno, los que tuvo una app ya quitada (`true`: heredado). Nunca los que tiene otra app.
fn orden_puertos(base: u16, ocupados: &std::collections::HashSet<u16>, usados: &std::collections::HashSet<u16>) -> Vec<(u16, bool)> {
    let rango: Vec<u16> = (1..=PUERTOS).filter_map(|i| base.checked_add(i)).filter(|p| !ocupados.contains(p)).collect();
    let mut v: Vec<(u16, bool)> = rango.iter().filter(|p| !usados.contains(p)).map(|p| (*p, false)).collect();
    v.extend(rango.iter().filter(|p| usados.contains(p)).map(|p| (*p, true)));
    v
}

/// El puerto de la app, escuchando: el que ya tenía (si se puede usar) o uno nuevo (ver `orden_puertos`).
async fn asegurar_escucha(e: &Estado, app: i64) -> Result<u16, String> {
    let _turno = ASIGNANDO.lock().await;
    if let Some((p, t)) = ESCUCHAS.lock().unwrap_or_else(|x| x.into_inner()).as_ref().and_then(|m| m.get(&app).cloned()) {
        if !t.is_finished() {
            return Ok(p);
        }
    }
    let ip = *IP.get().ok_or("«Mis apps» aún no está en marcha")?;
    let base = puerto(e);
    let mut mapa = puertos_guardados(e);
    let suyo = mapa.get(&app).copied();
    let ocupados: std::collections::HashSet<u16> = mapa.iter().filter(|(k, _)| **k != app).map(|(_, v)| *v).chain(suyo).collect();
    let mut candidatos: Vec<(u16, bool)> = suyo.map(|p| (p, false)).into_iter().collect();
    candidatos.extend(orden_puertos(base, &ocupados, &usados(e)));
    for (p, heredado) in candidatos {
        let Ok(l) = TcpListener::bind(SocketAddr::new(ip, p)).await else { continue };
        let t = tokio::spawn(escuchar(e.clone(), l, Some(app)));
        ESCUCHAS.lock().unwrap_or_else(|x| x.into_inner()).get_or_insert_with(HashMap::new).insert(app, (p, t.abort_handle()));
        if suyo != Some(p) {
            // Puerto nuevo: las sesiones de antes eran de otro origen.
            olvidar_sesiones_app(app);
            let mut u = usados(e);
            u.insert(p);
            guardar_lista(e, AJUSTE_USADOS, &u);
            mapa.insert(app, p);
            guardar_puertos(e, &mapa);
            let mut h = heredados(e);
            if (heredado && h.insert(app)) | (!heredado && h.remove(&app)) {
                guardar_lista(e, AJUSTE_HEREDADOS, &h);
            }
        }
        return Ok(p);
    }
    Err(format!("No queda ningún puerto libre para «Mis apps» ({}–{})", base.saturating_add(1), base.saturating_add(PUERTOS)))
}

// ---------- El intermediario ----------

pub fn arrancar(e: Estado, ip: std::net::IpAddr) {
    let _ = IP.set(ip);
    let p = puerto(&e);
    let e2 = e.clone();
    tokio::spawn(async move {
        match TcpListener::bind(SocketAddr::new(ip, p)).await {
            Ok(l) => escuchar(e2, l, None).await,
            Err(x) => eprintln!("«Mis apps»: no se pudo usar el puerto {p}: {x}"),
        }
    });
    // Las apps que ya tenían puerto vuelven a escuchar en el mismo (las que ya no existen, fuera).
    tokio::spawn(async move {
        let mut mapa = puertos_guardados(&e);
        let antes = mapa.len();
        mapa.retain(|id, _| e.0.datos.c().query_row("SELECT 1 FROM accesos WHERE id=?1", [*id], |_| Ok(())).is_ok());
        if mapa.len() != antes {
            guardar_puertos(&e, &mapa);
        }
        for id in mapa.keys().copied().collect::<Vec<_>>() {
            if let Err(m) = asegurar_escucha(&e, id).await {
                eprintln!("«Mis apps»: {m}");
            }
        }
        // Con el cortafuegos activo, el rango de puertos de las apps abierto (instalaciones de antes: solo uno).
        if !crate::plataforma::es_android() && crate::ayudante::disponible() {
            let a = json!({ "puerto_crewdeck": e.0.config.puerto, "puerto_apps": p, "puertos_apps": PUERTOS });
            if let Err(m) = crate::ayudante::pedir("cf_apps", a, Duration::from_secs(60)).await {
                if !m.contains("ufw") {
                    eprintln!("«Mis apps»: no se pudo abrir su rango de puertos en el cortafuegos: {m}");
                }
            }
        }
    });
}

/// Topes de conexiones a la vez, compartidos por todos los puertos de «Mis apps» (antes eran por puerto: con 100
/// apps, 100 veces más por IP).
static TOTAL: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONEXIONES)));
static POR_IP: std::sync::LazyLock<Mutex<HashMap<std::net::IpAddr, usize>>> = std::sync::LazyLock::new(Default::default);

/// Acepta conexiones en un puerto: el compartido (`app` = None) o el de una app.
async fn escuchar(e: Estado, l: TcpListener, app: Option<i64>) {
    // Tope de conexiones a la vez (en total y por IP): el puerto es del mismo proceso que el panel y, sin tope,
    // miles de conexiones lentas agotarían los descriptores (auditoría 2026-12).
    loop {
        let Ok((s, desde)) = l.accept().await else { continue };
        let Ok(permiso) = TOTAL.clone().try_acquire_owned() else { continue };
        let ip = grupo_ip(desde.ip());
        {
            let mut m = POR_IP.lock().unwrap_or_else(|x| x.into_inner());
            let n = m.entry(ip).or_insert(0);
            if *n >= MAX_CONEXIONES_IP {
                continue;
            }
            *n += 1;
        }
        let e = e.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(Duration::from_secs(4 * 3600), atender_conexion(e, s, desde, app)).await;
            let mut m = POR_IP.lock().unwrap_or_else(|x| x.into_inner());
            if let Some(n) = m.get_mut(&ip) {
                *n -= 1;
                if *n == 0 {
                    m.remove(&ip);
                }
            }
            drop(permiso);
        });
    }
}

/// Las IPv6 cuentan por /64 (lo que suele tener una sola casa o un solo servidor): si no, cada dirección del bloque
/// tendría su propio tope por IP (segunda auditoría).
fn grupo_ip(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip.to_canonical() {
        std::net::IpAddr::V6(a) => {
            let s = a.segments();
            std::net::IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        v4 => v4,
    }
}

struct Peticion {
    metodo: String,
    ruta: String,
    version: String,
    cabeceras: Vec<(String, String)>,
    resto: Vec<u8>,
}

impl Peticion {
    fn cab(&self, k: &str) -> Option<&str> {
        self.cabeceras.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str())
    }
    fn cookie(&self, k: &str) -> Option<String> {
        self.cabeceras.iter().filter(|(n, _)| n.eq_ignore_ascii_case("cookie")).flat_map(|(_, v)| v.split(';')).find_map(|p| {
            let (a, b) = p.trim().split_once('=')?;
            (a == k).then(|| b.to_string())
        })
    }
}

/// Conexiones a la vez en el puerto de «Mis apps», en total y desde una misma IP (o /64). Cada una usa dos
/// descriptores (la del navegador y la de la app): 2 × 1024 queda muy por debajo de `LimitNOFILE=65536` de
/// crewdeck.service, y el panel sigue teniendo de sobra para la base de datos y sus propias conexiones.
const MAX_CONEXIONES: usize = 1024;
const MAX_CONEXIONES_IP: usize = 128;
/// Tiempo total para recibir la cabecera (no por lectura: un byte cada 29 s no la mantiene abierta).
const PLAZO_CABECERA: Duration = Duration::from_secs(20);

/// La conexión con la app: TCP o TLS.
trait Flujo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Flujo for T {}

/// Acepta el certificado de la app sin comprobarlo (ver `atender_conexion`), pero sí la firma del apretón de manos.
#[derive(Debug)]
struct SinVerificar(std::sync::Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for SinVerificar {
    fn verify_server_cert(&self, _: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &rustls::pki_types::CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &rustls::pki_types::CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.0.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

async fn tls_hacia_app(tcp: TcpStream, host: &str) -> Option<tokio_rustls::client::TlsStream<TcpStream>> {
    let proveedor = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(proveedor.clone())
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(std::sync::Arc::new(SinVerificar(proveedor)))
        .with_no_client_auth();
    let nombre = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => rustls::pki_types::ServerName::IpAddress(ip.into()),
        Err(_) => rustls::pki_types::ServerName::try_from(host.to_string()).ok()?,
    };
    let c = tokio_rustls::TlsConnector::from(std::sync::Arc::new(cfg));
    tokio::time::timeout(Duration::from_secs(8), c.connect(nombre, tcp)).await.ok()?.ok()
}

async fn leer_cabecera<S: AsyncRead + Unpin>(s: &mut S, plazo: Duration) -> Option<(Vec<u8>, Vec<u8>)> {
    let fin = tokio::time::Instant::now() + plazo;
    let mut b = Vec::with_capacity(4096);
    let mut tmp = [0u8; 8192];
    loop {
        let n = tokio::time::timeout_at(fin, s.read(&mut tmp)).await.ok()?.ok()?;
        if n == 0 {
            return None;
        }
        b.extend_from_slice(&tmp[..n]);
        if let Some(i) = b.windows(4).position(|w| w == b"\r\n\r\n") {
            let resto = b.split_off(i + 4);
            return Some((b, resto));
        }
        if b.len() > MAX_CABECERA {
            return None;
        }
    }
}

fn analizar(cab: &[u8], resto: Vec<u8>) -> Option<Peticion> {
    let t = std::str::from_utf8(cab).ok()?;
    let mut l = t.split("\r\n");
    let mut p = l.next()?.splitn(3, ' ');
    let (metodo, ruta, version) = (p.next()?.to_string(), p.next()?.to_string(), p.next()?.to_string());
    if !ruta.starts_with('/') || !version.starts_with("HTTP/1.") || !metodo.chars().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    let cabeceras = l.filter(|x| !x.is_empty()).filter_map(|x| x.split_once(':').map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))).collect();
    Some(Peticion { metodo, ruta, version, cabeceras, resto })
}

async fn responder<S: AsyncWrite + Unpin>(s: &mut S, codigo: &str, extra: &[(&str, String)], cuerpo: &str) {
    let mut r = format!("HTTP/1.1 {codigo}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n", cuerpo.len());
    for (k, v) in extra {
        r.push_str(&format!("{k}: {v}\r\n"));
    }
    r.push_str("\r\n");
    r.push_str(cuerpo);
    let _ = s.write_all(r.as_bytes()).await;
    let _ = s.shutdown().await;
}

fn pagina(titulo: &str, texto: &str) -> String {
    format!(
        "<!doctype html><html lang=\"es\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{titulo}</title>\
         <body style=\"font-family:system-ui,sans-serif;background:#1f1a17;color:#f5ece4;display:grid;place-items:center;min-height:90vh;margin:0\">\
         <div style=\"max-width:28rem;padding:2rem;text-align:center\"><h1 style=\"font-size:1.3rem;color:#e08a5b\">{titulo}</h1><p>{texto}</p></div>"
    )
}

/// `/a/{id}/resto` → (id, `/resto`)
fn app_de_ruta(r: &str) -> Option<(i64, String)> {
    let x = r.strip_prefix("/a/")?;
    let (id, resto) = match x.find(['/', '?']) {
        Some(i) => (&x[..i], &x[i..]),
        None => (x, ""),
    };
    let id = id.parse::<i64>().ok()?;
    let resto = if resto.is_empty() { "/".to_string() } else if resto.starts_with('?') { format!("/{resto}") } else { resto.to_string() };
    Some((id, resto))
}

fn es_documento(p: &Peticion) -> bool {
    matches!(p.cab("sec-fetch-dest"), Some("document") | Some("iframe")) && p.metodo == "GET"
}

/// `__Host-`/`__Secure-` (sin distinguir mayúsculas, como el navegador) → (prefijo especial, resto).
fn especial(n: &str) -> (&str, &str) {
    for p in ["__host-", "__secure-"] {
        if n.get(..p.len()).is_some_and(|x| x.eq_ignore_ascii_case(p)) {
            return n.split_at(p.len());
        }
    }
    ("", n)
}

/// ¿Es una cookie de Crewdeck o una de las que guarda el intermediario para las apps (`ca<n>_…`)?
fn nombre_reservado(n: &str) -> bool {
    especial(n).1.starts_with("crewdeck_") || guardada(n).is_some()
}

/// Nombre guardado de una cookie de la app `<n>` → (n, nombre de la app). El prefijo de la app va detrás del
/// especial, que el navegador exige al principio: `__Host-ca3_x` ↔ `__Host-x`; `ca3_sid` ↔ `sid`; `ca3___s` ↔ `__s`.
fn guardada(n: &str) -> Option<(i64, String)> {
    let (esp, resto) = especial(n);
    let x = resto.strip_prefix("ca")?;
    let (num, r) = x.split_once('_')?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((num.parse().ok()?, format!("{esp}{r}")))
}

/// Firma de lo que el intermediario guarda en el navegador para una app: va ligada a la app, a su puerto (si cambia
/// la dirección del acceso o el puerto, ya no vale) y al usuario de Crewdeck (otra app, u otra persona, no puede
/// plantar una cookie de sesión suya: «fijación de sesión»).
struct Firma<'a> {
    clave: &'a [u8],
    app: i64,
    puerto: u16,
    usuario: i64,
    /// Nombres que esta app pone como HttpOnly (o `__*`): sin prefijo nunca son suyas (las planta otra app).
    protegidas: &'a std::collections::HashSet<String>,
}

/// App → nombres de cookie que guarda el intermediario por ella (aprendidos de sus `Set-Cookie`; también en un ajuste).
static PROTEGIDAS: Mutex<Option<HashMap<i64, std::collections::HashSet<String>>>> = Mutex::new(None);
const AJUSTE_PROTEGIDAS: &str = "apps_cookies_protegidas";

fn protegidas(e: &Estado, app: i64) -> std::collections::HashSet<String> {
    let mut g = PROTEGIDAS.lock().unwrap_or_else(|x| x.into_inner());
    let m = g.get_or_insert_with(|| e.0.datos.ajuste(AJUSTE_PROTEGIDAS).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default());
    m.get(&app).cloned().unwrap_or_default()
}

/// Anota los nombres que la app guarda con prefijo (HttpOnly o `__*`), para descartar las copias plantadas sin él.
fn anotar_protegidas(e: &Estado, app: i64, cab: &str) {
    let nuevos: Vec<String> = cab
        .split("\r\n")
        .filter_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("set-cookie")).map(|x| x.1.trim()))
        .filter(|v| v.split(';').skip(1).any(|a| a.trim().eq_ignore_ascii_case("httponly")) || v.starts_with("__"))
        .filter_map(|v| v.split(';').next()?.split_once('=').map(|x| x.0.trim().to_string()))
        .filter(|n| !n.is_empty() && n.len() <= 200 && !nombre_reservado(n))
        .collect();
    if nuevos.is_empty() {
        return;
    }
    let mut g = PROTEGIDAS.lock().unwrap_or_else(|x| x.into_inner());
    let m = g.get_or_insert_with(|| e.0.datos.ajuste(AJUSTE_PROTEGIDAS).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default());
    let c = m.entry(app).or_default();
    if c.len() < 200 && nuevos.iter().any(|n| !c.contains(n)) {
        c.extend(nuevos);
        let _ = e.0.datos.poner_ajuste(AJUSTE_PROTEGIDAS, &serde_json::to_string(m).unwrap_or_default());
    }
}

fn olvidar_protegidas(e: &Estado, app: i64) {
    let mut g = PROTEGIDAS.lock().unwrap_or_else(|x| x.into_inner());
    let m = g.get_or_insert_with(|| e.0.datos.ajuste(AJUSTE_PROTEGIDAS).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default());
    if m.remove(&app).is_some() {
        let _ = e.0.datos.poner_ajuste(AJUSTE_PROTEGIDAS, &serde_json::to_string(m).unwrap_or_default());
    }
}

impl Firma<'_> {
    fn mac(&self, nombre: &str, valor: &str) -> hmac::Hmac<Sha256> {
        use hmac::Mac;
        let mut m = <hmac::Hmac<Sha256> as Mac>::new_from_slice(self.clave).expect("hmac");
        m.update(format!("ca\0{}\0{}\0{}\0{nombre}\0{valor}", self.app, self.puerto, self.usuario).as_bytes());
        m
    }
    fn firmar(&self, nombre: &str, valor: &str) -> String {
        use hmac::Mac;
        hex::encode(&self.mac(nombre, valor).finalize().into_bytes()[..16])
    }
    /// `valor.firma` → valor, si la firma es buena.
    fn comprobar<'v>(&self, nombre: &str, v: &'v str) -> Option<&'v str> {
        use hmac::Mac;
        let (valor, f) = v.rsplit_once('.')?;
        let f = hex::decode(f).ok().filter(|f| f.len() == 16)?;
        self.mac(nombre, valor).verify_truncated_left(&f).ok().map(|_| valor)
    }
}

/// La clave de las firmas (se crea la primera vez y se guarda en los ajustes).
fn clave_cookies(e: &Estado) -> Vec<u8> {
    static CLAVE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    CLAVE
        .get_or_init(|| {
            if let Some(k) = e.0.datos.ajuste(AJUSTE_CLAVE).and_then(|k| hex::decode(k).ok()).filter(|k| k.len() == 32) {
                return k;
            }
            let k = aleatorio();
            let _ = e.0.datos.poner_ajuste(AJUSTE_CLAVE, &k);
            hex::decode(k).unwrap_or_default()
        })
        .clone()
}

/// Las cookies que llegan a la app. Nunca las de Crewdeck. En su propio puerto (`firma`): las suyas guardadas con
/// prefijo y con una firma buena vuelven a su nombre; las de otras apps, las mal firmadas (plantadas) y toda `__*`
/// sin guardar se quedan fuera, y una sin prefijo con el nombre de una suya también (mejor sin sesión que con una
/// ajena).
fn cookies_hacia_app(valores: &[&str], firma: Option<&Firma>) -> Option<String> {
    let pares: Vec<(&str, &str)> = valores.iter().flat_map(|v| v.split(';')).filter_map(|p| p.trim().split_once('=')).collect();
    let mut o: Vec<String> = Vec::new();
    let mut suyas: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut sueltas: Vec<(&str, &str)> = Vec::new();
    for (n, v) in &pares {
        if especial(n).1.starts_with("crewdeck_") {
            continue;
        }
        let Some(f) = firma else {
            o.push(format!("{n}={v}"));
            continue;
        };
        match guardada(n) {
            Some((a, original)) if a == f.app => {
                if let Some(valor) = f.comprobar(&original, v) {
                    o.push(format!("{original}={valor}"));
                    suyas.insert(original);
                }
            }
            Some(_) => {}
            None if n.starts_with("__") => {}
            None => sueltas.push((n, v)),
        }
    }
    for (n, v) in sueltas {
        if !suyas.contains(n) && !firma.is_some_and(|f| f.protegidas.contains(n)) {
            o.push(format!("{n}={v}"));
        }
    }
    (!o.is_empty()).then(|| o.join("; "))
}

/// Una `Set-Cookie` de la app: sin `Domain=` (que no salga a otros nombres), sin nombres reservados y, en su propio
/// puerto, las HttpOnly y las `__*` guardadas con el prefijo de la app y firmadas (su JavaScript no ve las HttpOnly,
/// así que no se nota).
fn set_cookie_de_app(v: &str, firma: Option<&Firma>) -> Option<String> {
    let mut partes = v.split(';').map(str::trim);
    let (nombre, valor) = partes.next()?.split_once('=')?;
    let (nombre, valor) = (nombre.trim(), valor.trim());
    if nombre.is_empty() || nombre_reservado(nombre) {
        return None;
    }
    let attrs: Vec<&str> = partes.filter(|a| !a.is_empty() && !a.to_ascii_lowercase().starts_with("domain")).collect();
    let httponly = attrs.iter().any(|a| a.eq_ignore_ascii_case("httponly"));
    let (nombre, valor) = match firma {
        Some(f) if httponly || nombre.starts_with("__") => {
            let (esp, resto) = especial(nombre);
            (format!("{esp}ca{}_{resto}", f.app), format!("{valor}.{}", f.firmar(nombre, valor)))
        }
        _ => (nombre.to_string(), valor.to_string()),
    };
    let mut o = format!("{nombre}={valor}");
    for a in attrs {
        o.push_str("; ");
        o.push_str(a);
    }
    Some(o)
}

/// Cabeceras que borran la cookie `nombre` en cada ruta que lleva a `ruta` (con y sin `Domain`): así se van las que
/// otra app plantó con otra `Path` o `Domain` para dejar a la persona fuera («cookie tossing»).
pub(crate) fn borrar_cookie_en_rutas(nombre: &str, ruta: &str, host: &str) -> Vec<String> {
    let ruta = ruta.split(['?', '#']).next().unwrap_or("/");
    let mut rutas = vec!["/".to_string()];
    let mut acc = String::new();
    for seg in ruta.split('/').filter(|x| !x.is_empty()).take(8) {
        acc.push('/');
        acc.push_str(seg);
        rutas.push(acc.clone());
        rutas.push(format!("{acc}/"));
    }
    let host = host.rsplit_once(':').filter(|(a, _)| !a.ends_with(']') || host.starts_with('[')).map(|x| x.0).unwrap_or(host);
    let dominio_ok = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c));
    let mut v = Vec::new();
    for r in rutas {
        v.push(format!("{nombre}=; Path={r}; Max-Age=0"));
        if dominio_ok {
            v.push(format!("{nombre}=; Path={r}; Domain={host}; Max-Age=0"));
        }
    }
    v
}

/// ¿Viene de su propio origen? (Para lo que cambia algo: otro puerto del mismo equipo es «same-site», no basta.)
fn de_su_origen(p: &Peticion) -> bool {
    let host = p.cab("host").unwrap_or("");
    let sitio_ok = !matches!(p.cab("sec-fetch-site"), Some("same-site") | Some("cross-site"));
    let origen_ok = p.cab("origin").is_none_or(|o| o.split_once("://").is_some_and(|(_, r)| r.eq_ignore_ascii_case(host)));
    sitio_ok && origen_ok
}

/// La conexión del puerto: si empieza con un saludo TLS, cifrada con el certificado del panel (el panel va por https
/// y el navegador no deja meter una ventana http dentro de una página https); si no, HTTP normal (túnel de Cloudflare,
/// panel sin HTTPS).
async fn atender_conexion(e: Estado, s: TcpStream, desde: SocketAddr, app: Option<i64>) {
    let mi_puerto = s.local_addr().map(|a| a.port()).unwrap_or(0);
    let mut b = [0u8; 1];
    let tls = match tokio::time::timeout(PLAZO_CABECERA, s.peek(&mut b)).await {
        Ok(Ok(1)) => b[0] == 0x16,
        _ => return,
    };
    match crate::tls::aceptador().filter(|_| tls) {
        Some(a) => {
            if let Ok(Ok(t)) = tokio::time::timeout(PLAZO_CABECERA, a.accept(s)).await {
                atender(e, t, desde, app, true, mi_puerto).await;
            }
        }
        None => atender(e, s, desde, app, false, mi_puerto).await,
    }
}

async fn atender<S: AsyncRead + AsyncWrite + Unpin>(e: Estado, mut s: S, _desde: SocketAddr, app: Option<i64>, cifrado: bool, mi_puerto: u16) {
    let Some((cab, resto)) = leer_cabecera(&mut s, PLAZO_CABECERA).await else { return };
    let Some(p) = analizar(&cab, resto) else {
        responder(&mut s, "400 Bad Request", &[], "").await;
        return;
    };
    let https = cifrado || p.cab("x-forwarded-proto") == Some("https");
    let nombre_cookie = match app {
        Some(id) => format!("{COOKIE_UNA}{id}"),
        None => COOKIE.to_string(),
    };
    if app.is_none() && p.ruta.starts_with("/_crewdeck/volver") {
        match volver(&e, &p.ruta) {
            Some(d) => responder(&mut s, "303 See Other", &[("Location", d)], "").await,
            None => responder(&mut s, "404 Not Found", &[], &pagina("No existe", "Vuelve a abrir la app desde el menú de Crewdeck.")).await,
        }
        return;
    }
    // Entrada desde el panel (solo vale en el puerto para el que se pidió).
    if let Some(q) = p.ruta.strip_prefix("/_crewdeck/entrar?c=") {
        let c = q.split('&').next().unwrap_or("");
        let x = ENTRADAS
            .lock()
            .unwrap_or_else(|x| x.into_inner())
            .as_mut()
            .and_then(|m| m.remove(&huella(c)))
            .filter(|x| x.hasta > Instant::now() && x.propio == app.is_some() && app.is_none_or(|id| id == x.acceso));
        let Some(Entrada { usuario, acceso, panel, .. }) = x else {
            responder(&mut s, "403 Forbidden", &[], &pagina("Entrada caducada", "Vuelve a abrir la app desde el menú de Crewdeck.")).await;
            return;
        };
        {
            let mut g = USADAS.lock().unwrap_or_else(|x| x.into_inner());
            let m = g.get_or_insert_with(HashMap::new);
            m.retain(|_, (_, hasta)| *hasta > Instant::now());
            m.insert(huella(c), (usuario, Instant::now() + ENTRADA));
        }
        let t = aleatorio();
        {
            let mut g = SESIONES.lock().unwrap_or_else(|x| x.into_inner());
            let m = g.get_or_insert_with(HashMap::new);
            m.retain(|_, x| x.hasta > Instant::now());
            recortar(m, usuario, MAX_SESIONES_USUARIO, |x| x.usuario, |x| x.hasta);
            m.insert(huella(&t), Sesion { usuario, app, hasta: Instant::now() + SESION, panel });
        }
        let ruta = crate::accesos::destino_intermediario(&e, acceso, usuario).map(|d| d.3).unwrap_or_else(|_| "/".into());
        let ruta = if ruta.starts_with('/') { ruta } else { format!("/{ruta}") };
        let seg = if https { "; Secure" } else { "" };
        let (destino, cookie) = match app {
            // Strict: el panel y la app son del mismo sitio (mismo equipo), así que va también dentro de la ventana.
            Some(_) => (ruta, format!("{nombre_cookie}={t}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{seg}", SESION.as_secs())),
            None => (format!("/a/{acceso}{ruta}"), format!("{COOKIE}={t}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{seg}", SESION.as_secs())),
        };
        responder(&mut s, "303 See Other", &[("Location", destino), ("Set-Cookie", cookie)], "").await;
        return;
    }
    // Sesión: la de este puerto, solo si es de esta app (o del puerto compartido) y si la sesión del panel con la que
    // se abrió sigue viva. Si llegan varias con ese nombre (otra app plantó alguna), vale solo si una sola es buena.
    let todas: Vec<String> = p
        .cabeceras
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, v)| v.split(';'))
        .filter_map(|x| x.trim().split_once('=').filter(|(a, _)| *a == nombre_cookie).map(|(_, b)| b.to_string()))
        .collect();
    let buenas: Vec<String> = todas.iter().map(|t| huella(t)).filter(|h| sesion_viva(&e, h, app).is_some()).collect();
    let usuario = if buenas.len() == 1 { sesion_viva(&e, &buenas[0], app) } else { None };
    let Some(usuario) = usuario else {
        // Dos buenas o alguna plantada sin ninguna buena: fuera las de todas las rutas que llevan aquí.
        let extra: Vec<(&str, String)> = if todas.len() > 1 {
            borrar_cookie_en_rutas(&nombre_cookie, &p.ruta, p.cab("host").unwrap_or("")).into_iter().map(|c| ("Set-Cookie", c)).collect()
        } else {
            vec![]
        };
        responder(&mut s, "401 Unauthorized", &extra, &pagina("Abre la app desde Crewdeck", "Esta dirección solo funciona al abrir una app desde «Mis apps» en el menú de Crewdeck.")).await;
        return;
    };
    let sesion = buenas.into_iter().next().unwrap_or_default();
    // Lo que cambia algo, solo desde su propio origen (ni el panel, ni otra app, ni otro sitio).
    let cambia = !matches!(p.metodo.as_str(), "GET" | "HEAD" | "OPTIONS") || p.cab("upgrade").is_some();
    let mismo = de_su_origen(&p);
    if cambia && !mismo {
        responder(&mut s, "403 Forbidden", &[], &pagina("Petición rechazada", "Esta petición viene de otro origen.")).await;
        return;
    }
    // ¿Qué app? En su puerto, esa. En el compartido, por la ruta o la última abierta (rutas absolutas de la app).
    let (acceso, resto, prefijada) = match app {
        Some(id) => (id, p.ruta.clone(), true),
        None => match app_de_ruta(&p.ruta) {
            Some((id, r)) => (id, r, true),
            None => match p.cookie(COOKIE_APP).and_then(|x| x.parse::<i64>().ok()) {
                Some(id) => (id, p.ruta.clone(), false),
                None => {
                    responder(&mut s, "404 Not Found", &[], &pagina("No encontrado", "Vuelve a abrir la app desde el menú de Crewdeck.")).await;
                    return;
                }
            },
        },
    };
    // Una página de la app pedida sin el prefijo: que la barra de direcciones lo lleve (así las siguientes rutas relativas funcionan).
    if !prefijada && es_documento(&p) {
        responder(&mut s, "307 Temporary Redirect", &[("Location", format!("/a/{acceso}{}", p.ruta))], "").await;
        return;
    }
    // La ruta del acceso es solo su página de inicio (la entrada lleva ahí); el resto va tal cual.
    let (nombre, host, puerto_app, _inicio, seguro) = match crate::accesos::destino_intermediario(&e, acceso, usuario) {
        Ok(d) => d,
        Err(m) => {
            responder(&mut s, "403 Forbidden", &[], &pagina("No disponible", m)).await;
            return;
        }
    };
    // Solo destinos de casa o de este equipo (también tras resolver el nombre).
    let destino = match tokio::net::lookup_host((host.as_str(), puerto_app)).await.ok().and_then(|mut x| x.find(|a| match a.ip() {
        std::net::IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        std::net::IpAddr::V6(ip) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00,
    })) {
        Some(d) => d,
        None => {
            responder(&mut s, "502 Bad Gateway", &[], &pagina(&nombre, "La dirección de esta app no es de la red de casa.")).await;
            return;
        }
    };
    let tcp = match tokio::time::timeout(Duration::from_secs(8), TcpStream::connect(destino)).await {
        Ok(Ok(u)) => u,
        _ => {
            responder(&mut s, "502 Bad Gateway", &[], &pagina(&nombre, "La app no responde. ¿Está encendido su contenedor?")).await;
            return;
        }
    };
    // Apps https (revisión externa, punto 4): TLS hacia la app. Su certificado no se comprueba (suele ser propio): el
    // destino lo fijó un administrador y es de la red de casa o de este equipo (comprobado arriba).
    let mut up: Box<dyn Flujo> = if seguro {
        match tls_hacia_app(tcp, &host).await {
            Some(t) => Box::new(t),
            None => {
                responder(&mut s, "502 Bad Gateway", &[], &pagina(&nombre, "No se pudo abrir la conexión segura con la app.")).await;
                return;
            }
        }
    } else {
        Box::new(tcp)
    };
    let ws = p.cab("upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    let anfitrion = if puerto_app == if seguro { 443 } else { 80 } { host.clone() } else { format!("{host}:{puerto_app}") };
    let mut sal = format!("{} {} {}\r\n", p.metodo, resto, p.version);
    let galletas: Vec<&str> = p.cabeceras.iter().filter(|(k, _)| k.eq_ignore_ascii_case("cookie")).map(|(_, v)| v.as_str()).collect();
    let clave = clave_cookies(&e);
    let prot = app.map(|id| protegidas(&e, id)).unwrap_or_default();
    let firma = app.map(|id| Firma { clave: &clave, app: id, puerto: mi_puerto, usuario, protegidas: &prot });
    if let Some(c) = cookies_hacia_app(&galletas, firma.as_ref()) {
        sal.push_str(&format!("Cookie: {c}\r\n"));
    }
    for (k, v) in &p.cabeceras {
        let kl = k.to_ascii_lowercase();
        match kl.as_str() {
            "host" | "connection" | "keep-alive" | "proxy-connection" | "x-forwarded-for" | "x-forwarded-host" | "x-forwarded-proto" | "cf-connecting-ip" | "cookie" | "referer" => {}
            // El origen se traduce al de la app solo si la petición viene de su propio origen.
            "origin" => {
                if mismo {
                    sal.push_str(&format!("Origin: {}://{anfitrion}\r\n", if seguro { "https" } else { "http" }));
                }
            }
            _ => sal.push_str(&format!("{k}: {v}\r\n")),
        }
    }
    sal.push_str(&format!("Host: {anfitrion}\r\nX-Forwarded-Proto: {}\r\n", if https { "https" } else { "http" }));
    sal.push_str(if ws { "Connection: Upgrade\r\n\r\n" } else { "Connection: close\r\n\r\n" });
    if up.write_all(sal.as_bytes()).await.is_err() || up.write_all(&p.resto).await.is_err() {
        return;
    }
    // Respuesta: se reescribe solo la cabecera.
    let Some((rcab, rresto)) = leer_cabecera(&mut up, Duration::from_secs(30)).await else {
        responder(&mut s, "502 Bad Gateway", &[], &pagina(&nombre, "La app cortó la conexión.")).await;
        return;
    };
    let rcab = String::from_utf8_lossy(&rcab).to_string();
    if let Some(id) = app {
        anotar_protegidas(&e, id, &rcab);
    }
    let rcab = reescribir_respuesta(&rcab, acceso, firma.as_ref(), &anfitrion, &marcos(&e), https);
    if s.write_all(rcab.as_bytes()).await.is_err() || s.write_all(&rresto).await.is_err() {
        return;
    }
    // Lo que sigue abierto (websockets, descargas largas) se corta en cuanto la sesión deja de valer.
    let vigilar = async {
        loop {
            tokio::time::sleep(Duration::from_secs(10)).await;
            if sesion_viva(&e, &sesion, app) != Some(usuario) {
                return;
            }
        }
    };
    tokio::select! {
        _ = tokio::io::copy_bidirectional(&mut s, &mut up) => {}
        _ = vigilar => {}
    }
}

/// El usuario de la sesión (por su huella) si sigue valiendo en este puerto: de esta app, sin caducar, con su usuario
/// aún en Crewdeck y con viva la sesión del panel con la que se abrió.
fn sesion_viva(e: &Estado, h: &str, app: Option<i64>) -> Option<i64> {
    let s = SESIONES.lock().unwrap_or_else(|x| x.into_inner()).as_ref()?.get(h).filter(|x| x.hasta > Instant::now() && x.app == app).cloned()?;
    if e.0.datos.sesion_por_huella(&s.panel) != Some(s.usuario) {
        if let Some(m) = SESIONES.lock().unwrap_or_else(|x| x.into_inner()).as_mut() {
            m.remove(h);
        }
        return None;
    }
    e.0.datos.usuario(s.usuario).map(|_| s.usuario)
}

/// Orígenes del panel que pueden mostrar las apps en su ventana.
fn marcos(e: &Estado) -> String {
    let mut v = vec!["http://*:".to_string() + &e.0.config.puerto.to_string(), "https://*:".to_string() + &e.0.config.puerto.to_string()];
    if let Some(d) = e.0.datos.ajuste("tunel_dominio").filter(|d| !d.is_empty()) {
        v.push(format!("https://{d}"));
    }
    v.join(" ")
}

/// `firma`: la app va en su propio puerto (sin prefijo `/a/<id>` en las rutas).
fn reescribir_respuesta(cab: &str, acceso: i64, firma: Option<&Firma>, anfitrion: &str, marcos: &str, https: bool) -> String {
    let propio = firma.is_some();
    let mut l = cab.split("\r\n").filter(|x| !x.is_empty());
    let primera = l.next().unwrap_or("HTTP/1.1 502 Bad Gateway");
    let cambia_protocolo = primera.split_whitespace().nth(1) == Some("101");
    let mut o = format!("{primera}\r\n");
    let prefijo = if propio { String::new() } else { format!("/a/{acceso}") };
    for x in l {
        let Some((k, v)) = x.split_once(':') else { continue };
        let (kl, v) = (k.trim().to_ascii_lowercase(), v.trim());
        match kl.as_str() {
            "x-frame-options" | "keep-alive" => {}
            "connection" if !cambia_protocolo => {}
            "content-security-policy" => {
                let sin: Vec<&str> = v.split(';').map(str::trim).filter(|d| !d.is_empty() && !d.to_ascii_lowercase().starts_with("frame-ancestors")).collect();
                if !sin.is_empty() {
                    o.push_str(&format!("{}: {}\r\n", k.trim(), sin.join("; ")));
                }
            }
            "location" | "content-location" => {
                let nuevo = if let Some(r) = v.strip_prefix(&format!("http://{anfitrion}")).filter(|r| r.is_empty() || r.starts_with('/') || r.starts_with('?')) {
                    format!("{prefijo}{}", if r.is_empty() { "/" } else { r })
                } else if !propio && v.starts_with('/') && !v.starts_with("//") && !v.starts_with(&format!("{prefijo}/")) {
                    format!("{prefijo}{v}")
                } else {
                    v.to_string()
                };
                o.push_str(&format!("{}: {nuevo}\r\n", k.trim()));
            }
            "set-cookie" => {
                if let Some(c) = set_cookie_de_app(v, firma) {
                    o.push_str(&format!("{}: {c}\r\n", k.trim()));
                }
            }
            _ => o.push_str(&format!("{}: {v}\r\n", k.trim())),
        }
    }
    o.push_str(&format!("Content-Security-Policy: frame-ancestors 'self' {marcos}\r\n"));
    if !propio {
        o.push_str(&format!("Set-Cookie: {COOKIE_APP}={acceso}; Path=/; HttpOnly; SameSite=Lax{}\r\n", if https { "; Secure" } else { "" }));
    }
    if !cambia_protocolo {
        o.push_str("Connection: close\r\n");
    }
    o.push_str("\r\n");
    o
}

/// Defensa del panel: las apps viven en otro puerto o subdominio del mismo sitio, así que el navegador les manda las
/// cookies `SameSite` del panel. Se rechaza toda petición que cambie algo (o un websocket) venida de otro origen.
pub async fn mismo_origen(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    use axum::response::IntoResponse;
    let h = req.headers();
    let cambia = !matches!(req.method().as_str(), "GET" | "HEAD" | "OPTIONS") || h.contains_key("upgrade");
    if cambia {
        let sitio = h.get("sec-fetch-site").and_then(|v| v.to_str().ok());
        let host = h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("");
        let origen_ok = h.get("origin").and_then(|v| v.to_str().ok()).is_none_or(|o| o.split_once("://").is_some_and(|(_, r)| r.eq_ignore_ascii_case(host)));
        if matches!(sitio, Some("same-site") | Some("cross-site")) || !origen_ok {
            return error(StatusCode::FORBIDDEN, "Petición de otro origen rechazada").into_response();
        }
    }
    // Varias cookies de sesión del panel y ninguna sola buena: fuera las de todas las rutas que llevan aquí (otra app
    // plantó una con otra `Path`/`Domain`); la persona vuelve a entrar y no se queda fuera para siempre.
    let varias = crate::api::varias_cookies_panel(h).then(|| (req.uri().path().to_string(), h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("").to_string()));
    let mut r = next.run(req).await;
    if let (Some((ruta, host)), StatusCode::UNAUTHORIZED) = (varias, r.status()) {
        for c in borrar_cookie_en_rutas(crate::api::COOKIE_PANEL, &ruta, &host) {
            if let Ok(v) = axum::http::HeaderValue::from_str(&c) {
                r.headers_mut().append(axum::http::header::SET_COOKIE, v);
            }
        }
    }
    r
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn volver_solo_al_panel() {
        let p = || Some("crewdeck.casa.com".to_string());
        assert_eq!(super::volver_a(p(), "/_crewdeck/volver?a=7").as_deref(), Some("https://crewdeck.casa.com/#/app/7"));
        assert_eq!(super::volver_a(p(), "/_crewdeck/volver?a=7&x=1").as_deref(), Some("https://crewdeck.casa.com/#/app/7"));
        for mala in ["/_crewdeck/volver?a=", "/_crewdeck/volver?a=//otro.com", "/_crewdeck/volver?a=7%2F..", "/_crewdeck/volver"] {
            assert_eq!(super::volver_a(p(), mala), None, "{mala}");
        }
        assert_eq!(super::volver_a(None, "/_crewdeck/volver?a=7"), None);
        assert_eq!(super::volver_a(Some("otro.com/x".into()), "/_crewdeck/volver?a=7"), None);
    }


    #[test]
    fn ipv6_por_64() {
        let a: std::net::IpAddr = "2001:db8:1:2:aaaa::1".parse().unwrap();
        let b: std::net::IpAddr = "2001:db8:1:2:ffff::9".parse().unwrap();
        let c: std::net::IpAddr = "2001:db8:1:3::1".parse().unwrap();
        assert_eq!(grupo_ip(a), grupo_ip(b));
        assert_ne!(grupo_ip(a), grupo_ip(c));
        let v4: std::net::IpAddr = "::ffff:192.168.0.9".parse().unwrap();
        assert_eq!(grupo_ip(v4), "192.168.0.9".parse::<std::net::IpAddr>().unwrap());
    }
    use super::*;

    #[test]
    fn rutas_y_cabeceras() {
        assert_eq!(app_de_ruta("/a/7/x/y?z=1"), Some((7, "/x/y?z=1".into())));
        assert_eq!(app_de_ruta("/a/7"), Some((7, "/".into())));
        assert_eq!(app_de_ruta("/a/7?q"), Some((7, "/?q".into())));
        assert_eq!(app_de_ruta("/a/x/"), None);
        let r = reescribir_respuesta("HTTP/1.1 302 Found\r\nLocation: /login\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self'; frame-ancestors 'none'\r\nConnection: keep-alive\r\n\r\n", 3, None, "127.0.0.1:9000", "https://c.casa.com", false);
        assert!(r.contains("Location: /a/3/login\r\n"));
        assert!(!r.contains("DENY") && !r.contains("'none'") && r.contains("default-src 'self'"));
        assert!(r.contains("frame-ancestors 'self' https://c.casa.com") && r.contains("Connection: close") && !r.contains("keep-alive"));
        let r = reescribir_respuesta("HTTP/1.1 301 Moved\r\nLocation: http://127.0.0.1:9000/x\r\n\r\n", 3, None, "127.0.0.1:9000", "", true);
        assert!(r.contains("Location: /a/3/x") && r.contains("Secure"));
        let r = reescribir_respuesta("HTTP/1.1 301 Moved\r\nLocation: https://otro.com/x\r\n\r\n", 3, None, "127.0.0.1:9000", "", false);
        assert!(r.contains("Location: https://otro.com/x"));
        let r = reescribir_respuesta("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n", 3, None, "h", "", false);
        assert!(r.contains("Connection: Upgrade") && !r.contains("Connection: close"));
    }

    const K: &[u8] = &[7u8; 32];
    static NADA: std::sync::LazyLock<std::collections::HashSet<String>> = std::sync::LazyLock::new(Default::default);
    static SID: std::sync::LazyLock<std::collections::HashSet<String>> = std::sync::LazyLock::new(|| ["sid".to_string()].into());
    fn f(app: i64, puerto: u16, usuario: i64) -> Firma<'static> {
        Firma { clave: K, app, puerto, usuario, protegidas: &NADA }
    }
    /// Lo que guarda el navegador tras una `Set-Cookie` de la app (nombre=valor).
    fn guardar(v: &str, fm: &Firma) -> String {
        set_cookie_de_app(v, Some(fm)).unwrap().split(';').next().unwrap().to_string()
    }

    #[test]
    fn cada_app_en_su_origen() {
        let f3 = f(3, 8085, 1);
        // En su puerto: sin prefijo /a/, y sin la cookie del puerto compartido.
        let r = reescribir_respuesta("HTTP/1.1 302 Found\r\nLocation: /login\r\nSet-Cookie: sid=1; Path=/; HttpOnly; Domain=192.168.1.5\r\nSet-Cookie: tema=oscuro; Path=/\r\nSet-Cookie: crewdeck_sesion=x; Path=/\r\nSet-Cookie: ca9_sid=robada; Path=/\r\nSet-Cookie: __Host-crewdeck_sesion=x; Path=/\r\n\r\n", 3, Some(&f3), "127.0.0.1:9000", "", false);
        assert!(r.contains("Location: /login\r\n") && !r.contains("crewdeck_app="), "{r}");
        assert!(r.contains(&format!("Set-Cookie: ca3_sid=1.{}; Path=/; HttpOnly\r\n", f3.firmar("sid", "1"))), "{r}");
        assert!(r.contains("Set-Cookie: tema=oscuro; Path=/\r\n") && !r.contains("Domain") && !r.contains("crewdeck_sesion") && !r.contains("robada"), "{r}");
        // Hacia la app: nada de Crewdeck ni de otras apps; las suyas con su nombre.
        let sid3 = guardar("sid=1; HttpOnly", &f3);
        let sid4 = guardar("sid=2; HttpOnly", &f(4, 8086, 1));
        let c = format!("crewdeck_sesion=a; crewdeck_a3=b; {sid3}; {sid4}; tema=oscuro; __Host-crewdeck_sesion=z");
        assert_eq!(cookies_hacia_app(&[&c], Some(&f3)).as_deref(), Some("sid=1; tema=oscuro"));
        // Otra «sid» plantada sin prefijo: fuera la plantada, la suya sigue (va firmada).
        assert_eq!(cookies_hacia_app(&[&format!("{sid3}; sid=plantada; tema=x")], Some(&f3)).as_deref(), Some("sid=1; tema=x"));
        // Puerto compartido: solo fuera las de Crewdeck.
        assert_eq!(cookies_hacia_app(&["crewdeck_apps=a; crewdeck_app=3; sid=1"], None).as_deref(), Some("sid=1"));
        assert_eq!(guardada("ca12_x_y"), Some((12, "x_y".into())));
        assert_eq!(guardada("__Secure-ca12_x"), Some((12, "__Secure-x".into())));
        assert_eq!(guardada("cat_x"), None);
        assert!(nombre_reservado("crewdeck_a5") && nombre_reservado("__host-ca5_x") && !nombre_reservado("calendario"));
    }

    #[test]
    fn cookies_con_doble_guion_bajo_aisladas() {
        let (f3, f4) = (f(3, 8085, 1), f(4, 8086, 1));
        // `__session` (Firebase, Clerk…) y `__Host-`/`__Secure-`: también con el prefijo de la app (detrás del especial).
        let s = guardar("__session=TOKEN-B; Path=/; HttpOnly", &f3);
        assert!(s.starts_with("ca3___session=TOKEN-B."), "{s}");
        let h = guardar("__Host-sid=H; Path=/; Secure; HttpOnly", &f3);
        assert!(h.starts_with("__Host-ca3_sid=H."), "{h}");
        let x = guardar("__Secure-x=1; Secure", &f3);
        assert!(x.starts_with("__Secure-ca3_x=1."), "{x}");
        // La app 4 (la del ataque) no recibe ninguna; la 3 las recibe con su nombre.
        let todas = format!("{s}; {h}; {x}");
        assert_eq!(cookies_hacia_app(&[&todas], Some(&f4)), None);
        assert_eq!(cookies_hacia_app(&[&todas], Some(&f3)).as_deref(), Some("__session=TOKEN-B; __Host-sid=H; __Secure-x=1"));
        // Las `__*` sin guardar (de antes, o puestas por JavaScript) no llegan a ninguna app.
        assert_eq!(cookies_hacia_app(&["__session=VIEJA; __Host-sid=V; tema=1"], Some(&f4)).as_deref(), Some("tema=1"));
    }

    #[test]
    fn cookies_plantadas_o_de_otro_puerto_no_valen() {
        let f3 = f(3, 8085, 1);
        let buena = guardar("sid=VICTIMA; HttpOnly", &f3);
        // Plantada con el prefijo pero sin firma (JavaScript de otra app): fuera; sin la buena, la app no recibe ninguna.
        assert_eq!(cookies_hacia_app(&["ca3_sid=ATACANTE"], Some(&f3)), None);
        assert_eq!(cookies_hacia_app(&["ca3_sid=ATACANTE.00112233445566778899aabbccddeeff"], Some(&f3)), None);
        assert_eq!(cookies_hacia_app(&[&format!("ca3_sid=ATACANTE.x; {buena}")], Some(&f3)).as_deref(), Some("sid=VICTIMA"));
        // Firmada para otro usuario de Crewdeck (la del atacante, copiada de su navegador): no vale para la víctima.
        let del_atacante = guardar("sid=ATACANTE; HttpOnly", &f(3, 8085, 2));
        assert_eq!(cookies_hacia_app(&[&del_atacante], Some(&f3)), None);
        // Cambió la dirección del acceso (puerto nuevo): lo que guardó la app de antes ya no llega.
        assert_eq!(cookies_hacia_app(&[&buena], Some(&f(3, 8090, 1))), None);
        // Plantada SIN prefijo (document.cookie de otra app) con el nombre que la app usa como HttpOnly: tampoco llega,
        // aunque la persona aún no tenga la suya (si no, entraría en la cuenta de quien la plantó).
        let p3 = Firma { protegidas: &SID, ..f(3, 8085, 1) };
        assert_eq!(cookies_hacia_app(&["sid=ATACANTE; tema=1"], Some(&p3)).as_deref(), Some("tema=1"));
        assert_eq!(cookies_hacia_app(&["sid=ATACANTE; tema=1"], Some(&f3)).as_deref(), Some("sid=ATACANTE; tema=1"));
        // Valor con puntos y comillas: vuelve tal cual.
        let q = guardar("t=\"a.b.c\"; HttpOnly", &f3);
        assert_eq!(cookies_hacia_app(&[&q], Some(&f3)).as_deref(), Some("t=\"a.b.c\""));
    }

    #[test]
    fn puertos_sin_reutilizar() {
        use std::collections::HashSet;
        let ocupados: HashSet<u16> = [8082].into();
        let usados: HashSet<u16> = [8082, 8083, 8084].into();
        let v = orden_puertos(8081, &ocupados, &usados);
        // Primero los nunca usados; los de apps quitadas al final (heredados); nunca el ocupado.
        assert_eq!(v[0], (8085, false));
        assert_eq!(v.len(), PUERTOS as usize - 1);
        assert_eq!(&v[v.len() - 2..], &[(8083, true), (8084, true)]);
        assert!(!v.iter().any(|x| x.0 == 8082));
    }

    #[test]
    fn topes_por_usuario() {
        let mut m: HashMap<String, (i64, Instant)> = HashMap::new();
        let t = Instant::now();
        for i in 0..60 {
            recortar(&mut m, 1, MAX_SESIONES_USUARIO, |x| x.0, |x| x.1);
            m.insert(format!("s{i}"), (1, t + Duration::from_secs(i)));
        }
        m.insert("otro".into(), (2, t));
        assert_eq!(m.values().filter(|x| x.0 == 1).count(), MAX_SESIONES_USUARIO);
        assert!(m.contains_key("s59") && !m.contains_key("s0") && m.contains_key("otro"));
    }

    #[test]
    fn borrar_las_plantadas() {
        let v = borrar_cookie_en_rutas("crewdeck_sesion", "/api/accesos/3?x=1", "casa:8080");
        for r in ["/", "/api", "/api/", "/api/accesos", "/api/accesos/3/"] {
            assert!(v.contains(&format!("crewdeck_sesion=; Path={r}; Max-Age=0")), "{r}: {v:?}");
            assert!(v.contains(&format!("crewdeck_sesion=; Path={r}; Domain=casa; Max-Age=0")), "{r}");
        }
    }

    #[test]
    fn origen_de_lo_que_cambia() {
        let p = |c: &[(&str, &str)]| Peticion { metodo: "POST".into(), ruta: "/".into(), version: "HTTP/1.1".into(), cabeceras: c.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), resto: vec![] };
        assert!(de_su_origen(&p(&[("Host", "casa:8082"), ("Origin", "http://casa:8082"), ("Sec-Fetch-Site", "same-origin")])));
        assert!(!de_su_origen(&p(&[("Host", "casa:8082"), ("Origin", "http://casa:8083"), ("Sec-Fetch-Site", "same-site")])));
        assert!(!de_su_origen(&p(&[("Host", "casa:8082"), ("Origin", "http://casa:8080")])));
        assert!(!de_su_origen(&p(&[("Host", "casa:8082"), ("Sec-Fetch-Site", "cross-site")])));
    }
}
