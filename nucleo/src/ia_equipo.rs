//! IA local en otro equipo (encargo 64, respuestas del proyecto del 2026-12-21):
//! - «Solo a través de Crewdeck»: Ollama escucha en 127.0.0.1 de ese equipo y Crewdeck llega por un túnel SSH
//!   (`ssh -N -L`, con la llave propia de `equipos.rs`), que se mantiene vivo y se vuelve a abrir si se cae.
//! - El equipo de la tarjeta gráfica se enciende solo (Wake-on-LAN) cuando a su agente le llega un turno, y se puede
//!   apagar tras N minutos sin usar la IA, con la misma orden de apagado que usa Crewdeck para los equipos.
//!   Este servidor (equipo 0, o el equipo vinculado como «este servidor») nunca se apaga desde aquí.

use crate::api::Estado;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Cómo se llega al Ollama de otro equipo.
pub(crate) const EXPOSICIONES: &[&str] = &["red", "crewdeck"];
/// Minutos sin usar la IA antes de apagar el equipo (apagado por omisión: ninguno).
pub(crate) const MINUTOS_APAGAR: &[i64] = &[15, 30, 60];
/// Lo que se espera a que el equipo arranque y Ollama responda.
const ESPERA_ENCENDER: u64 = 150;
/// Tras un fallo al abrir el túnel, no se reintenta antes de esto (para no colgar cada vistazo).
const PAUSA_FALLO: Duration = Duration::from_secs(15);
/// Entre dos paquetes de encendido al mismo equipo.
const PAUSA_WOL: Duration = Duration::from_secs(30);

pub(crate) fn segundos_env(nombre: &str, defecto: u64) -> u64 {
    std::env::var(nombre).ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0).unwrap_or(defecto)
}

/// Segundos de espera al encender (las pruebas locales lo acortan).
pub(crate) fn espera_encender() -> Duration {
    Duration::from_secs(segundos_env("CREWDECK_IA_ESPERA_ENCENDER", ESPERA_ENCENDER))
}

/// Cuántos segundos tiene un «minuto» del apagado automático (60; las pruebas locales lo acortan).
fn segundos_por_minuto() -> u64 {
    segundos_env("CREWDECK_IA_MINUTO_SEG", 60)
}

pub(crate) fn exposicion_valida(x: &str) -> bool {
    EXPOSICIONES.contains(&x)
}

pub(crate) fn minutos_validos(m: i64) -> bool {
    MINUTOS_APAGAR.contains(&m)
}

// ---------- Datos del equipo ----------

/// (host, puerto, usuario) de un equipo vinculado por SSH.
fn ssh_de(e: &Estado, equipo: i64) -> Option<(String, u16, String)> {
    e.0.datos.c().query_row("SELECT host, puerto, usuario FROM equipos WHERE id=?1", [equipo], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u16, r.get(2)?))).ok()
}

/// Una dirección que siempre es este mismo equipo.
pub(crate) fn host_loopback(h: &str) -> bool {
    let h = h.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    h == "localhost" || h.ends_with(".localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
}

/// Si es este mismo servidor, sin preguntar a nadie: el equipo 0, el que se vinculó como «este servidor» o uno con
/// dirección de loopback. Nunca se apaga desde aquí. (Antes de apagar, además, `mismo_equipo` compara el machine-id.)
pub(crate) fn es_este_servidor(e: &Estado, equipo: i64) -> bool {
    equipo == 0
        || e.0.datos.c().query_row("SELECT local, host FROM equipos WHERE id=?1", [equipo], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).map(|(l, h)| l != 0 || host_loopback(&h)).unwrap_or(true)
}

/// El machine-id de este servidor (vacío si no se puede leer).
fn machine_id_local() -> String {
    std::fs::read_to_string("/etc/machine-id").map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Antes de apagar: si ese equipo resulta ser este servidor (vinculado por SSH con su IP de la red), lo dice su
/// /etc/machine-id. Err si no se puede comprobar (entonces tampoco se apaga).
pub(crate) async fn mismo_equipo(e: &Estado, equipo: i64) -> Result<bool, String> {
    if es_este_servidor(e, equipo) {
        return Ok(true);
    }
    if crate::equipo_agente::es_agente(e, equipo) {
        // El agente de equipo no admite órdenes sueltas; los equipos con agente nunca son destino de la IA local.
        return Ok(false);
    }
    let (codigo, salida) = crate::equipos::ejecutar(e, equipo, "cat /etc/machine-id", 10).await;
    if codigo != 0 {
        return Err(format!("no se pudo comprobar que no sea este servidor: {}", salida.trim().lines().last().unwrap_or("el equipo no responde")));
    }
    let remoto = salida.trim();
    let local = machine_id_local();
    Ok(!remoto.is_empty() && remoto == local)
}

/// La MAC guardada del equipo (se aprende sola o se escribe en la tarjeta) y su dirección de difusión.
pub(crate) fn mac_de(e: &Estado, equipo: i64) -> Option<(String, Option<String>)> {
    e.0.datos
        .c()
        .query_row("SELECT mac, difusion FROM equipos WHERE id=?1", [equipo], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)))
        .ok()
        .and_then(|(m, d)| m.filter(|m| crate::energia::mac_valida(m).is_some()).map(|m| (m, d)))
}

