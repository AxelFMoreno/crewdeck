//! Crewdeck como app instalable (PWA) y notificaciones Web Push (ene-2027). Alternativa a la app de Android, sobre todo
//! para iPhone, donde una web instalada solo recibe avisos con Web Push.
//!
//! - La PWA del panel se activa en Ajustes → Acceso desde fuera y exige los tres dominios del túnel (panel, Crewdeck
//!   Chat y «Mis apps»): el panel se instala desde su dominio, el chat desde el suyo (otro origen, otra app) y las
//!   apps de casa se abren dentro del panel por el de «Mis apps». Solo por el dominio del panel se enlaza el manifest.
//! - Web Push (RFC 8030/8291/8292) sin bibliotecas nuevas: `ring` (ECDH P-256, ECDSA para VAPID, AES-128-GCM) y `curl`
//!   para el envío. La llave VAPID se genera la primera vez y se guarda sellada con la llave de la bóveda.
//! - Cada aviso del canal de avisos (los mismos filtros que la web: preferencias, salas que ve, rol) se manda a las
//!   suscripciones de cada usuario. Solo se aceptan direcciones de los servicios de push conocidos (sin SSRF).

use crate::api::{admin, error, usuario_actual, Estado, R};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use hmac::{Hmac, Mac};
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::Sha256;
use std::sync::Mutex;

/// Suscripciones por usuario (un teléfono, una tablet, un par de navegadores… con holgura).
const MAX_POR_USUARIO: i64 = 20;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS push_suscripciones (
           id INTEGER PRIMARY KEY, usuario INTEGER NOT NULL REFERENCES usuarios(id) ON DELETE CASCADE,
           endpoint TEXT NOT NULL UNIQUE, p256dh TEXT NOT NULL, auth TEXT NOT NULL, app TEXT NOT NULL,
           creada INTEGER NOT NULL, ultimo_error TEXT);",
    )
}

// ---------- PWA ----------

fn ajuste(e: &Estado, k: &str) -> Option<String> {
    e.0.datos.ajuste(k).filter(|d| !d.is_empty())
}

/// (panel, chat, apps) del túnel.
fn dominios(e: &Estado) -> [Option<String>; 3] {
    [ajuste(e, "tunel_dominio"), ajuste(e, "tunel_dominio_chat"), ajuste(e, "tunel_dominio_apps")]
}

/// Lo que falta para poder activarla (nombres para la interfaz).
fn faltan(d: &[Option<String>; 3]) -> Vec<&'static str> {
    ["panel", "chat", "apps"].into_iter().zip(d).filter(|(_, x)| x.is_none()).map(|(n, _)| n).collect()
}

/// Activada y con los tres dominios puestos (si quitan uno, deja de ofrecerse sola).
pub(crate) fn activa(e: &Estado) -> bool {
    ajuste(e, "pwa_activa").as_deref() == Some("1") && faltan(&dominios(e)).is_empty()
}

fn host(h: &HeaderMap) -> String {
    let x = h.get("host").and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    match x.rsplit_once(':') {
        Some((a, p)) if p.chars().all(|c| c.is_ascii_digit()) && (!a.contains(':') || a.ends_with(']')) => a.to_string(),
        _ => x,
    }
}

/// ¿La página del panel lleva el manifest? Solo activada y por el dominio del panel (https de Cloudflare).
pub(crate) fn instalable_aqui(e: &Estado, h: &HeaderMap) -> bool {
    activa(e) && ajuste(e, "tunel_dominio").is_some_and(|d| d == host(h))
}

/// `GET /api/pwa`: estado para la interfaz (también desde Crewdeck Chat).
pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    usuario_actual(&e, &h)?;
    let d = dominios(&e);
    Ok(Json(json!({
        "activa": activa(&e),
        "pedida": ajuste(&e, "pwa_activa").as_deref() == Some("1"),
        "dominios": { "panel": d[0], "chat": d[1], "apps": d[2] },
        "faltan": faltan(&d),
        "push": vapid(&e).is_ok(),
    })))
}

#[derive(Deserialize)]
pub struct Cambio {
    activa: bool,
}

