//! Encargo 57b (PLAN-FASE7 §57; DISENO §5.26): sincronizar una carpeta con una computadora usando Syncthing.
//!
//! - **Root** solo instala el paquete (`instalar.rs`, componente «syncthing»), deja un archivo fijo para el servicio
//!   del paquete (`syncthing@crewdeck`: interfaz en un socket Unix dentro de una carpeta 0700 del usuario crewdeck, sin
//!   carpeta por defecto ni autoactualización), lo enciende y abre sus puertos si el cortafuegos está activo. No lee
//!   nada que escriba el núcleo. Ningún otro usuario del equipo puede abrir la interfaz (antes escuchaba en
//!   127.0.0.1:8385 y, hasta la primera visita al panel, sin contraseña).
//! - **El núcleo** (usuario crewdeck, el mismo que corre Syncthing) lee la clave de la API de la configuración de
//!   Syncthing y lo maneja por su API REST: apaga el anuncio global, los relevos y las estadísticas, acepta la
//!   computadora que pega el usuario y le comparte su carpeta personal (o, si es administrador, una carpeta de Crewdeck).
//! - Una carpeta de Syncthing por carpeta de Crewdeck (`crewdeck-p<usuario>` o `crewdeck-c<carpeta>`), con todas las
//!   computadoras que la sincronizan y versiones simples de 30 días (papelera).

use crate::api::{error, usuario_actual, Estado, R};
use crate::datos::Usuario;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;

pub const DROPIN: &str = "/etc/systemd/system/syncthing@crewdeck.service.d/crewdeck.conf";
/// El socket de la interfaz. Su carpeta la crea systemd al arrancar el servicio (`RuntimeDirectory`), con dueño
/// crewdeck y permisos 0700: así root no tiene que crear ni cambiar de dueño nada dentro de una carpeta de crewdeck.
pub const SOCKET_GUI: &str = "/run/crewdeck-syncthing/gui.sock";
/// Lo que root escribe para el servicio del paquete: siempre lo mismo.
pub const TEXTO_DROPIN: &str = "# Crewdeck (encargo 57b): Syncthing del usuario crewdeck, manejado desde el panel.\n# La interfaz solo escucha en un socket Unix que únicamente puede abrir el usuario crewdeck.\n[Service]\nRuntimeDirectory=crewdeck-syncthing\nRuntimeDirectoryMode=0700\nEnvironment=STGUIADDRESS=unix:///run/crewdeck-syncthing/gui.sock\nEnvironment=STNODEFAULTFOLDER=1\nEnvironment=STNOUPGRADE=1\n";
const DIAS_AVISO: i64 = 7;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS sincronizadas (
            id INTEGER PRIMARY KEY,
            usuario INTEGER NOT NULL,
            nombre TEXT NOT NULL,
            dispositivo TEXT NOT NULL,
            carpeta_tipo TEXT NOT NULL,
            carpeta_id INTEGER NOT NULL DEFAULT 0,
            creado INTEGER NOT NULL,
            UNIQUE (dispositivo, carpeta_tipo, carpeta_id)
        );",
    )
}

/// (dirección base, socket): por defecto, el socket Unix; `CREWDECK_SYNCTHING` (pruebas) apunta a un Syncthing falso por TCP.
fn base() -> (String, Option<&'static str>) {
    match std::env::var("CREWDECK_SYNCTHING") {
        Ok(u) => (u, None),
        Err(_) => ("http://localhost".into(), Some(SOCKET_GUI)),
    }
}

/// ¿Instalado con el archivo viejo (interfaz en un puerto TCP)? Lo puede mirar el núcleo: el archivo es 0644.
pub(crate) fn dropin_viejo(texto: Option<&str>) -> bool {
    texto.is_some_and(|t| t != TEXTO_DROPIN)
}

/// La clave de la API, de la configuración de Syncthing del usuario crewdeck (versiones nuevas y viejas).
fn clave() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    for r in [".local/state/syncthing/config.xml", ".config/syncthing/config.xml"] {
        if let Ok(s) = std::fs::read_to_string(std::path::Path::new(&home).join(r)) {
            if let Some(k) = s.split_once("<apikey>").and_then(|(_, x)| x.split_once("</apikey>")).map(|(k, _)| k.trim().to_string()).filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')) {
                return Some(k);
            }
        }
    }
    None
}

fn citar(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r"))
}