// ---------- Uso (para el apagado automático) ----------

#[derive(Default, Clone)]
struct Uso {
    ultimo: Option<Instant>,
    activos: u32,
    wol: Option<Instant>,
    encendiendo: bool,
    /// Crewdeck lo apagó y aún no se ha vuelto a usar: no se intenta otra vez.
    apagado: bool,
    error_apagar: Option<String>,
}

fn usos() -> &'static Mutex<HashMap<i64, Uso>> {
    static U: OnceLock<Mutex<HashMap<i64, Uso>>> = OnceLock::new();
    U.get_or_init(Default::default)
}

fn con_uso<X>(id: i64, f: impl FnOnce(&mut Uso) -> X) -> X {
    f(usos().lock().unwrap_or_else(|x| x.into_inner()).entry(id).or_default())
}

/// Mientras vive, ese servidor de IA cuenta como «en uso» (un turno, una bajada, el encendido).
pub(crate) struct EnUso(i64);

pub(crate) fn en_uso(id: i64) -> EnUso {
    con_uso(id, |u| {
        u.activos += 1;
        u.ultimo = Some(Instant::now());
        u.apagado = false;
    });
    EnUso(id)
}

impl Drop for EnUso {
    fn drop(&mut self) {
        con_uso(self.0, |u| {
            u.activos = u.activos.saturating_sub(1);
            u.ultimo = Some(Instant::now());
        });
    }
}

/// Lo que se muestra en la tarjeta.
pub(crate) fn vista(e: &Estado, id: i64, equipo: Option<i64>, apagar_min: Option<i64>) -> Value {
    let Some(q) = equipo.filter(|q| !es_este_servidor(e, *q)) else {
        return json!({ "puede": false });
    };
    let u = con_uso(id, |u| u.clone());
    json!({
        "puede": true,
        "mac": mac_de(e, q).map(|(m, _)| m),
        "apagar_min": apagar_min,
        "encendiendo": u.encendiendo,
        "apagado": u.apagado,
        "en_uso": u.activos > 0,
        "error_apagar": u.error_apagar,
        "sin_usar_seg": u.ultimo.map(|t| t.elapsed().as_secs()),
    })
}

// ---------- Túnel SSH ----------

/// Argumentos de `ssh` para el túnel: las opciones de `equipos.rs` (llave propia, huella conocida) y nada de la persona.
pub(crate) fn argumentos_tunel(datos: &std::path::Path, puerto_ssh: u16, usuario: &str, host: &str, local: u16) -> Vec<String> {
    let mut a = crate::equipos::opciones(datos, puerto_ssh, false);
    for x in ["-o", "BatchMode=yes", "-o", "ExitOnForwardFailure=yes", "-o", "ServerAliveCountMax=3", "-N", "-L"] {
        a.push(x.into());
    }
    a.push(format!("127.0.0.1:{local}:127.0.0.1:{}", crate::ia_local::PUERTO_OLLAMA));
    a.push(format!("{usuario}@{host}"));
    a
}

struct Tunel {
    puerto: u16,
    hijo: tokio::process::Child,
}

impl Tunel {
    fn vivo(&mut self) -> bool {
        matches!(self.hijo.try_wait(), Ok(None))
    }
}

/// Un candado por servidor: abrir el túnel de uno (hasta 15 s) no hace esperar a los demás ni a las pantallas.
type Ranura = std::sync::Arc<tokio::sync::Mutex<Option<Tunel>>>;

fn ranuras() -> &'static Mutex<HashMap<i64, Ranura>> {
    static T: OnceLock<Mutex<HashMap<i64, Ranura>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

fn ranura(servidor: i64) -> Ranura {
    ranuras().lock().unwrap_or_else(|x| x.into_inner()).entry(servidor).or_default().clone()
}

