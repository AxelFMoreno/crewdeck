//! Fase 4, M6: el agente de equipo, lado de Crewdeck (DISENO §4: «el mismo binario en modo equipo»).
//! El agente siempre llama él (no abre puertos): manda sus medidas cada 30 s y recoge órdenes de una lista
//! cerrada (contenedores y energía). Se vincula con un código de un solo uso; después usa un token propio
//! (aquí solo se guarda su sha256).

use crate::api::{admin, error, Estado, R};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, Notify};

pub(crate) const CADUCA_CODIGO: Duration = Duration::from_secs(15 * 60);
/// Si no manda nada en este tiempo, «no responde».
pub(crate) const SIN_SENALES: i64 = 120;

#[derive(Clone)]
pub(crate) struct Recibido {
    pub momento: i64,
    pub salida: String,
    pub docker: Option<String>,
    pub version: String,
    /// Apps de servidor del teléfono (`android_apps.rs`); solo lo manda la app de Android.
    pub apps: Option<Value>,
}

#[derive(Clone, serde::Serialize)]
struct Orden {
    id: u64,
    accion: String,
    objetivo: String,
}

/// código → (nombre sugerido, caduca)
static CODIGOS: Mutex<Option<HashMap<String, (String, Instant)>>> = Mutex::new(None);
/// código → (equipo por SSH al que se une el agente como ayudante, caduca). DISENO §5.35: si su cuenta no puede usar
/// sudo, el agente de equipo (instalado por alguien con una cuenta de administrador) cumple allí la lista cerrada de
/// órdenes; el equipo sigue yendo por SSH para todo lo demás.
static AYUDAS: Mutex<Option<HashMap<String, (i64, Instant)>>> = Mutex::new(None);
static FALLOS: Mutex<Option<(u32, Option<Instant>)>> = Mutex::new(None);
static ULTIMO: Mutex<Option<HashMap<i64, Recibido>>> = Mutex::new(None);
static COLA: Mutex<Option<HashMap<i64, Vec<Orden>>>> = Mutex::new(None);
static AVISAR: Mutex<Option<HashMap<i64, Arc<Notify>>>> = Mutex::new(None);
/// Orden → (equipo al que se mandó, quien espera su resultado). Revisión externa (baja): solo ese equipo puede contestar.
static ESPERAS: Mutex<Option<HashMap<u64, (i64, oneshot::Sender<(bool, String)>)>>> = Mutex::new(None);
/// Equipo → ¿tiene guardados los datos del vigilante? (lo dice en cada medida)
static VIGILANTES: Mutex<Option<HashMap<i64, bool>>> = Mutex::new(None);
static SIGUIENTE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn con<T: Default, X>(m: &Mutex<Option<T>>, f: impl FnOnce(&mut T) -> X) -> X {
    let mut g = m.lock().unwrap_or_else(|x| x.into_inner());
    f(g.get_or_insert_with(T::default))
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    // Añadidas con M6: en bases de antes fallan si ya existen, y no pasa nada.
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN via TEXT NOT NULL DEFAULT 'ssh'", []);
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN token TEXT", []);
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN version TEXT", []);
    // M7: clave para mandarle cifrados los datos de Telegram (sale de su token) y minutos del vigilante (0 = no).
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN clave_vig TEXT", []);
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN vigilante INTEGER NOT NULL DEFAULT 0", []);
    // Crewdeck Lite: el teléfono donde corre este mismo Crewdeck (uno como mucho).
    let _ = c.execute("ALTER TABLE equipos ADD COLUMN este_telefono INTEGER NOT NULL DEFAULT 0", []);
    Ok(())
}

// ---------- El teléfono donde corre Crewdeck (Lite) ----------

const ENLACE_LOCAL: &str = "enlace-local";

/// El equipo que es este mismo teléfono, si la app ya se vinculó.
pub(crate) fn este_telefono(c: &rusqlite::Connection) -> Option<i64> {
    c.query_row("SELECT id FROM equipos WHERE este_telefono=1 AND token IS NOT NULL LIMIT 1", [], |r| r.get(0)).ok()
}

/// En un teléfono con su cuenta creada y sin vincularse consigo mismo, deja un código de un solo uso que
/// solo puede leer la app (misma carpeta de datos). Cuando ya no hace falta, lo quita.
pub(crate) fn dejar_enlace_local(e: &Estado) {
    let hace_falta = crate::plataforma::es_android() && e.0.datos.hay_usuarios() && este_telefono(&e.0.datos.c()).is_none();
    if let Err(m) = poner_enlace_local(&e.0.config.datos, hace_falta) {
        eprintln!("No se pudo preparar el enlace con este teléfono: {m}");
    }
}