/// `PUT /api/pwa`: solo administradores; activarla exige los tres dominios.
pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if p.activa {
        let f = faltan(&dominios(&e));
        if !f.is_empty() {
            let nombres: Vec<&str> = f.iter().map(|x| match *x { "panel" => "el del panel", "chat" => "el de Crewdeck Chat", _ => "el de «Mis apps»" }).collect();
            return Err(error(StatusCode::BAD_REQUEST, &format!("Para instalar Crewdeck como app hacen falta los tres dominios del túnel. Falta {}.", nombres.join(", "))));
        }
        vapid(&e).map_err(|m| error(StatusCode::CONFLICT, &m))?;
    }
    e.0.datos.poner_ajuste("pwa_activa", if p.activa { "1" } else { "" }).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} {} Crewdeck como app instalable (PWA)", yo.usuario, if p.activa { "activó" } else { "desactivó" }), json!({ "ruta": "ajustes" }));
    ver(State(e), h).await
}

// ---------- Llave VAPID ----------

static VAPID: Mutex<Option<Vec<u8>>> = Mutex::new(None);

/// PKCS#8 de la llave VAPID (se crea la primera vez). Err si la bóveda está bloqueada.
fn vapid(e: &Estado) -> Result<Vec<u8>, String> {
    let mut g = VAPID.lock().unwrap_or_else(|x| x.into_inner());
    if let Some(k) = g.as_ref() {
        return Ok(k.clone());
    }
    let rng = SystemRandom::new();
    // Tras una mudanza la llave vieja no abre con la bóveda nueva (o quedó dañada): se hace otra y las suscripciones,
    // que eran de la anterior, se borran (cada dispositivo se vuelve a suscribir solo al abrir la app).
    let guardada = e.0.datos.ajuste("push_vapid").filter(|v| !v.is_empty()).map(|v| {
        crate::columnas::abrir(&v)
            .and_then(|p| B64.decode(p.trim()).ok())
            .filter(|k| EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, k, &rng).is_ok())
    });
    if let Some(None) = guardada {
        crate::columnas::sellar("")?; // con la bóveda bloqueada, esperar (no tirar la llave)
        let _ = e.0.datos.c().execute("DELETE FROM push_suscripciones", []);
    }
    let k = match guardada.flatten() {
        Some(k) => k,
        None => {
            let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).map_err(|_| "No se pudo crear la llave".to_string())?;
            let k = doc.as_ref().to_vec();
            e.0.datos.poner_ajuste("push_vapid", &crate::columnas::sellar(&B64.encode(&k))?).map_err(|x| x.to_string())?;
            k
        }
    };
    *g = Some(k.clone());
    Ok(k)
}

fn par(pkcs8: &[u8]) -> Result<EcdsaKeyPair, String> {
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8, &SystemRandom::new()).map_err(|_| "Llave dañada".to_string())
}

/// `GET /api/push/clave`: la clave pública VAPID (applicationServerKey), en base64url.
pub async fn clave(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    usuario_actual(&e, &h)?;
    let k = vapid(&e).map_err(|m| error(StatusCode::CONFLICT, &m))?;
    Ok(Json(json!({ "clave": B64.encode(par(&k).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?.public_key().as_ref()) })))
}

/// JWT de VAPID (RFC 8292): ES256, para el origen del servicio de push, 12 horas.
fn jwt(k: &EcdsaKeyPair, aud: &str, sub: &str, exp: i64) -> Result<String, String> {
    let cab = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
    let cuerpo = B64.encode(json!({ "aud": aud, "exp": exp, "sub": sub }).to_string());
    let firmado = format!("{cab}.{cuerpo}");
    let f = k.sign(&SystemRandom::new(), firmado.as_bytes()).map_err(|_| "No se pudo firmar".to_string())?;
    Ok(format!("{firmado}.{}", B64.encode(f.as_ref())))
}

// ---------- Cifrado (RFC 8291, aes128gcm de RFC 8188) ----------