fn fallos() -> &'static Mutex<HashMap<i64, (Instant, String)>> {
    static F: OnceLock<Mutex<HashMap<i64, (Instant, String)>>> = OnceLock::new();
    F.get_or_init(Default::default)
}

fn fallo(servidor: i64) -> Option<(Instant, String)> {
    fallos().lock().unwrap_or_else(|x| x.into_inner()).get(&servidor).cloned()
}

fn puerto_libre() -> Result<u16, String> {
    std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map(|a| a.port()).map_err(|_| "No hay un puerto libre para el túnel".to_string())
}

fn explicar_ssh(err: &str) -> String {
    let l = err.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("Warning: Permanently added")).last().unwrap_or("");
    if l.contains("Permission denied") {
        "el equipo rechazó la llave de Crewdeck".into()
    } else if l.contains("Host key verification failed") || l.contains("REMOTE HOST IDENTIFICATION") {
        "la huella del equipo cambió: revísalo en Equipos".into()
    } else if l.contains("timed out") || l.contains("No route to host") || l.contains("Connection refused") || l.contains("Network is unreachable") {
        "el equipo no responde (¿está apagado?)".into()
    } else if l.contains("forwarding failed") || l.contains("forward") {
        "no se pudo abrir la conexión con Ollama en ese equipo".into()
    } else if l.is_empty() {
        "ssh se cerró sin decir por qué".into()
    } else {
        l.chars().take(160).collect()
    }
}