/// Una petición a la API REST de Syncthing con curl (la clave va por la entrada, nunca en la línea de órdenes).
async fn st(metodo: &str, ruta: &str, cuerpo: Option<&Value>) -> Result<Value, String> {
    use tokio::io::AsyncWriteExt;
    let k = clave().ok_or("Syncthing no está instalado o aún no ha arrancado")?;
    let (url, socket) = base();
    let mut conf = format!(
        "url = {}\nrequest = {metodo}\nsilent\nshow-error\nmax-time = 15\nheader = \"Content-Type: application/json\"\nheader = {}\nwrite-out = \"\\n%{{http_code}}\"\n",
        citar(&format!("{url}{ruta}")),
        citar(&format!("X-API-Key: {k}"))
    );
    if let Some(s) = socket {
        conf.push_str(&format!("unix-socket = {}\n", citar(s)));
    }
    if let Some(c) = cuerpo {
        conf.push_str(&format!("data-binary = {}\n", citar(&c.to_string())));
    }
    let mut h = tokio::process::Command::new("curl")
        .args(["-K", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "falta curl".to_string())?;
    if let Some(mut si) = h.stdin.take() {
        si.write_all(conf.as_bytes()).await.map_err(|x| x.to_string())?;
    }
    let o = h.wait_with_output().await.map_err(|x| x.to_string())?;
    let t = String::from_utf8_lossy(&o.stdout);
    let (cuerpo, codigo) = t.rsplit_once('\n').unwrap_or(("", t.as_ref()));
    match codigo.trim() {
        c if c.starts_with('2') => Ok(serde_json::from_str(cuerpo).unwrap_or(Value::Null)),
        "000" | "" => Err("Syncthing no responde (¿está encendido?)".into()),
        c => Err(format!("Syncthing respondió {c}: {}", cuerpo.trim().chars().take(200).collect::<String>())),
    }
}

/// ID de dispositivo de Syncthing: 8 grupos de 7 caracteres A–Z y 2–7. Acepta espacios, minúsculas y sin guiones.
pub(crate) fn id_dispositivo(s: &str) -> Option<String> {
    let t: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    if t.len() != 56 || !t.chars().all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c)) {
        return None;
    }
    Some(t.as_bytes().chunks(7).map(|x| String::from_utf8_lossy(x).to_string()).collect::<Vec<_>>().join("-"))
}

fn id_carpeta(tipo: &str, id: i64) -> String {
    if tipo == "personal" { format!("crewdeck-p{id}") } else { format!("crewdeck-c{id}") }
}

/// Lo que se apaga para que nada pase por servidores de fuera.
fn opciones_privadas() -> Value {
    json!({
        "globalAnnounceEnabled": false, "relaysEnabled": false, "natEnabled": false, "localAnnounceEnabled": true,
        "urAccepted": -1, "crashReportingEnabled": false, "autoUpgradeIntervalH": 0
    })
}

/// Defensa extra: la interfaz ya solo escucha en un socket que nadie más puede abrir, pero si alguna vez volviera a un
/// puerto (a mano, o el archivo viejo), sin usuario la manejaría cualquier programa de este equipo. Se le pone un
/// usuario con una contraseña aleatoria que nadie guarda: el núcleo entra con la clave de la API. Solo si no tiene.
async fn cerrar_interfaz() {
    let Ok(g) = st("GET", "/rest/config/gui", None).await else { return };
    if g["user"].as_str().is_some_and(|u| !u.is_empty()) && g["password"].as_str().is_some_and(|p| !p.is_empty()) {
        return;
    }
    let mut b = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    if let Err(m) = st("PATCH", "/rest/config/gui", Some(&json!({ "user": "crewdeck", "password": hex::encode(b) }))).await {
        eprintln!("Syncthing: no se pudo poner usuario a la interfaz: {m}");
    }
}

/// La carpeta de Syncthing para una carpeta de Crewdeck, con las computadoras que la sincronizan.
fn carpeta_st(id: &str, etiqueta: &str, ruta: &str, dispositivos: &[String]) -> Value {
    json!({
        "id": id, "label": etiqueta, "path": ruta, "type": "sendreceive", "fsWatcherEnabled": true, "rescanIntervalS": 3600,
        "devices": dispositivos.iter().map(|d| json!({ "deviceID": d })).collect::<Vec<_>>(),
        "versioning": { "type": "trashcan", "params": { "cleanoutDays": "30" } }
    })
}