fn poner_enlace_local(dir: &std::path::Path, hace_falta: bool) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let f = dir.join(ENLACE_LOCAL);
    if !hace_falta {
        let _ = std::fs::remove_file(&f);
        return Ok(());
    }
    if f.exists() {
        return Ok(());
    }
    // Se escribe aparte y se mueve: la app nunca lo lee a medias.
    let t = dir.join("enlace-local.nuevo");
    let _ = std::fs::remove_file(&t);
    let mut a = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&t)?;
    writeln!(a, "{}", crate::datos::codigo_aleatorio(8))?;
    drop(a);
    std::fs::rename(&t, &f)
}

/// ¿Es el código de este teléfono y viene de él mismo? No lo gasta: eso se hace al guardar el equipo, para que un
/// fallo a medio camino no deje al teléfono sin código y sin vincular hasta el siguiente arranque.
fn es_enlace_local(dir: &std::path::Path, ip: std::net::IpAddr, codigo: &str) -> bool {
    ip.is_loopback() && std::fs::read_to_string(dir.join(ENLACE_LOCAL)).is_ok_and(|s| !s.trim().is_empty() && s.trim() == codigo)
}

#[cfg(test)]
fn gastar_enlace_local(dir: &std::path::Path, ip: std::net::IpAddr, codigo: &str) -> bool {
    es_enlace_local(dir, ip, codigo) && std::fs::remove_file(dir.join(ENLACE_LOCAL)).is_ok()
}

fn hash(t: &str) -> String {
    hex::encode(Sha256::digest(t.as_bytes()))
}

// ---------- Cifrado (vigilante) ----------

/// Clave de transporte del vigilante: la saben Crewdeck y el agente, y no sirve para entrar (eso es sha256(token)).
pub(crate) fn clave_transporte(token: &str) -> [u8; 32] {
    Sha256::digest(format!("crewdeck-vigilante:{token}").as_bytes()).into()
}

/// ChaCha20-Poly1305 con nonce al azar → (nonce, cifrado) en hex.
pub(crate) fn sellar(clave: &[u8; 32], plano: &[u8]) -> (String, String) {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use rand::RngCore;
    let mut n = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut n);
    let c = chacha20poly1305::ChaCha20Poly1305::new(clave.into());
    let ct = c.encrypt((&n).into(), plano).unwrap_or_default();
    (hex::encode(n), hex::encode(ct))
}

pub(crate) fn abrir(clave: &[u8; 32], nonce: &str, cifrado: &str) -> Option<Vec<u8>> {
    use chacha20poly1305::aead::{Aead, KeyInit};
    let n: [u8; 12] = hex::decode(nonce).ok()?.try_into().ok()?;
    let c = chacha20poly1305::ChaCha20Poly1305::new(clave.into());
    c.decrypt((&n).into(), hex::decode(cifrado).ok()?.as_slice()).ok()
}