async fn abrir(e: &Estado, equipo: i64) -> Result<Tunel, String> {
    if equipo == 0 {
        return Err("En este servidor no hace falta túnel".into());
    }
    if crate::equipo_agente::es_agente(e, equipo) {
        return Err("Ese equipo usa el agente de equipo, sin SSH: el túnel necesita SSH".into());
    }
    let (host, puerto_ssh, usuario) = ssh_de(e, equipo).ok_or("Ese equipo ya no existe")?;
    let local = puerto_libre()?;
    let mut hijo = tokio::process::Command::new("ssh")
        .args(argumentos_tunel(&e.0.config.datos, puerto_ssh, &usuario, &host, local))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Falta ssh (paquete openssh-client)".to_string())?;
    // El stderr de ssh se lee siempre (si no, se llenaría la tubería): se guardan las últimas líneas para explicar un fallo.
    let ultimas = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
    if let Some(err) = hijo.stderr.take() {
        let u = ultimas.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt;
            let mut l = tokio::io::BufReader::new(err).lines();
            while let Ok(Some(x)) = l.next_line().await {
                let mut v = u.lock().unwrap_or_else(|x| x.into_inner());
                v.push(x.chars().take(300).collect());
                if v.len() > 6 {
                    v.remove(0);
                }
            }
        });
    }
    // Hasta 15 s a que el puerto local acepte conexiones (ssh tarda hasta 10 s en rendirse si el equipo no está).
    for _ in 0..60 {
        if let Ok(Some(_)) = hijo.try_wait() {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let err = ultimas.lock().unwrap_or_else(|x| x.into_inner()).join("\n");
            return Err(format!("No se pudo abrir el túnel SSH: {}", explicar_ssh(&err)));
        }
        if tokio::net::TcpStream::connect(("127.0.0.1", local)).await.is_ok() {
            return Ok(Tunel { puerto: local, hijo });
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let _ = hijo.kill().await;
    Err("El túnel SSH con el equipo tardó demasiado en abrirse".into())
}

/// La dirección local del túnel hacia el Ollama de ese servidor; lo abre (o lo vuelve a abrir) si hace falta.
/// Solo para lo que de verdad va a hablar con Ollama (turnos, Probar, bajar, el vigilante): las pantallas usan `actual`.
pub(crate) async fn base_tunel(e: &Estado, servidor: i64, equipo: i64) -> Result<String, String> {
    let r = ranura(servidor);
    let mut g = r.lock().await;
    if let Some(x) = g.as_mut() {
        if x.vivo() {
            return Ok(format!("http://127.0.0.1:{}", x.puerto));
        }
    }
    *g = None;
    if let Some((cuando, m)) = fallo(servidor) {
        if cuando.elapsed() < PAUSA_FALLO {
            return Err(m);
        }
    }
    match abrir(e, equipo).await {
        Ok(x) => {
            let p = x.puerto;
            *g = Some(x);
            fallos().lock().unwrap_or_else(|x| x.into_inner()).remove(&servidor);
            Ok(format!("http://127.0.0.1:{p}"))
        }
        Err(m) => {
            fallos().lock().unwrap_or_else(|x| x.into_inner()).insert(servidor, (Instant::now(), m.clone()));
            Err(m)
        }
    }
}

/// La dirección del túnel si ya está abierto, sin abrir ni esperar nada.
fn actual(servidor: i64) -> Option<String> {
    let r = ranuras().lock().unwrap_or_else(|x| x.into_inner()).get(&servidor)?.clone();
    let mut g = r.try_lock().ok()?;
    let x = g.as_mut()?;
    x.vivo().then(|| format!("http://127.0.0.1:{}", x.puerto))
}

/// Para la tarjeta, sin esperar: (abierto, abriéndose ahora, último error).
pub(crate) fn tunel_abierto(servidor: i64) -> (bool, bool, Option<String>) {
    let r = ranuras().lock().unwrap_or_else(|x| x.into_inner()).get(&servidor).cloned();
    let Some(r) = r else { return (false, false, fallo(servidor).map(|x| x.1)) };
    let Ok(mut g) = r.try_lock() else { return (false, true, None) };
    let vivo = g.as_mut().is_some_and(|x| x.vivo());
    (vivo, false, if vivo { None } else { fallo(servidor).map(|x| x.1) })
}

pub(crate) fn olvidar_fallo(servidor: i64) {
    fallos().lock().unwrap_or_else(|x| x.into_inner()).remove(&servidor);
}

pub(crate) async fn cerrar_tunel(servidor: i64) {
    let r = ranuras().lock().unwrap_or_else(|x| x.into_inner()).remove(&servidor);
    if let Some(r) = r {
        if let Some(mut x) = r.lock().await.take() {
            let _ = x.hijo.kill().await;
        }
    }
    olvidar_fallo(servidor);
}

/// La dirección con la que Crewdeck habla con ese Ollama: la guardada o la del túnel.
/// `abrir`: si hace falta, abre el túnel (y espera); si no, solo vale un túnel ya abierto.
pub(crate) async fn direccion(e: &Estado, servidor: i64, url: &str, equipo: Option<i64>, exposicion: Option<&str>, abrir: bool) -> Result<String, String> {
    match (exposicion, equipo) {
        (Some("crewdeck"), Some(q)) if q != 0 => {
            if abrir {
                base_tunel(e, servidor, q).await
            } else {
                actual(servidor).ok_or_else(|| fallo(servidor).map(|x| x.1).unwrap_or_else(|| "El túnel SSH aún no está abierto".into()))
            }
        }
        _ => Ok(url.to_string()),
    }
}

// ---------- Encender y apagar ----------

/// Manda el paquete de encendido y lo anota en el historial de energía. Lo automático, como mucho uno cada 30 s
/// por equipo; el botón (`forzar`), siempre.
pub(crate) fn encender(e: &Estado, servidor: i64, equipo: i64, por: &str, forzar: bool) -> Result<(), String> {
    if es_este_servidor(e, equipo) {
        return Err("Este servidor ya está encendido".into());
    }
    let (mac, dif) = mac_de(e, equipo).ok_or("Crewdeck no sabe la MAC de su equipo para encenderlo: escríbela en su tarjeta, en Ajustes → IA local")?;
    let reciente = con_uso(servidor, |u| {
        let r = !forzar && u.wol.is_some_and(|t| t.elapsed() < PAUSA_WOL);
        if !r {
            u.wol = Some(Instant::now());
        }
        u.apagado = false;
        u.ultimo = Some(Instant::now());
        r
    });
    if reciente {
        return Ok(());
    }
    let m = crate::energia::mac_valida(&mac).ok_or("La MAC guardada no es válida")?;
    let r = crate::energia::despertar(m, dif.as_deref());
    if r.is_ok() {
        // Hasta que arranque, el monitor no avisa de que no responde (como Energía).
        crate::energia::silenciar(equipo, Some(Duration::from_secs(5 * 60)));
    }
    let nombre = crate::complementos::nombre_equipo(e, equipo).unwrap_or_default();
    crate::energia::anotar(e, equipo, &nombre, "encender", por, r.is_ok(), r.as_ref().err().map(String::as_str).unwrap_or(""));
    r
}

pub(crate) fn poner_encendiendo(servidor: i64, si: bool) {
    con_uso(servidor, |u| u.encendiendo = si);
}

/// Apaga el equipo de la IA (nunca este servidor) con la orden de apagado de Crewdeck.
pub(crate) async fn apagar(e: &Estado, servidor: i64, equipo: i64, por: &str) -> Result<(), String> {
    if mismo_equipo(e, equipo).await? {
        return Err("Ese equipo es este mismo servidor: no se apaga desde la IA local".into());
    }
    let (nombre, usuario): (String, String) = e.0.datos.c().query_row("SELECT nombre, usuario FROM equipos WHERE id=?1", [equipo], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| "Ese equipo ya no existe".to_string())?;
    let r = crate::energia::ejecutar_energia(e, equipo, &usuario, "apagar").await;
    crate::energia::anotar(e, equipo, &nombre, "apagar", por, r.is_ok(), r.as_ref().err().map(String::as_str).unwrap_or(""));
    if r.is_ok() {
        // Apagado a propósito: el monitor no avisa de que dejó de responder hasta que vuelva (como Energía).
        crate::energia::silenciar(equipo, None);
    }
    con_uso(servidor, |u| {
        if r.is_ok() {
            u.apagado = true;
            u.error_apagar = None;
        } else {
            u.error_apagar = r.as_ref().err().cloned();
        }
    });
    if r.is_ok() {
        cerrar_tunel(servidor).await;
    }
    r
}

/// Antes de activar el apagado automático: que el usuario del equipo pueda apagar sin contraseña.
pub(crate) async fn comprobar_apagado(e: &Estado, equipo: i64) -> Result<(), String> {
    if mismo_equipo(e, equipo).await? {
        return Err("Ese equipo es este mismo servidor: no se apaga desde la IA local".into());
    }
    if crate::equipo_agente::es_agente(e, equipo) {
        return Ok(());
    }
    let usuario: String = e.0.datos.c().query_row("SELECT usuario FROM equipos WHERE id=?1", [equipo], |r| r.get(0)).unwrap_or_default();
    let (codigo, salida) = crate::equipos::ejecutar(e, equipo, "sudo -n -l /usr/bin/systemctl poweroff", 20).await;
    if codigo == 0 {
        return Ok(());
    }
    if codigo == 255 || codigo == -1 {
        return Err(format!("No se pudo comprobar si se puede apagar: {}", salida.trim().lines().last().unwrap_or("el equipo no responde")));
    }
    Err(format!("Para apagarlo, el usuario «{usuario}» de ese equipo necesita poder usar «sudo systemctl poweroff» sin contraseña. Crewdeck se lo da con «Arreglar» en Equipos."))
}

/// Si ya toca apagar: (minutos configurados, segundos sin usar, en uso, ya apagado).
pub(crate) fn toca_apagar(minutos: i64, sin_usar: Option<u64>, activos: u32, apagado: bool, seg_minuto: u64) -> bool {
    !apagado && activos == 0 && minutos_validos(minutos) && sin_usar.is_some_and(|s| s >= minutos as u64 * seg_minuto)
}

/// Cada 30 s: vuelve a abrir los túneles caídos y apaga los equipos que llevan N minutos sin usar la IA.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        let paso = segundos_env("CREWDECK_IA_VIGILAR_SEG", 30);
        loop {
            tokio::time::sleep(Duration::from_secs(paso)).await;
            vigilar(&e).await;
        }
    });
}