fn hmac(k: &[u8], partes: &[&[u8]]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(k).expect("HMAC acepta cualquier largo");
    for p in partes {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// CEK y nonce a partir del secreto ECDH (RFC 8291 §3.3-3.4 y RFC 8188 §2.2-2.3, un solo registro).
fn claves(ecdh: &[u8], auth: &[u8], ua: &[u8], asp: &[u8], sal: &[u8]) -> ([u8; 16], [u8; 12]) {
    let prk_key = hmac(auth, &[ecdh]);
    let ikm = hmac(&prk_key, &[b"WebPush: info\0", ua, asp, &[1]]);
    let prk = hmac(sal, &[&ikm]);
    let cek = hmac(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]]);
    let nonce = hmac(&prk, &[b"Content-Encoding: nonce\0", &[1]]);
    (cek[..16].try_into().expect("16"), nonce[..12].try_into().expect("12"))
}

/// Cabecera (sal, tamaño de registro 4096, clave pública del servidor) + el único registro cifrado.
fn mensaje(ecdh: &[u8], auth: &[u8], ua: &[u8], asp: &[u8], sal: &[u8; 16], texto: &[u8]) -> Result<Vec<u8>, String> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM};
    let (cek, nonce) = claves(ecdh, auth, ua, asp, sal);
    let llave = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).map_err(|_| "AES".to_string())?);
    let mut reg = texto.to_vec();
    reg.push(2); // último (y único) registro, sin relleno
    llave.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut reg).map_err(|_| "AES".to_string())?;
    let mut m = Vec::with_capacity(86 + reg.len());
    m.extend_from_slice(sal);
    m.extend_from_slice(&4096u32.to_be_bytes());
    m.push(asp.len() as u8);
    m.extend_from_slice(asp);
    m.extend_from_slice(&reg);
    Ok(m)
}

/// Cifra para una suscripción: par efímero, ECDH con la clave del navegador y sal al azar.
fn cifrar(ua: &[u8], auth: &[u8], texto: &[u8]) -> Result<Vec<u8>, String> {
    use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, ECDH_P256};
    use ring::rand::SecureRandom;
    let rng = SystemRandom::new();
    let privada = EphemeralPrivateKey::generate(&ECDH_P256, &rng).map_err(|_| "ECDH".to_string())?;
    let asp = privada.compute_public_key().map_err(|_| "ECDH".to_string())?.as_ref().to_vec();
    let ecdh = agree_ephemeral(privada, &UnparsedPublicKey::new(&ECDH_P256, ua), |k| k.to_vec()).map_err(|_| "La clave del navegador no vale".to_string())?;
    let mut sal = [0u8; 16];
    rng.fill(&mut sal).map_err(|_| "Sin azar".to_string())?;
    mensaje(&ecdh, auth, ua, &asp, &sal, texto)
}

// ---------- Suscripciones ----------

/// Servicios de push de los navegadores: Chrome/Edge/Opera/Samsung (FCM), Firefox, Safari (Apple) y Edge antiguo.
const SERVICIOS: [&str; 4] = ["fcm.googleapis.com", "push.services.mozilla.com", "push.apple.com", "notify.windows.com"];

/// `https://<host de un servicio conocido>/…` sin usuario ni puerto raro. Devuelve el origen (para el `aud` de VAPID).
fn origen_valido(u: &str) -> Option<String> {
    if u.len() > 1024 || u.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\\') {
        return None;
    }
    let resto = u.strip_prefix("https://")?;
    let (hostport, _) = resto.split_once('/')?;
    let host = hostport.strip_suffix(":443").unwrap_or(hostport).to_ascii_lowercase();
    if host.is_empty() || host.contains(['@', ':', '[', '%']) || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return None;
    }
    SERVICIOS.iter().any(|s| host == *s || host.ends_with(&format!(".{s}"))).then(|| format!("https://{host}"))
}

fn decodificar(s: &str, largo: usize) -> Option<Vec<u8>> {
    let b = B64.decode(s.trim().trim_end_matches('=').replace('+', "-").replace('/', "_")).ok()?;
    (b.len() == largo).then_some(b)
}

#[derive(Deserialize)]
pub struct Suscripcion {
    endpoint: String,
    #[serde(default)]
    p256dh: String,
    #[serde(default)]
    auth: String,
    #[serde(default)]
    app: String,
}