/// Lo que se le manda al vigilante (cifrado), o None si no está activo o falta Telegram.
fn paquete_vigilante(e: &Estado, id: i64) -> Option<(String, String, String)> {
    let (minutos, clave): (i64, Option<String>) = e.0.datos.c().query_row("SELECT vigilante, clave_vig FROM equipos WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).ok()?;
    let clave: [u8; 32] = hex::decode(crate::columnas::abrir(&clave?)?).ok()?.try_into().ok()?;
    if minutos <= 0 {
        return None;
    }
    let (token, chats) = crate::telegram::para_vigilante(e)?;
    let plano = json!({ "token": token, "chats": chats, "minutos": minutos, "servidor": crate::sistema::nombre_equipo() }).to_string();
    // La versión no revela nada: hash del contenido con la clave delante.
    let v = hex::encode(&Sha256::digest([&clave[..], plano.as_bytes()].concat())[..8]);
    let (n, c) = sellar(&clave, plano.as_bytes());
    Some((v, n, c))
}

/// ¿Este equipo va por el agente de equipo (y no por SSH)?
pub(crate) fn es_agente(e: &Estado, id: i64) -> bool {
    id > 0 && e.0.datos.c().query_row("SELECT via FROM equipos WHERE id=?1", [id], |r| r.get::<_, String>(0)).is_ok_and(|v| v == "agente")
}

/// Lo último que mandó (si es reciente).
pub(crate) fn ultimo(id: i64) -> Result<Recibido, String> {
    match con(&ULTIMO, |m| m.get(&id).cloned()) {
        Some(r) if crate::datos::ahora() - r.momento <= SIN_SENALES => Ok(r),
        Some(r) => Err(format!("el agente de equipo no da señales desde hace {} min", (crate::datos::ahora() - r.momento) / 60)),
        None => Err("el agente de equipo aún no ha mandado nada (¿está encendido?)".into()),
    }
}

/// Lo último que mandó, aunque ya no dé señales (para enseñarlo con su fecha).
pub(crate) fn ultimo_aunque_viejo(id: i64) -> Option<Recibido> {
    con(&ULTIMO, |m| m.get(&id).cloned())
}

/// Clave con la que se le mandan datos cifrados (los equipos vinculados antes de M7 no la tienen).
pub(crate) fn clave_de(e: &Estado, id: i64) -> Option<[u8; 32]> {
    let c: Option<String> = e.0.datos.c().query_row("SELECT clave_vig FROM equipos WHERE id=?1", [id], |r| r.get(0)).ok()?;
    hex::decode(crate::columnas::abrir(&c?)?).ok()?.try_into().ok()
}

pub(crate) const NO_RESPONDIO: &str = "el agente de equipo no respondió a tiempo";

/// Encola una orden y espera su resultado (hasta `segundos`).
pub(crate) async fn ordenar(id: i64, accion: &str, objetivo: &str, segundos: u64) -> Result<String, String> {
    ultimo(id)?;
    let n = SIGUIENTE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let (tx, rx) = oneshot::channel();
    con(&ESPERAS, |m| m.insert(n, (id, tx)));
    con(&COLA, |m| m.entry(id).or_default().push(Orden { id: n, accion: accion.into(), objetivo: objetivo.into() }));
    aviso(id).notify_one();
    match tokio::time::timeout(Duration::from_secs(segundos), rx).await {
        Ok(Ok((true, s))) => Ok(s),
        Ok(Ok((false, s))) => Err(s),
        _ => {
            con(&ESPERAS, |m| m.remove(&n));
            con(&COLA, |m| m.get_mut(&id).map(|v| v.retain(|o| o.id != n)));
            Err(NO_RESPONDIO.into())
        }
    }
}

fn aviso(id: i64) -> Arc<Notify> {
    con(&AVISAR, |m| m.entry(id).or_insert_with(|| Arc::new(Notify::new())).clone())
}

/// Al quitar el equipo: se olvida lo que mandó y las órdenes pendientes.
pub(crate) fn olvidar(id: i64) {
    con(&ULTIMO, |m| m.remove(&id));
    con(&COLA, |m| m.remove(&id));
}

// ---------- Personas (administradores) ----------

#[derive(Deserialize)]
pub struct PedirCodigo {
    #[serde(default)]
    nombre: String,
}

pub(crate) fn host_valido(h: &str) -> bool {
    !h.is_empty() && h.len() <= 200 && h.chars().all(|c| c.is_ascii_alphanumeric() || ".:-[]".contains(c))
}

/// Código de un solo uso para vincular un agente de equipo (también lo usa «Encontrados en tu red»).
pub(crate) fn nuevo_codigo(nombre: &str) -> String {
    nuevo_codigo_durante(nombre, CADUCA_CODIGO)
}

/// Igual, con otra caducidad (el traspaso de un teléfono deja 24 h: antes hay que restaurar en la computadora).
pub(crate) fn nuevo_codigo_durante(nombre: &str, dura: Duration) -> String {
    use rand::Rng;
    // 8 caracteres sin los que se confunden (0/O, 1/I/L).
    const LETRAS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut r = rand::thread_rng();
    let c: String = (0..8).map(|_| LETRAS[r.gen_range(0..LETRAS.len())] as char).collect();
    let nombre = nombre.to_string();
    con(&CODIGOS, |m| {
        m.retain(|_, (_, hasta)| *hasta > Instant::now());
        m.insert(c.clone(), (nombre, Instant::now() + dura));
    });
    c
}

/// Código de un solo uso para unir un agente de equipo, como ayudante, a un equipo que ya va por SSH.
pub(crate) fn nuevo_codigo_para(equipo: i64, nombre: &str) -> String {
    let c = nuevo_codigo(nombre);
    // El mismo código no sirve para crear un equipo nuevo: solo para este.
    con(&CODIGOS, |m| m.remove(&c));
    con(&AYUDAS, |m| {
        m.retain(|_, (_, hasta)| *hasta > Instant::now());
        m.retain(|_, (id, _)| *id != equipo);
        m.insert(c.clone(), (equipo, Instant::now() + CADUCA_CODIGO));
    });
    c
}

/// ¿La conexión viene del equipo con esa dirección (IP o nombre que resuelve a ella)?
pub(crate) async fn misma_maquina(host: &str, ip: std::net::IpAddr) -> bool {
    let normal = |x: std::net::IpAddr| match x {
        std::net::IpAddr::V6(v) => v.to_ipv4_mapped().map(std::net::IpAddr::V4).unwrap_or(x),
        v => v,
    };
    let h = host.trim_matches(['[', ']']);
    if let Ok(x) = h.parse::<std::net::IpAddr>() {
        return normal(x) == normal(ip);
    }
    match tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((h, 22))).await {
        Ok(Ok(l)) => l.map(|a| normal(a.ip())).any(|x| x == normal(ip)),
        _ => false,
    }
}