async fn vigilar(e: &Estado) {
    let filas: Vec<(i64, String, Option<i64>, Option<String>, Option<i64>)> = {
        let c = e.0.datos.c();
        let Ok(mut q) = c.prepare("SELECT id, url, equipo, exposicion, apagar_min FROM ia_servidores WHERE estado='lista' AND equipo IS NOT NULL AND equipo<>0") else { return };
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map(|f| f.flatten().collect()).unwrap_or_default()
    };
    let seg_minuto = segundos_por_minuto();
    for (id, url, equipo, exposicion, apagar_min) in filas {
        let Some(equipo) = equipo else { continue };
        let u = con_uso(id, |u| {
            // Sin uso visto todavía (Crewdeck acaba de arrancar): se cuenta desde ahora.
            if u.ultimo.is_none() {
                u.ultimo = Some(Instant::now());
            }
            u.clone()
        });
        // Túnel cerrado o caído: se abre aquí, en segundo plano (las pantallas nunca lo abren), salvo si Crewdeck apagó
        // el equipo. Tras un fallo, `base_tunel` espera 15 s antes de volver a intentarlo.
        if exposicion.as_deref() == Some("crewdeck") && !u.apagado && actual(id).is_none() {
            let _ = base_tunel(e, id, equipo).await;
        }
        let Some(min) = apagar_min else { continue };
        if !toca_apagar(min, u.ultimo.map(|t| t.elapsed().as_secs()), u.activos, u.apagado, seg_minuto) || es_este_servidor(e, equipo) {
            continue;
        }
        // Solo si está encendido (si su Ollama no responde, ya está apagado o no es cosa nuestra).
        let responde = match direccion(e, id, &url, Some(equipo), exposicion.as_deref(), true).await {
            Ok(b) => {
                crate::ia_local::olvidar(&b);
                crate::ia_local::version(&b).await.is_some()
            }
            Err(_) => false,
        };
        if !responde {
            con_uso(id, |u| u.apagado = true);
            continue;
        }
        // Justo antes de apagar, otra vez: un turno o una bajada pudo empezar mientras se miraba.
        let ahora = con_uso(id, |u| u.clone());
        if !toca_apagar(min, ahora.ultimo.map(|t| t.elapsed().as_secs()), ahora.activos, ahora.apagado, seg_minuto) {
            continue;
        }
        match apagar(e, id, equipo, &format!("IA local ({min} min sin usar)")).await {
            Ok(()) => {}
            // Si falla, se vuelve a intentar tras otros N minutos (el motivo queda en la tarjeta).
            Err(_) => con_uso(id, |u| u.ultimo = Some(Instant::now())),
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn opciones_validas() {
        assert!(exposicion_valida("red") && exposicion_valida("crewdeck"));
        assert!(!exposicion_valida("") && !exposicion_valida("todo") && !exposicion_valida("RED"));
        assert!(minutos_validos(15) && minutos_validos(30) && minutos_validos(60));
        assert!(!minutos_validos(0) && !minutos_validos(5) && !minutos_validos(-15) && !minutos_validos(120));
    }

    #[test]
    fn tunel_con_la_llave_de_crewdeck() {
        let d = std::path::PathBuf::from("/var/lib/crewdeck");
        let a = argumentos_tunel(&d, 2222, "lucas", "192.168.0.50", 40123);
        let j = a.join(" ");
        assert!(j.contains("-i /var/lib/crewdeck/"), "{j}");
        assert!(j.contains("BatchMode=yes") && j.contains("ExitOnForwardFailure=yes") && j.contains("StrictHostKeyChecking=yes"), "{j}");
        assert!(j.contains("-p 2222"), "{j}");
        // Solo hacia 127.0.0.1 en los dos lados: nada queda abierto en la red de este servidor.
        let i = a.iter().position(|x| x == "-L").unwrap();
        assert_eq!(a[i + 1], "127.0.0.1:40123:127.0.0.1:11434");
        assert_eq!(a.last().unwrap(), "lucas@192.168.0.50");
        assert!(a.contains(&"-N".to_string()));
    }

    #[test]
    fn cuando_apagar() {
        // 15 min sin usar, con minutos de 60 s.
        assert!(!toca_apagar(15, Some(899), 0, false, 60));
        assert!(toca_apagar(15, Some(900), 0, false, 60));
        // Respondiendo a un agente o bajando un modelo: no.
        assert!(!toca_apagar(15, Some(5000), 1, false, 60));
        // Ya lo apagó Crewdeck: no se repite.
        assert!(!toca_apagar(15, Some(5000), 0, true, 60));
        // Sin uso visto o con un valor raro: no.
        assert!(!toca_apagar(15, None, 0, false, 60));
        assert!(!toca_apagar(7, Some(5000), 0, false, 60));
    }

    #[test]
    fn loopback_es_este_servidor() {
        for h in ["127.0.0.1", "127.0.1.1", "localhost", "LOCALHOST", "algo.localhost", "::1", "[::1]", "0.0.0.0"] {
            assert!(host_loopback(h), "{h}");
        }
        for h in ["192.168.0.20", "100.64.1.2", "titan.casa", "nas", "10.0.0.1"] {
            assert!(!host_loopback(h), "{h}");
        }
    }

    #[test]
    fn errores_de_ssh_en_palabras() {
        assert_eq!(explicar_ssh("ssh: connect to host 1.2.3.4 port 22: Connection timed out"), "el equipo no responde (¿está apagado?)");
        assert_eq!(explicar_ssh("Warning: Permanently added 'x'\naxel@x: Permission denied (publickey)."), "el equipo rechazó la llave de Crewdeck");
        assert!(explicar_ssh("Host key verification failed.").contains("huella"));
        assert!(explicar_ssh("").contains("sin decir"));
    }
}