/// `POST /api/push/suscripcion`: guarda (o renueva) la suscripción de este dispositivo.
pub async fn suscribir(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Suscripcion>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    if origen_valido(&p.endpoint).is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "Esa dirección de notificaciones no es de un navegador conocido"));
    }
    let ua = decodificar(&p.p256dh, 65).filter(|k| k[0] == 4).ok_or_else(|| error(StatusCode::BAD_REQUEST, "La clave del navegador no vale"))?;
    decodificar(&p.auth, 16).ok_or_else(|| error(StatusCode::BAD_REQUEST, "La clave del navegador no vale"))?;
    let app = if p.app == "chat" || crate::chat_app::por_chat(&e, &h) { "chat" } else { "panel" };
    vapid(&e).map_err(|m| error(StatusCode::CONFLICT, &m))?;
    let c = e.0.datos.c();
    let ya: i64 = c.query_row("SELECT COUNT(*) FROM push_suscripciones WHERE usuario=?1 AND endpoint<>?2", params![u.id, p.endpoint], |r| r.get(0)).unwrap_or(0);
    if ya >= MAX_POR_USUARIO {
        // La más vieja deja sitio (un navegador reinstalado deja la anterior huérfana).
        let _ = c.execute("DELETE FROM push_suscripciones WHERE id=(SELECT id FROM push_suscripciones WHERE usuario=?1 ORDER BY creada LIMIT 1)", [u.id]);
    }
    c.execute(
        "INSERT INTO push_suscripciones (usuario, endpoint, p256dh, auth, app, creada) VALUES (?1,?2,?3,?4,?5,?6)
         ON CONFLICT(endpoint) DO UPDATE SET usuario=excluded.usuario, p256dh=excluded.p256dh, auth=excluded.auth, app=excluded.app, ultimo_error=NULL",
        params![u.id, p.endpoint, B64.encode(&ua), p.auth.trim().trim_end_matches('='), app, crate::datos::ahora()],
    )
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Baja {
    endpoint: String,
}

/// `DELETE /api/push/suscripcion`: solo las propias.
pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Baja>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let n = e.0.datos.c().execute("DELETE FROM push_suscripciones WHERE usuario=?1 AND endpoint=?2", params![u.id, p.endpoint]).unwrap_or(0);
    Ok(Json(json!({ "ok": true, "quitadas": n })))
}

/// `POST /api/push/probar`: una notificación de prueba a los dispositivos propios.
pub async fn probar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let idioma = crate::idiomas::de_usuario(&e, u.id);
    let subs = de_usuario(&e, u.id);
    if subs.is_empty() {
        return Err(error(StatusCode::NOT_FOUND, "Este usuario no tiene dispositivos con notificaciones"));
    }
    let mut bien = 0;
    for s in &subs {
        let c = json!({ "titulo": crate::idiomas::traducir(&idioma, "Notificaciones activadas"), "cuerpo": crate::idiomas::traducir(&idioma, "Así te llegarán los avisos de tus agentes."), "url": if s.app == "chat" { "/chat" } else { "/" }, "tag": "crewdeck-prueba" });
        if enviar(&e, s, &c).await.is_ok() {
            bien += 1;
        }
    }
    Ok(Json(json!({ "enviadas": bien, "dispositivos": subs.len() })))
}

// ---------- Envío ----------

struct Sub {
    id: i64,
    endpoint: String,
    p256dh: String,
    auth: String,
    app: String,
}

fn de_usuario(e: &Estado, usuario: i64) -> Vec<Sub> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id, endpoint, p256dh, auth, app FROM push_suscripciones WHERE usuario=?1") else { return vec![] };
    let v = q
        .query_map([usuario], |r| Ok(Sub { id: r.get(0)?, endpoint: r.get(1)?, p256dh: r.get(2)?, auth: r.get(3)?, app: r.get(4)? }))
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    v
}