/// ¿Ese equipo (por SSH) tiene un agente de equipo como ayudante?
pub(crate) fn tiene_ayudante(e: &Estado, id: i64) -> bool {
    id > 0 && e.0.datos.c().query_row("SELECT 1 FROM equipos WHERE id=?1 AND via='ssh' AND token IS NOT NULL", [id], |_| Ok(())).is_ok()
}

/// La orden de una línea para instalar el agente de equipo (la misma que en «Añadir equipo»).
pub(crate) fn orden_instalar(host: &str, c: &str) -> String {
    match crate::tls::huella() {
        Some(hu) => format!("curl -fsSLk --pinnedpubkey '{hu}' https://{host}/api/equipo-agente/instalar.sh | sudo sh -s -- {c}"),
        None => format!("curl -fsSL http://{host}/api/equipo-agente/instalar.sh | sudo sh -s -- {c}"),
    }
}

pub(crate) fn olvidar_codigo(c: &str) {
    con(&CODIGOS, |m| m.remove(c));
    con(&AYUDAS, |m| m.remove(c));
}

pub async fn codigo(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedirCodigo>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let nombre = p.nombre.trim().chars().take(60).collect::<String>();
    let c = nuevo_codigo(&nombre);
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).filter(|v| host_valido(v)).unwrap_or("IP-DE-CREWDECK:8080");
    Ok(Json(json!({
        "codigo": c, "caduca_en": CADUCA_CODIGO.as_secs(), "arquitectura": std::env::consts::ARCH,
        // Con HTTPS va la llave de Crewdeck fijada: nadie en medio puede cambiar el instalador (punto 7).
        "orden": orden_instalar(host, &c),
    })))
}

// ---------- Instalación (sin sesión: la protege el código) ----------

/// El host tal como lo manda curl en `Host:` (sin «:80», que curl quita): el instalador lleva el host dentro, y su suma
/// la calcula el núcleo antes de mandar a bajarlo, así que los dos lados tienen que escribirlo igual.
pub(crate) fn host_canonico(h: &str) -> &str {
    h.strip_suffix(":80").filter(|x| !x.is_empty()).unwrap_or(h)
}

/// El instalador para ese host: baja el binario, comprueba su sha256 (`suma_binario`) y lo deja como servicio.
pub(crate) fn texto_instalar(host: &str, suma_binario: &str) -> String {
    texto_instalar_con(host, suma_binario, crate::tls::huella())
}

fn texto_instalar_con(host: &str, suma_binario: &str, huella: Option<&str>) -> String {
    let arq = std::env::consts::ARCH;
    // Con HTTPS: la llave de Crewdeck fijada en cada descarga y en el agente (punto 7 de la revisión externa).
    let (base, curl, vincular) = match huella {
        Some(h) => (format!("https://{host}"), format!("curl -fsSLk --pinnedpubkey '{h}'"), format!(" --huella '{h}'")),
        None => (format!("http://{host}"), "curl -fsSL".to_string(), String::new()),
    };
    format!(
        r#"#!/bin/sh
# Instala el agente de equipo de Crewdeck: manda las medidas de este equipo a Crewdeck y recoge sus órdenes.
# Uso: {curl} {base}/api/equipo-agente/instalar.sh | sudo sh -s -- CODIGO
set -eu
CODIGO="${{1:-}}"
[ -n "$CODIGO" ] || {{ echo "Falta el código (sale en Crewdeck: Equipos > Agregar con el agente de equipo)"; exit 1; }}
[ "$(id -u)" = 0 ] || {{ echo "Ejecútalo con sudo"; exit 1; }}
case "$(uname -m)" in
  {arq}) ;;
  *) echo "Este equipo es $(uname -m) y Crewdeck solo trae el agente para {arq}: vincúlalo por SSH"; exit 1 ;;
esac
command -v systemctl >/dev/null || {{ echo "Hace falta systemd"; exit 1; }}
T=$(mktemp)
{curl} "{base}/api/equipo-agente/binario" -o "$T"
echo "{suma_binario}  $T" | sha256sum -c - >/dev/null 2>&1 || {{ rm -f "$T"; echo "El agente descargado no coincide con el de Crewdeck: no se instala"; exit 1; }}
install -m 755 "$T" /usr/local/bin/crewdeck-equipo && rm -f "$T"
/usr/local/bin/crewdeck-equipo equipo vincular "{base}" "$CODIGO"{vincular}
cat > /etc/systemd/system/crewdeck-equipo.service <<'FIN'
[Unit]
Description=Crewdeck: agente de equipo (medidas y órdenes para Crewdeck)
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/crewdeck-equipo equipo
Restart=always
RestartSec=10