/// Las carpetas que puede sincronizar este usuario: la personal; un administrador, también las de Crewdeck.
fn carpetas_de(e: &Estado, u: &Usuario) -> Vec<(String, i64, String, String)> {
    let mut v = vec![("personal".to_string(), u.id, format!("Mi carpeta ({})", u.usuario), crate::archivos::dir_personal(e, u).to_string_lossy().to_string())];
    if u.rol == "administrador" {
        v.extend(e.0.datos.carpetas().into_iter().map(|c| ("carpeta".to_string(), c.id, c.nombre, c.ruta)));
    }
    v
}

fn filas(e: &Estado) -> Vec<(i64, i64, String, String, String, i64, i64)> {
    let c = e.0.datos.c();
    let Ok(mut s) = c.prepare("SELECT id,usuario,nombre,dispositivo,carpeta_tipo,carpeta_id,creado FROM sincronizadas ORDER BY creado") else { return vec![] };
    s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
}

/// Vuelve a escribir en Syncthing la carpeta `tipo/id` con sus computadoras; sin ninguna, la quita.
async fn poner_carpeta(e: &Estado, tipo: &str, id: i64, etiqueta: &str, ruta: &str) -> Result<(), String> {
    let cid = id_carpeta(tipo, id);
    let devs: Vec<String> = filas(e).into_iter().filter(|f| f.4 == tipo && f.5 == id).map(|f| f.3).collect();
    if devs.is_empty() {
        return st("DELETE", &format!("/rest/config/folders/{cid}"), None).await.map(|_| ()).or(Ok(()));
    }
    st("PUT", &format!("/rest/config/folders/{cid}"), Some(&carpeta_st(&cid, etiqueta, ruta, &devs))).await.map(|_| ())
}

// ---------- API ----------

/// GET /api/sincronizar → {instalado, funcionando, id_servidor, qr, computadoras, carpetas}.
pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    if u.rol == "invitado" {
        return Err(error(StatusCode::FORBIDDEN, "Los invitados no pueden sincronizar carpetas"));
    }
    let carpetas: Vec<Value> = carpetas_de(&e, &u).into_iter().map(|(t, id, n, _)| json!({ "tipo": t, "id": id, "nombre": n })).collect();
    if clave().is_none() {
        return Ok(Json(json!({ "instalado": false, "funcionando": false, "computadoras": [], "carpetas": carpetas })));
    }
    let estado = st("GET", "/rest/system/status", None).await;
    let Ok(estado) = estado else {
        return Ok(Json(json!({ "instalado": true, "funcionando": false, "error": estado.err(), "computadoras": [], "carpetas": carpetas })));
    };
    // Lo privado se pone cada vez que se mira (si alguien lo cambió a mano, vuelve).
    let _ = st("PATCH", "/rest/config/options", Some(&opciones_privadas())).await;
    cerrar_interfaz().await;
    let yo = estado["myID"].as_str().unwrap_or("").to_string();
    let conexiones = st("GET", "/rest/system/connections", None).await.unwrap_or(Value::Null);
    let stats = st("GET", "/rest/stats/device", None).await.unwrap_or(Value::Null);
    let nombres = |t: &str, id: i64| -> String {
        if t == "personal" {
            e.0.datos.usuario(id).map(|x| format!("Carpeta de {}", x.usuario)).unwrap_or_else(|| "Carpeta personal".into())
        } else {
            e.0.datos.carpetas().into_iter().find(|c| c.id == id).map(|c| c.nombre).unwrap_or_else(|| "Carpeta que ya no está".into())
        }
    };
    let todos = u.rol == "administrador";
    let mut comps = vec![];
    for (id, uid, nombre, dev, tipo, cid, creado) in filas(&e).into_iter().filter(|f| todos || f.1 == u.id) {
        let completado = st("GET", &format!("/rest/db/completion?device={dev}&folder={}", id_carpeta(&tipo, cid)), None).await.ok().and_then(|v| v["completion"].as_f64());
        let ultima = stats[&dev]["lastSeen"].as_str().map(String::from);
        comps.push(json!({
            "id": id, "nombre": nombre, "dispositivo": dev, "mio": uid == u.id,
            "usuario": e.0.datos.usuario(uid).map(|x| x.usuario).unwrap_or_default(),
            "carpeta": { "tipo": tipo, "id": cid, "nombre": nombres(&tipo, cid) },
            "conectada": conexiones["connections"][&dev]["connected"].as_bool().unwrap_or(false),
            "ultima_vez": ultima.filter(|x| !x.starts_with("1970")), "completado": completado, "creado": creado,
        }));
    }
    Ok(Json(json!({
        "instalado": true, "funcionando": true, "id_servidor": yo, "qr": crate::totp::qr_svg(&yo),
        "nombre_servidor": crate::sistema::nombre_equipo(), "computadoras": comps, "carpetas": carpetas,
    })))
}