fn citar(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Manda una notificación a una suscripción. Si el servicio dice que ya no existe (404/410), se borra.
async fn enviar(e: &Estado, s: &Sub, carga: &Value) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let aud = origen_valido(&s.endpoint).ok_or("Dirección no válida")?;
    let ua = decodificar(&s.p256dh, 65).ok_or("Clave dañada")?;
    let auth = decodificar(&s.auth, 16).ok_or("Clave dañada")?;
    let k = par(&vapid(e)?)?;
    let sub = ajuste(e, "tunel_dominio").filter(|d| crate::tunel::dominio_valido(d)).map(|d| format!("https://{d}")).unwrap_or_else(|| "mailto:crewdeck@example.com".into());
    let token = jwt(&k, &aud, &sub, crate::datos::ahora() + 12 * 3600)?;
    let cuerpo = cifrar(&ua, &auth, carga.to_string().as_bytes())?;
    // El cuerpo va en un archivo 0600 de un solo uso; la configuración (con el JWT) por la entrada de curl.
    let ruta = std::env::temp_dir().join(format!("crewdeck-push-{:016x}", rand::random::<u64>()));
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&ruta).map_err(|x| x.to_string())?;
        f.write_all(&cuerpo).map_err(|x| x.to_string())?;
    }
    let conf = format!(
        "url = {}\nrequest = \"POST\"\nheader = {}\nheader = \"Content-Encoding: aes128gcm\"\nheader = \"Content-Type: application/octet-stream\"\nheader = \"TTL: 86400\"\nheader = \"Urgency: high\"\ndata-binary = {}\nsilent\noutput = \"/dev/null\"\nwrite-out = \"%{{http_code}}\"\nmax-time = 20\nproto = \"=https\"\n",
        citar(&s.endpoint),
        citar(&format!("Authorization: vapid t={token}, k={}", B64.encode(k.public_key().as_ref()))),
        citar(&format!("@{}", ruta.display()))
    );
    let r = async {
        let mut h = tokio::process::Command::new("curl")
            .args(["-K", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "Falta curl en el equipo".to_string())?;
        if let Some(mut si) = h.stdin.take() {
            si.write_all(conf.as_bytes()).await.map_err(|x| x.to_string())?;
        }
        let o = h.wait_with_output().await.map_err(|x| x.to_string())?;
        Ok::<u16, String>(String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or(0))
    }
    .await;
    let _ = std::fs::remove_file(&ruta);
    let c = e.0.datos.c();
    match r {
        Ok(200..=202) => {
            let _ = c.execute("UPDATE push_suscripciones SET ultimo_error=NULL WHERE id=?1", [s.id]);
            Ok(())
        }
        Ok(404) | Ok(410) => {
            let _ = c.execute("DELETE FROM push_suscripciones WHERE id=?1", [s.id]);
            Err("La suscripción ya no existe".into())
        }
        Ok(n) => {
            let m = if n == 0 { "Sin respuesta del servicio de notificaciones".to_string() } else { format!("El servicio de notificaciones respondió {n}") };
            let _ = c.execute("UPDATE push_suscripciones SET ultimo_error=?2 WHERE id=?1", params![s.id, m]);
            Err(m)
        }
        Err(m) => Err(m),
    }
}

/// Título y texto, como los de la web (`avTitulo`), en el idioma del usuario.
fn carga(idioma: &str, d: &Value, app: &str) -> Value {
    let ag = d["agente"].as_str().filter(|x| !x.is_empty()).unwrap_or("Un agente");
    let t = |s: &str| crate::idiomas::traducir(idioma, s);
    let (titulo, cuerpo) = match d["tipo"].as_str().unwrap_or("") {
        "respuesta" => (t(&format!("{ag} respondió")), None),
        "error" => (t(&format!("{ag} tuvo un error")), None),
        "aprobacion" => (t(&format!("{ag} pide permiso")), None),
        "limite" => (t(&format!("{ag} llegó a su límite")), None),
        "pausa" => (t("Sala en pausa"), None),
        "seguridad" => (t("Aviso de seguridad"), Some(d["texto"].as_str().or(d["mensaje"].as_str()).unwrap_or("").to_string())),
        _ => (t("Aviso"), None),
    };
    let sala = d["sala"].as_i64().unwrap_or(0);
    let texto: String = cuerpo.unwrap_or_else(|| {
        let s = d["sala_nombre"].as_str().filter(|x| !x.is_empty()).map(String::from).unwrap_or_else(|| t("Sala"));
        format!("{s}: {}", d["texto"].as_str().unwrap_or(""))
    });
    let url = match (d["tipo"].as_str(), app) {
        (Some("seguridad"), _) => "/#/ajustes".to_string(),
        (_, "chat") => format!("/chat#/chat/{sala}"),
        _ => format!("/#/chat/{sala}"),
    };
    json!({ "titulo": titulo, "cuerpo": texto.chars().take(180).collect::<String>(), "url": url, "tag": format!("crewdeck-{sala}-{}", d["mensaje"].as_i64().map(|m| m.to_string()).unwrap_or_else(|| d["tipo"].as_str().unwrap_or("").to_string())) })
}