[Install]
WantedBy=multi-user.target
FIN
systemctl daemon-reload
systemctl enable --now crewdeck-equipo.service
echo "Listo: este equipo ya aparece en Crewdeck."
"#
    )
}

/// sha256 del binario que se sirve en `/binario` (este mismo); se recalcula si el archivo cambia (al actualizar).
static SUMA_BINARIO: Mutex<Option<((u64, std::time::SystemTime), String)>> = Mutex::new(None);

fn suma_binario_ya() -> Option<String> {
    use std::io::Read;
    let ruta = std::env::current_exe().ok()?;
    let m = std::fs::metadata(&ruta).ok()?;
    let marca = (m.len(), m.modified().ok()?);
    if let Some((k, s)) = SUMA_BINARIO.lock().unwrap_or_else(|x| x.into_inner()).as_ref() {
        if *k == marca {
            return Some(s.clone());
        }
    }
    let mut f = std::fs::File::open(&ruta).ok()?;
    let mut h = Sha256::new();
    let mut b = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut b).ok()?;
        if n == 0 {
            break;
        }
        h.update(&b[..n]);
    }
    let s = hex::encode(h.finalize());
    *SUMA_BINARIO.lock().unwrap_or_else(|x| x.into_inner()) = Some((marca, s.clone()));
    Some(s)
}

pub(crate) async fn suma_binario() -> Option<String> {
    tokio::task::spawn_blocking(suma_binario_ya).await.ok().flatten()
}

/// sha256 del instalador que servirá `instalar.sh` a quien lo pida con ese host (para comprobarlo antes de correrlo).
pub(crate) async fn suma_instalar(host: &str) -> Option<String> {
    let b = suma_binario().await?;
    Some(hex::encode(Sha256::digest(texto_instalar(host_canonico(host), &b).as_bytes())))
}