#[derive(Deserialize)]
pub struct Nueva {
    dispositivo: String,
    nombre: String,
    carpeta: CarpetaPedida,
    #[serde(default)]
    mi_contrasena: String,
}

#[derive(Deserialize)]
pub struct CarpetaPedida {
    tipo: String,
    id: i64,
}

/// POST /api/sincronizar/computadoras {dispositivo, nombre, carpeta:{tipo,id}, mi_contrasena} → 201.
pub async fn agregar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Nueva>) -> R<(StatusCode, Json<Value>)> {
    let u = usuario_actual(&e, &h)?;
    if u.rol == "invitado" {
        return Err(error(StatusCode::FORBIDDEN, "Los invitados no pueden sincronizar carpetas"));
    }
    let dev = id_dispositivo(&p.dispositivo).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Ese ID no parece de Syncthing: son 8 grupos de 7 letras y números (Syncthing → Acciones → Mostrar ID)"))?;
    let nombre: String = p.nombre.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    if nombre.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Ponle un nombre a la computadora"));
    }
    // Solo las carpetas que este usuario puede elegir (la personal, o las de Crewdeck si es administrador).
    let (tipo, cid, etiqueta, ruta) = carpetas_de(&e, &u).into_iter().find(|c| c.0 == p.carpeta.tipo && c.1 == p.carpeta.id).ok_or_else(|| error(StatusCode::FORBIDDEN, "Esa carpeta no la puedes sincronizar"))?;
    crate::api::exigir_contrasena(&e, dir.ip(), u.id, &p.mi_contrasena)?;
    let estado = st("GET", "/rest/system/status", None).await.map_err(|m| error(StatusCode::SERVICE_UNAVAILABLE, &m))?;
    if estado["myID"].as_str() == Some(dev.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese es el ID de este servidor: pega el de tu computadora"));
    }
    let id = {
        let c = e.0.datos.c();
        let ya: Option<i64> = c.query_row("SELECT id FROM sincronizadas WHERE dispositivo=?1 AND carpeta_tipo=?2 AND carpeta_id=?3", params![dev, tipo, cid], |r| r.get(0)).optional().ok().flatten();
        if ya.is_some() {
            return Err(error(StatusCode::CONFLICT, "Esa computadora ya sincroniza esa carpeta"));
        }
        c.execute("INSERT INTO sincronizadas (usuario,nombre,dispositivo,carpeta_tipo,carpeta_id,creado) VALUES (?1,?2,?3,?4,?5,?6)", params![u.id, nombre, dev, tipo, cid, crate::datos::ahora()])
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
        c.last_insert_rowid()
    };
    let r = async {
        st("PATCH", "/rest/config/options", Some(&opciones_privadas())).await?;
        cerrar_interfaz().await;
        st("PUT", &format!("/rest/config/devices/{dev}"), Some(&json!({ "deviceID": dev, "name": nombre, "addresses": ["dynamic"], "autoAcceptFolders": false, "introducer": false }))).await?;
        poner_carpeta(&e, &tipo, cid, &etiqueta, &ruta).await
    }
    .await;
    if let Err(m) = r {
        let _ = e.0.datos.c().execute("DELETE FROM sincronizadas WHERE id=?1", [id]);
        return Err(error(StatusCode::BAD_GATEWAY, &m));
    }
    crate::bitacora::anotar(&e, "sistema", &format!("{} conectó la computadora «{nombre}» para sincronizar «{etiqueta}»", u.usuario), json!({}));
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "dispositivo": dev }))))
}

/// DELETE /api/sincronizar/computadoras/{id}: deja de sincronizar (los archivos se quedan en los dos lados).
pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    filas(&e).into_iter().find(|f| f.0 == id && (f.1 == u.id || u.rol == "administrador")).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa computadora no existe"))?;
    let (nombre, r) = baja(&e, id).await.ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa computadora no existe"))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} dejó de sincronizar con la computadora «{nombre}»", u.usuario), json!({}));
    Ok(Json(json!({ "id": id, "quitado": true, "aviso": r.err() })))
}