/// Reparte un aviso a las suscripciones de quien deba recibirlo.
fn repartir(e: &Estado, sala: i64, datos: &Value) {
    let usuarios: Vec<i64> = {
        let c = e.0.datos.c();
        let Ok(mut q) = c.prepare("SELECT DISTINCT usuario FROM push_suscripciones") else { return };
        let v = q.query_map([], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    for uid in usuarios {
        // Auditoría 2027-01-02: sin ninguna sesión viva (caducada, cerrada por un administrador, contraseña cambiada)
        // no se manda nada: el teléfono seguiría recibiendo texto de las salas sin que esa cuenta pueda entrar.
        let viva = e.0.datos.c().query_row("SELECT 1 FROM sesiones WHERE usuario_id=?1 AND expira>?2 LIMIT 1", params![uid, crate::datos::ahora()], |_| Ok(())).is_ok();
        if !viva {
            continue;
        }
        let Some(u) = e.0.datos.usuario(uid) else { continue };
        let Some(d) = crate::avisos::para(e, &u, sala, datos.clone()) else { continue };
        let idioma = crate::idiomas::de_usuario(e, uid);
        for s in de_usuario(e, uid) {
            let (e, c) = (e.clone(), carga(&idioma, &d, &s.app));
            tokio::spawn(async move {
                let _ = enviar(&e, &s, &c).await;
            });
        }
    }
}

pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        let mut rx = crate::avisos::suscribir();
        loop {
            match rx.recv().await {
                Ok((sala, datos)) => repartir(&e, sala, &datos),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn b(s: &str) -> Vec<u8> {
        B64.decode(s).unwrap()
    }

    /// RFC 8291, apéndice A: mismas claves, sal y secreto → mismo CEK, nonce y mensaje cifrado.
    #[test]
    fn vector_rfc8291() {
        let ua = b("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4");
        let asp = b("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8");
        let auth = b("BTBZMqHH6r4Tts7J_aSIgg");
        let sal: [u8; 16] = b("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let ecdh = b("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs");
        let (cek, nonce) = claves(&ecdh, &auth, &ua, &asp, &sal);
        assert_eq!(B64.encode(cek), "oIhVW04MRdy2XN9CiKLxTg");
        assert_eq!(B64.encode(nonce), "4h_95klXJ5E_qnoN");
        assert_eq!(B64.encode(hmac(&auth, &[&ecdh])), "Snr3JMxaHVDXHWJn5wdC52WjpCtd2EIEGBykDcZW32k");
        let m = mensaje(&ecdh, &auth, &ua, &asp, &sal, &b("V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24")).unwrap();
        assert_eq!(B64.encode(&m[..86]), "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8");
        assert_eq!(B64.encode(&m[86..]), "8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ");
    }

    /// Con claves de verdad (ECDH efímero de ring): el navegador, con su privada, descifra lo que cifra el servidor.
    #[test]
    fn ida_y_vuelta() {
        use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM};
        use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, ECDH_P256};
        let rng = SystemRandom::new();
        let nav = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
        let ua = nav.compute_public_key().unwrap().as_ref().to_vec();
        let auth = [7u8; 16];
        let m = cifrar(&ua, &auth, br#"{"titulo":"Hola"}"#).unwrap();
        let (sal, asp) = (&m[..16], &m[21..86]);
        assert_eq!(u32::from_be_bytes(m[16..20].try_into().unwrap()), 4096);
        let ecdh = agree_ephemeral(nav, &UnparsedPublicKey::new(&ECDH_P256, asp), |k| k.to_vec()).unwrap();
        let (cek, nonce) = claves(&ecdh, &auth, &ua, asp, sal);
        let mut reg = m[86..].to_vec();
        let p = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).unwrap()).open_in_place(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut reg).unwrap();
        assert_eq!(p, b"{\"titulo\":\"Hola\"}\x02");
    }

    #[test]
    fn jwt_firmado() {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let k = par(doc.as_ref()).unwrap();
        let t = jwt(&k, "https://fcm.googleapis.com", "https://crewdeck.ejemplo.com", 2_000_000_000).unwrap();
        let p: Vec<&str> = t.split('.').collect();
        assert_eq!(p.len(), 3);
        let c: Value = serde_json::from_slice(&B64.decode(p[1]).unwrap()).unwrap();
        assert_eq!(c["aud"], "https://fcm.googleapis.com");
        let pubk = ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, k.public_key().as_ref().to_vec());
        pubk.verify(format!("{}.{}", p[0], p[1]).as_bytes(), &B64.decode(p[2]).unwrap()).unwrap();
    }

    #[test]
    fn solo_servicios_conocidos() {
        assert_eq!(origen_valido("https://fcm.googleapis.com/fcm/send/abc:APA91").as_deref(), Some("https://fcm.googleapis.com"));
        assert_eq!(origen_valido("https://web.push.apple.com/QK9x").as_deref(), Some("https://web.push.apple.com"));
        assert_eq!(origen_valido("https://updates.push.services.mozilla.com/wpush/v2/gAAA").as_deref(), Some("https://updates.push.services.mozilla.com"));
        assert_eq!(origen_valido("https://wns2-par02p.notify.windows.com:443/w/?token=x").as_deref(), Some("https://wns2-par02p.notify.windows.com"));
        for malo in [
            "http://fcm.googleapis.com/fcm/send/x",
            "https://fcm.googleapis.com.evil.com/x",
            "https://evilfcm.googleapis.com/x",
            "https://user@fcm.googleapis.com/x",
            "https://fcm.googleapis.com:8443/x",
            "https://192.168.0.1/x",
            "https://localhost/x",
            "https://fcm.googleapis.com",
            "https://fcm.googleapis.com/x\"\nurl = http://127.0.0.1",
            "https://fcm.googleapis.com/x y",
        ] {
            assert!(origen_valido(malo).is_none(), "{malo}");
        }
    }

    #[test]
    fn claves_del_navegador() {
        assert!(decodificar("BTBZMqHH6r4Tts7J_aSIgg", 16).is_some());
        assert!(decodificar("BTBZMqHH6r4Tts7J_aSIgg==", 16).is_some());
        assert!(decodificar("BTBZMqHH6r4Tts7J+aSIgg", 16).is_some());
        assert!(decodificar("BTBZMqHH6r4Tts7J", 16).is_none());
        assert!(decodificar("no es base64!", 16).is_none());
    }

    #[test]
    fn carga_como_la_web() {
        let d = json!({ "tipo": "aprobacion", "sala": 3, "sala_nombre": "Casa", "agente": "Claude", "texto": "Reiniciar nginx", "mensaje": 41 });
        let c = carga("es", &d, "chat");
        assert_eq!(c["titulo"], "Claude pide permiso");
        assert_eq!(c["cuerpo"], "Casa: Reiniciar nginx");
        assert_eq!(c["url"], "/chat#/chat/3");
        assert_eq!(c["tag"], "crewdeck-3-41");
        assert_eq!(carga("es", &d, "panel")["url"], "/#/chat/3");
        let largo = json!({ "tipo": "respuesta", "sala": 1, "sala_nombre": "S", "agente": "Eco", "texto": "x".repeat(500) });
        assert!(carga("es", &largo, "panel")["cuerpo"].as_str().unwrap().chars().count() <= 180);
    }

    #[test]
    fn faltan_dominios() {
        assert_eq!(faltan(&[Some("a".into()), None, Some("c".into())]), vec!["chat"]);
        assert!(faltan(&[Some("a".into()), Some("b".into()), Some("c".into())]).is_empty());
        assert_eq!(faltan(&[None, None, None]), vec!["panel", "chat", "apps"]);
    }
}