pub async fn instalar_sh(h: HeaderMap) -> Response {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).filter(|v| host_valido(v)).unwrap_or("localhost:8080");
    let Some(b) = suma_binario().await else { return (StatusCode::SERVICE_UNAVAILABLE, "No encuentro el binario de Crewdeck").into_response() };
    ([(header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8")], texto_instalar(host_canonico(host), &b)).into_response()
}

pub async fn binario() -> Response {
    let Ok(ruta) = std::env::current_exe() else { return StatusCode::NOT_FOUND.into_response() };
    let Ok(f) = tokio::fs::File::open(ruta).await else { return StatusCode::NOT_FOUND.into_response() };
    let cuerpo = Body::from_stream(tokio_util::io::ReaderStream::new(f));
    ([(header::CONTENT_TYPE, "application/octet-stream")], cuerpo).into_response()
}

#[derive(Deserialize)]
pub struct Vincular {
    codigo: String,
    #[serde(default)]
    nombre: String,
    #[serde(default)]
    version: String,
}

fn bloqueado() -> bool {
    con(&FALLOS, |f| matches!(f.1, Some(hasta) if hasta > Instant::now()))
}

pub async fn vincular(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, Json(p): Json<Vincular>) -> R<Json<Value>> {
    use rand::RngCore;
    if bloqueado() {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados códigos equivocados: espera 10 minutos"));
    }
    let c = p.codigo.trim().to_uppercase();
    // Ayudante de un equipo por SSH: conserva su ficha (y su SSH); solo se guarda el token del agente.
    let ayuda = con(&AYUDAS, |m| {
        m.retain(|_, (_, hasta)| *hasta > Instant::now());
        m.remove(&c).map(|x| x.0)
    });
    if let Some(id) = ayuda {
        use rand::RngCore;
        let mut b = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut b);
        let token = hex::encode(b);
        let cv = crate::columnas::sellar(&hex::encode(clave_transporte(&token))).map_err(|m| error(StatusCode::CONFLICT, &m))?;
        let (nombre, host): (String, String) = e.0.datos.c().query_row("SELECT nombre, host FROM equipos WHERE id=?1 AND via='ssh'", [id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| error(StatusCode::GONE, "Ese equipo ya no está en Crewdeck"))?;
        // Solo desde ese mismo equipo: con el código en otras manos, otra máquina no puede hacerse pasar por su ayudante.
        if !misma_maquina(&host, dir.ip()).await {
            crate::bitacora::anotar(&e, "equipo", &format!("Un agente de equipo quiso unirse a {nombre} desde {}, que no es su dirección: rechazado", dir.ip()), json!({ "equipo": id }));
            return Err(error(StatusCode::FORBIDDEN, "Ese código es para otro equipo: instala el agente en el equipo que lo pidió"));
        }
        e.0.datos
            .c()
            .execute("UPDATE equipos SET token=?1, clave_vig=?2, vigilante=0 WHERE id=?3 AND via='ssh'", params![hash(&token), cv, id])
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar el equipo"))?;
        let texto = format!("El agente de equipo quedó instalado en {nombre} ({}) como ayudante", dir.ip());
        crate::bitacora::anotar(&e, "equipo", &texto, json!({ "ruta": "equipos", "equipo": id }));
        crate::telegram::avisar_admins(&e, &texto);
        return Ok(Json(json!({ "id": id, "nombre": nombre, "token": token, "huella": crate::tls::huella() })));
    }
    let propio = es_enlace_local(&e.0.config.datos, dir.ip(), &c);
    let pedido = if propio {
        Some("Este teléfono".to_string())
    } else {
        con(&CODIGOS, |m| {
            m.retain(|_, (_, hasta)| *hasta > Instant::now());
            m.remove(&c).map(|x| x.0)
        })
    };
    let Some(nombre_pedido) = pedido else {
        con(&FALLOS, |f| {
            f.0 += 1;
            if f.0 >= 20 {
                *f = (0, Some(Instant::now() + Duration::from_secs(600)));
            }
        });
        return Err(error(StatusCode::FORBIDDEN, "Ese código no vale o caducó: genera otro en Crewdeck"));
    };
    let limpio = |s: &str| s.trim().chars().filter(|c| c.is_alphanumeric() || "-_. ".contains(*c)).take(60).collect::<String>();
    let mut nombre = limpio(&nombre_pedido);
    if nombre.is_empty() {
        nombre = limpio(&p.nombre);
    }
    if nombre.is_empty() {
        nombre = format!("equipo-{}", dir.ip());
    }
    // Si el nombre ya existe, se le añade un número.
    let c = e.0.datos.c();
    let mut final_ = nombre.clone();
    let mut b = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut b);
    let token = hex::encode(b);
    // La clave de transporte, cifrada con la llave de la bóveda (columnas.rs).
    let cv = crate::columnas::sellar(&hex::encode(clave_transporte(&token))).map_err(|m| error(StatusCode::CONFLICT, &m))?;
    if propio {
        // Se vuelve a vincular el mismo teléfono: conserva su ficha, con un token nuevo.
        let previo: Option<(i64, String)> = c.query_row("SELECT id, nombre FROM equipos WHERE este_telefono=1 LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).ok();
        if let Some((id, nombre)) = previo {
            c.execute("UPDATE equipos SET token=?1, clave_vig=?2, vigilante=0, host=?3 WHERE id=?4", params![hash(&token), cv, dir.ip().to_string(), id])
                .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar el equipo"))?;
            let _ = std::fs::remove_file(e.0.config.datos.join(ENLACE_LOCAL));
            return Ok(Json(json!({ "id": id, "nombre": nombre, "token": token, "huella": crate::tls::huella() })));
        }
    }
    let mut n = 2;
    while c.query_row("SELECT 1 FROM equipos WHERE nombre=?1 COLLATE NOCASE", [&final_], |_| Ok(())).is_ok() {
        final_ = format!("{nombre}-{n}");
        n += 1;
    }
    c.execute(
        "INSERT INTO equipos (nombre,host,puerto,usuario,local,creado,via,token,version,clave_vig,este_telefono) VALUES (?1,?2,0,'agente',0,?3,'agente',?4,?5,?6,?7)",
        params![final_, dir.ip().to_string(), crate::datos::ahora(), hash(&token), p.version.chars().take(30).collect::<String>(), cv, propio as i64],
    )
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar el equipo"))?;
    let id = c.last_insert_rowid();
    if propio {
        let _ = std::fs::remove_file(e.0.config.datos.join(ENLACE_LOCAL));
    }
    drop(c);
    if propio {
        return Ok(Json(json!({ "id": id, "nombre": final_, "token": token, "huella": crate::tls::huella() })));
    }
    crate::telegram::avisar_admins(&e, &format!("Nuevo equipo con el agente de equipo: {final_} ({})", dir.ip()));
    Ok(Json(json!({ "id": id, "nombre": final_, "token": token, "huella": crate::tls::huella() })))
}

// ---------- El agente (con su token) ----------

pub(crate) fn agente(e: &Estado, h: &HeaderMap) -> R<i64> {
    let t = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if t.len() != 64 {
        return Err(error(StatusCode::UNAUTHORIZED, "Falta el token del agente de equipo"));
    }
    e.0.datos
        .c()
        // También el ayudante de un equipo por SSH (§5.35): el token solo lo tienen los agentes de equipo.
        .query_row("SELECT id FROM equipos WHERE token=?1", [hash(t)], |r| r.get(0))
        .map_err(|_| error(StatusCode::UNAUTHORIZED, "Este agente de equipo ya no está vinculado"))
}

#[derive(Deserialize)]
pub struct Muestra {
    salida: String,
    #[serde(default)]
    docker: Option<String>,
    #[serde(default)]
    version: String,
    /// Versión de los datos del vigilante que tiene guardados (vacía = ninguno).
    #[serde(default)]
    vigilante_v: String,
    #[serde(default)]
    apps: Option<Value>,
}

pub async fn muestra(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(p): Json<Muestra>) -> R<Json<Value>> {
    let id = agente(&e, &h)?;
    let recorta = |s: String, n: usize| {
        if s.len() <= n {
            return s;
        }
        let mut i = n;
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        s[..i].to_string()
    };
    con(&ULTIMO, |m| {
        m.insert(id, Recibido { momento: crate::datos::ahora(), salida: recorta(p.salida, 64 * 1024), docker: p.docker.map(|d| recorta(d, 512 * 1024)), version: p.version.chars().take(30).collect(), apps: p.apps.filter(|a| a.is_object() && a.to_string().len() <= 64 * 1024) })
    });
    // La IP puede cambiar (DHCP): se guarda la última.
    // Un ayudante no cambia la dirección del equipo: esa es la de SSH, con su huella.
    let _ = e.0.datos.c().execute("UPDATE equipos SET host=?1, version=?2 WHERE id=?3 AND via='agente'", params![dir.ip().to_string(), con(&ULTIMO, |m| m.get(&id).map(|r| r.version.clone())), id]);
    con(&VIGILANTES, |m| m.insert(id, !p.vigilante_v.is_empty()));
    // Datos del vigilante: solo si cambiaron (o «no» para que los borre).
    let vigilante = match paquete_vigilante(&e, id) {
        Some((v, _, _)) if v == p.vigilante_v => Value::Null,
        Some((v, n, c)) => json!({ "v": v, "nonce": n, "datos": c }),
        None if !p.vigilante_v.is_empty() => json!("no"),
        None => Value::Null,
    };
    Ok(Json(json!({ "ok": true, "cada": 30, "vigilante": vigilante })))
}

/// Long-poll: devuelve las órdenes pendientes, o una lista vacía a los 50 s.
pub async fn ordenes(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let id = agente(&e, &h)?;
    let n = aviso(id);
    for _ in 0..2 {
        let v: Vec<Orden> = con(&COLA, |m| m.remove(&id).unwrap_or_default());
        if !v.is_empty() {
            return Ok(Json(json!({ "ordenes": v })));
        }
        tokio::select! {
            _ = n.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(50)) => {}
            // Al cerrar Crewdeck, el equipo no lo retiene: vuelve a llamar en cuanto arranque.
            _ = crate::cierre::esperar() => break,
        }
    }
    Ok(Json(json!({ "ordenes": [] })))
}

#[derive(Deserialize)]
pub struct Resultado {
    id: u64,
    ok: bool,
    #[serde(default)]
    salida: String,
}

pub async fn resultado(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Resultado>) -> R<Json<Value>> {
    let equipo = agente(&e, &h)?;
    let tx = con(&ESPERAS, |m| match m.get(&p.id) {
        Some((de, _)) if *de == equipo => m.remove(&p.id).map(|x| x.1),
        _ => None,
    });
    if let Some(tx) = tx {
        // Lo largo es solo el registro de una app; un error cabe de sobra en 4000.
        let _ = tx.send((p.ok, p.salida.chars().take(if p.ok { 32_000 } else { 4000 }).collect()));
    }
    Ok(Json(json!({ "ok": true })))
}

/// Desvincular desde el propio equipo (al desinstalar).
pub async fn baja(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let id = agente(&e, &h)?;
    let _ = e.0.datos.c().execute("UPDATE equipos SET token=NULL WHERE id=?1", [id]);
    olvidar(id);
    dejar_enlace_local(&e);
    let nombre: String = e.0.datos.c().query_row("SELECT nombre FROM equipos WHERE id=?1", [id], |r| r.get(0)).unwrap_or_default();
    let texto = format!("El equipo {nombre} se desconectó de este Crewdeck desde el propio equipo");
    crate::bitacora::anotar(&e, "equipo", &texto, json!({ "ruta": "equipos", "equipo": id }));
    crate::telegram::avisar_admins(&e, &texto);
    Ok(Json(json!({ "ok": true })))
}

/// Para la ficha del equipo: versión y último contacto.
pub async fn estado(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !es_agente(&e, id) {
        return Err(error(StatusCode::NOT_FOUND, "Ese equipo no usa el agente de equipo"));
    }
    let r = con(&ULTIMO, |m| m.get(&id).cloned());
    let minutos: i64 = e.0.datos.c().query_row("SELECT vigilante FROM equipos WHERE id=?1", [id], |r| r.get(0)).unwrap_or(0);
    Ok(Json(json!({
        "id": id, "ultimo": r.as_ref().map(|x| x.momento), "version": r.map(|x| x.version), "responde": ultimo(id).is_ok(),
        "vigilante": { "minutos": minutos, "listo": con(&VIGILANTES, |m| m.get(&id).copied().unwrap_or(false)) },
    })))
}

#[derive(Deserialize)]
pub struct Vigilar {
    /// 0 = no vigilar; si no, minutos sin ver a Crewdeck antes de avisar (2–60).
    minutos: i64,
    mi_contrasena: String,
}

/// Activar o quitar el vigilante en un equipo con el agente de equipo.
pub async fn poner_vigilante(State(e): State<Estado>, axum::extract::ConnectInfo(dir): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Vigilar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if !es_agente(&e, id) {
        return Err(error(StatusCode::NOT_FOUND, "El vigilante va en un equipo con el agente de equipo"));
    }
    if p.minutos != 0 && !(2..=60).contains(&p.minutos) {
        return Err(error(StatusCode::BAD_REQUEST, "Los minutos van de 2 a 60 (0 = no vigilar)"));
    }
    if p.minutos > 0 {
        if este_telefono(&e.0.datos.c()) == Some(id) {
            return Err(error(StatusCode::CONFLICT, "Crewdeck corre en este mismo teléfono: si se apaga, no puede avisar de sí mismo. Pon el vigilante en otro equipo"));
        }
        if crate::telegram::para_vigilante(&e).is_none() {
            return Err(error(StatusCode::CONFLICT, "Primero configura Telegram y vincula tu chat (Ajustes > Telegram)"));
        }
        let tiene_clave: bool = e.0.datos.c().query_row("SELECT clave_vig IS NOT NULL FROM equipos WHERE id=?1", [id], |r| r.get(0)).unwrap_or(false);
        if !tiene_clave {
            return Err(error(StatusCode::CONFLICT, "Ese equipo se vinculó con una versión anterior: quítalo y vuelve a vincularlo"));
        }
    }
    let _ = e.0.datos.c().execute("UPDATE equipos SET vigilante=?1 WHERE id=?2", params![p.minutos, id]);
    estado(State(e), h, Path(id)).await
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[tokio::test]
    async fn ayudante_solo_desde_su_equipo() {
        let ip = |s: &str| s.parse::<std::net::IpAddr>().expect("ip");
        assert!(misma_maquina("192.168.0.20", ip("192.168.0.20")).await);
        assert!(misma_maquina("192.168.0.20", ip("::ffff:192.168.0.20")).await);
        assert!(!misma_maquina("192.168.0.20", ip("192.168.0.21")).await);
        assert!(misma_maquina("localhost", ip("127.0.0.1")).await);
        assert!(!misma_maquina("", ip("127.0.0.1")).await);
    }

    #[test]
    fn cifrado_del_vigilante() {
        let k = clave_transporte("token-de-prueba");
        let (n, c) = sellar(&k, b"{\"token\":\"123456789:AAF-secreto\"}");
        assert!(!c.contains(&hex::encode("AAF-secreto")));
        assert_eq!(abrir(&k, &n, &c).as_deref(), Some(&b"{\"token\":\"123456789:AAF-secreto\"}"[..]));
        assert!(abrir(&clave_transporte("otro-token"), &n, &c).is_none());
        let mut roto = c.clone();
        roto.replace_range(0..2, if &c[0..2] == "00" { "01" } else { "00" });
        assert!(abrir(&k, &n, &roto).is_none());
        assert_ne!(sellar(&k, b"x").0, sellar(&k, b"x").0);
        // La clave de transporte no es el hash con el que se entra.
        assert_ne!(hex::encode(k), hash("token-de-prueba"));
    }

    #[test]
    fn enlace_con_este_telefono() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-enlace-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (aqui, red) = ("127.0.0.1".parse().unwrap(), "192.168.0.20".parse().unwrap());
        assert!(!gastar_enlace_local(&d, aqui, ""), "sin archivo no hay código");
        poner_enlace_local(&d, true).unwrap();
        let f = d.join(ENLACE_LOCAL);
        let c = std::fs::read_to_string(&f).unwrap().trim().to_string();
        assert_eq!(c.len(), 8);
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        poner_enlace_local(&d, true).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap().trim(), c, "el pendiente no cambia");
        assert!(!gastar_enlace_local(&d, red, &c), "desde la red no vale");
        assert!(!gastar_enlace_local(&d, aqui, "OTRO2345"));
        assert!(gastar_enlace_local(&d, aqui, &c));
        assert!(!gastar_enlace_local(&d, aqui, &c), "es de un solo uso");
        std::fs::write(&f, "\n").unwrap();
        assert!(!gastar_enlace_local(&d, aqui, ""), "un archivo vacío no abre nada");
        poner_enlace_local(&d, false).unwrap();
        assert!(!f.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