/// Quita una sincronización: la fila, la carpeta en Syncthing (con las computadoras que le quedan, o fuera si no
/// queda ninguna) y el dispositivo si ya no comparte nada → (nombre, resultado con Syncthing).
async fn baja(e: &Estado, id: i64) -> Option<(String, Result<(), String>)> {
    let (_, uid, nombre, dev, tipo, cid, _) = filas(e).into_iter().find(|f| f.0 == id)?;
    let _ = e.0.datos.c().execute("DELETE FROM sincronizadas WHERE id=?1", [id]);
    let dueno = e.0.datos.usuario(uid);
    let (etiqueta, ruta) = if tipo == "personal" {
        dueno.as_ref().map(|d| (format!("Mi carpeta ({})", d.usuario), crate::archivos::dir_personal(e, d).to_string_lossy().to_string())).unwrap_or_default()
    } else {
        e.0.datos.carpetas().into_iter().find(|c| c.id == cid).map(|c| (c.nombre, c.ruta)).unwrap_or_default()
    };
    let r = async {
        if ruta.is_empty() {
            st("DELETE", &format!("/rest/config/folders/{}", id_carpeta(&tipo, cid)), None).await.map(|_| ()).or(Ok::<(), String>(()))?;
        } else {
            poner_carpeta(e, &tipo, cid, &etiqueta, &ruta).await?;
        }
        if !filas(e).iter().any(|x| x.3 == dev) {
            let _ = st("DELETE", &format!("/rest/config/devices/{dev}"), None).await;
        }
        Ok::<(), String>(())
    }
    .await;
    crate::monitoreo::aviso_externo(e, 0, "", &format!("sincronizar:{id}"), false, "", &format!("se quitó la computadora «{nombre}»"));
    Some((nombre, r))
}

/// Revisión externa, punto 1: al quitar una cuenta (o bajarle el rol) sus computadoras dejan de sincronizar.
/// `solo_crewdeck`: solo las carpetas de Crewdeck (las que únicamente puede compartir un administrador).
pub(crate) async fn baja_de_usuario(e: &Estado, uid: i64, solo_crewdeck: bool) -> Vec<String> {
    let mut quitadas = vec![];
    for f in filas(e).into_iter().filter(|f| f.1 == uid && (!solo_crewdeck || f.4 != "personal")) {
        if let Some((nombre, _)) = baja(e, f.0).await {
            quitadas.push(nombre);
        }
    }
    quitadas
}

/// Cada hora: una computadora que lleva 7 días sin conectarse abre un aviso; al volver, se cierra.
async fn revisar(e: &Estado) {
    if clave().is_none() {
        return;
    }
    let Ok(stats) = st("GET", "/rest/stats/device", None).await else { return };
    let ahora = crate::datos::ahora();
    for (id, _, nombre, dev, _, _, creado) in filas(e) {
        let visto = stats[&dev]["lastSeen"].as_str().and_then(segundos).filter(|t| *t > 0).unwrap_or(creado);
        crate::monitoreo::aviso_externo(
            e, 0, &crate::sistema::nombre_equipo(), &format!("sincronizar:{id}"), ahora - visto > DIAS_AVISO * 86_400,
            &format!("la computadora «{nombre}» lleva {DIAS_AVISO} días sin sincronizar"), &format!("la computadora «{nombre}» volvió a sincronizar"),
        );
    }
}

/// «2026-12-21T10:00:00Z» o con desfase y fracciones → segundos (UTC). Lo justo para `lastSeen` de Syncthing.
fn segundos(s: &str) -> Option<i64> {
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (an, me, di, ho, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let resto = s.get(19..).unwrap_or("");
    let resto = resto.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let desfase = match resto.chars().next() {
        Some(sg @ ('+' | '-')) => {
            let h: i64 = resto.get(1..3)?.parse().ok()?;
            let m: i64 = resto.get(4..6).and_then(|x| x.parse().ok()).unwrap_or(0);
            (h * 3600 + m * 60) * if sg == '+' { 1 } else { -1 }
        }
        _ => 0,
    };
    // Días desde 1970 (algoritmo de Howard Hinnant).
    let (y, m) = if me <= 2 { (an - 1, me + 9) } else { (an, me - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + di - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let dias = era * 146_097 + doe - 719_468;
    Some(dias * 86_400 + ho * 3600 + mi * 60 + se - desfase)
}

/// Al arrancar, con Syncthing instalado: root pone al día sus puertos en el cortafuegos (solo desde la red local) y, si
/// se instaló con el archivo viejo (interfaz en 127.0.0.1:8385), lo cambia por el del socket y lo reinicia; luego, en
/// cuanto responde, se le pone usuario a la interfaz por si acaso.
async fn al_arrancar_syncthing() {
    if let Ok(texto) = std::fs::read_to_string(DROPIN) {
        let viejo = dropin_viejo(Some(&texto));
        match crate::ayudante::pedir("instalar_syncthing_actualizar", json!({ "que": "syncthing" }), std::time::Duration::from_secs(60)).await {
            Ok(_) if viejo => eprintln!("Syncthing: la interfaz pasa a un socket Unix (antes en 127.0.0.1:8385)"),
            Ok(_) => {}
            Err(m) => eprintln!("Syncthing: no se pudo poner al día (socket de la interfaz y cortafuegos): {m}"),
        }
    }
    if clave().is_none() {
        return;
    }
    for _ in 0..20 {
        if st("GET", "/rest/system/status", None).await.is_ok() {
            cerrar_interfaz().await;
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
    }
}

pub fn al_arrancar(e: Estado) {
    tokio::spawn(al_arrancar_syncthing());
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            revisar(&e).await;
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ids_de_syncthing() {
        let bueno = "MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD";
        assert_eq!(id_dispositivo(bueno).as_deref(), Some(bueno));
        assert_eq!(id_dispositivo(&bueno.to_lowercase().replace('-', " ")).as_deref(), Some(bueno));
        assert_eq!(id_dispositivo(&bueno.replace('-', "")).as_deref(), Some(bueno));
        for malo in ["", "ABC", &bueno[..60], &bueno.replace('M', "1"), &format!("{bueno}-AAAAAAA")] {
            assert!(id_dispositivo(malo).is_none(), "{malo}");
        }
        assert_eq!(id_carpeta("personal", 3), "crewdeck-p3");
        assert_eq!(id_carpeta("carpeta", 7), "crewdeck-c7");
    }

    #[test]
    fn lo_que_se_manda_a_syncthing() {
        let o = opciones_privadas();
        assert_eq!(o["globalAnnounceEnabled"], false);
        assert_eq!(o["relaysEnabled"], false);
        assert_eq!(o["urAccepted"], -1);
        let c = carpeta_st("crewdeck-p1", "Mi carpeta (ana)", "/var/lib/crewdeck/personal/1", &["A".into(), "B".into()]);
        assert_eq!(c["devices"], json!([{ "deviceID": "A" }, { "deviceID": "B" }]));
        assert_eq!(c["versioning"]["params"]["cleanoutDays"], "30");
        assert_eq!(c["type"], "sendreceive");
        assert!(TEXTO_DROPIN.contains(&format!("Environment=STGUIADDRESS=unix://{SOCKET_GUI}\n")) && TEXTO_DROPIN.contains("STNODEFAULTFOLDER=1"));
        assert!(TEXTO_DROPIN.contains("RuntimeDirectory=crewdeck-syncthing\n") && TEXTO_DROPIN.contains("RuntimeDirectoryMode=0700\n"));
        assert!(SOCKET_GUI.starts_with("/run/crewdeck-syncthing/") && !TEXTO_DROPIN.contains("127.0.0.1") && !TEXTO_DROPIN.contains("8385"));
        // Instalaciones viejas: el archivo con el puerto se cambia; el de ahora, no; sin archivo, nada.
        let viejo = "# Crewdeck (encargo 57b): Syncthing del usuario crewdeck, manejado desde el panel.\n[Service]\nEnvironment=STGUIADDRESS=127.0.0.1:8385\nEnvironment=STNODEFAULTFOLDER=1\nEnvironment=STNOUPGRADE=1\n";
        assert!(dropin_viejo(Some(viejo)) && !dropin_viejo(Some(TEXTO_DROPIN)) && !dropin_viejo(None));
    }

    #[test]
    fn fechas_de_syncthing() {
        assert_eq!(segundos("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(segundos("2026-12-21T00:00:00Z"), Some(1_797_811_200));
        assert_eq!(segundos("2026-12-21T00:00:00.123456789-07:00"), Some(1_797_811_200 + 7 * 3600));
        assert_eq!(segundos("basura"), None);
    }
}
