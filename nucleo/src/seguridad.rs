//! Ajustes → Seguridad en el núcleo (DISENO §6.1 y §6.2): recoge los avisos del guardia del ayudante (modo blindado),
//! los guarda, los manda por Telegram y al teléfono, y pinta el aviso rojo de arriba hasta que un administrador lo
//! marca como revisado. También el TPM opcional (activar con la clave de 24 palabras, cambiarla, quitarlo) y el modo
//! bloqueado: si al arrancar el TPM no entrega la llave de los secretos, la web abre y pide la clave de recuperación;
//! mientras, los agentes no trabajan y lo que usa secretos falla.

use crate::api::{admin, error, exigir_reautenticacion, usuario_actual, Estado, R};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// El aviso de la clave de recuperación, literal (decisión del proyecto). Sale en la activación, la hoja para imprimir, el
/// modo bloqueado y Ajustes mientras el TPM está activo. Una frase por línea (la web la traduce línea a línea).
pub const AVISO_TPM: [&str; 6] = [
    "Importante: si pierdes esta clave y la necesitas, tus secretos no se pueden recuperar.",
    "Crewdeck no guarda una copia, y nadie (ni nosotros ni ningún técnico) puede abrirlos sin ella.",
    "La necesitarás si cambias la placa madre, actualizas la BIOS, borras el TPM o mueves el disco a otro equipo.",
    "Si eso pasa y no tienes la clave: se pierden las contraseñas guardadas (equipos, SMB, Git, Telegram, nubes) y las cuentas vinculadas de los agentes. Tus archivos, carpetas y contenedores no se pierden, porque no están cifrados por esto.",
    "Para recuperarlo todo: restaura tu último respaldo cifrado de Crewdeck, con su propia contraseña. Perderás solo lo que cambió después de ese respaldo. Si tampoco tienes respaldo, tendrás que volver a escribir esas contraseñas y vincular otra vez las cuentas.",
    "Guarda esta clave en un lugar distinto del servidor: impresa, o en tu gestor de contraseñas.",
];

static BLOQUEADO: AtomicBool = AtomicBool::new(false);
static RESPONDE: AtomicBool = AtomicBool::new(false);
static ULTIMO: Mutex<Option<Value>> = Mutex::new(None);

/// Secretos bloqueados (el TPM no entregó la llave): agentes en pausa.
pub fn bloqueado() -> bool {
    BLOQUEADO.load(Ordering::Relaxed)
}

fn ultimo() -> Value {
    ULTIMO.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or(Value::Null)
}

pub fn blindado_activo() -> bool {
    ultimo()["blindado"]["activo"] == true
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS seguridad_eventos (
            id INTEGER PRIMARY KEY,
            serie TEXT NOT NULL,
            origen INTEGER NOT NULL,
            tipo TEXT NOT NULL,
            grave INTEGER NOT NULL DEFAULT 1,
            texto TEXT NOT NULL,
            detalle TEXT,
            momento INTEGER NOT NULL,
            ultima INTEGER NOT NULL,
            veces INTEGER NOT NULL DEFAULT 1,
            revisado_por TEXT,
            revisado_en INTEGER,
            UNIQUE(serie, origen)
         );
         CREATE INDEX IF NOT EXISTS seguridad_eventos_momento ON seguridad_eventos(momento);",
    )
}

// ---------- Al arrancar (antes del servidor web, sin tokio) ----------

fn pedir_sincrono(accion: &str) -> Option<Value> {
    use std::io::{BufRead, BufReader, Write};
    let mut s = std::os::unix::net::UnixStream::connect(crate::ayudante::socket()).ok()?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    s.write_all(format!("{}\n", json!({ "accion": accion, "args": {} })).as_bytes()).ok()?;
    let mut l = String::new();
    BufReader::new(s).read_line(&mut l).ok()?;
    let v: Value = serde_json::from_str(&l).ok()?;
    v.get("ok").cloned()
}

fn mismo_disco(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev(),
        _ => false,
    }
}

/// Espera al ayudante (hasta 20 s; al encender el equipo arrancan a la vez) y mira la bóveda: bloqueada → modo
/// bloqueado. Si la bóveda está montada pero este proceso no la ve (arrancó antes del montaje), sale para que systemd
/// lo vuelva a arrancar y la vea.
pub fn esperar_boveda(datos: &std::path::Path) {
    // Sin ayudante instalado (pruebas locales, Android): nada que esperar.
    let instalado = std::path::Path::new("/etc/systemd/system/crewdeck-ayudante.service").exists();
    if crate::plataforma::es_android() || (!instalado && !std::path::Path::new(&crate::ayudante::socket()).exists()) {
        return;
    }
    for _ in 0..40 {
        if let Some(v) = pedir_sincrono("guardia_estado") {
            let b = &v["boveda"];
            BLOQUEADO.store(b["bloqueada"].is_string(), Ordering::Relaxed);
            RESPONDE.store(true, Ordering::Relaxed);
            if b["montada"] == true && mismo_disco(datos, &datos.join("secretos")) {
                eprintln!("La bóveda de secretos está montada pero este proceso no la ve: se reinicia para verla");
                std::process::exit(75);
            }
            *ULTIMO.lock().unwrap_or_else(|e| e.into_inner()) = Some(v);
            if bloqueado() {
                eprintln!("Secretos bloqueados: el TPM no entregó la llave. Abre la web y escribe la clave de recuperación.");
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    eprintln!("El ayudante del sistema no respondió: se sigue sin saber el estado de la bóveda");
}

/// Perro guardián de systemd (WatchdogSec en crewdeck.service): si el núcleo se congela (SIGSTOP) systemd lo reinicia y
/// el ayudante lo anota como aviso. Un hilo aparte avisa cada 10 s de que sigue vivo.
pub fn perro_guardian() {
    use std::os::linux::net::SocketAddrExt;
    let Ok(n) = std::env::var("NOTIFY_SOCKET") else { return };
    let dir = if let Some(a) = n.strip_prefix('@') { std::os::unix::net::SocketAddr::from_abstract_name(a.as_bytes()) } else { std::os::unix::net::SocketAddr::from_pathname(&n) };
    let (Ok(dir), Ok(s)) = (dir, std::os::unix::net::UnixDatagram::unbound()) else { return };
    let _ = s.send_to_addr(b"READY=1", &dir);
    std::thread::spawn(move || loop {
        let _ = s.send_to_addr(b"WATCHDOG=1", &dir);
        std::thread::sleep(Duration::from_secs(10));
    });
}

// ---------- Eventos ----------

static AYUDANTE_NUEVO: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn blindado_activo_guardado(e: &Estado) -> bool {
    e.0.datos.ajuste("seguridad_blindado").as_deref() == Some("1")
}

/// Un número de `systemctl show` (sin root).
async fn systemd_num(unidad: &str, prop: &str) -> Option<u64> {
    let o = tokio::time::timeout(Duration::from_secs(5), tokio::process::Command::new("systemctl").args(["show", unidad, "-p", prop, "--value"]).output()).await.ok()?.ok()?;
    String::from_utf8_lossy(&o.stdout).trim().parse().ok()
}

fn ajuste_num(e: &Estado, k: &str) -> u64 {
    e.0.datos.ajuste(k).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// Aviso a los administradores: historial, Telegram y el teléfono (aviso «seguridad» por el canal de avisos).
fn alertar(e: &Estado, texto: &str) {
    crate::bitacora::anotar(e, "seguridad", texto, json!({ "ruta": "ajustes/seguridad" }));
    crate::telegram::avisar_admins(e, &format!("Seguridad de Crewdeck: {}", texto.chars().take(400).collect::<String>()));
    crate::avisos::emitir(0, "seguridad", json!({ "agente": "Crewdeck", "texto": texto.chars().take(300).collect::<String>(), "sala_nombre": "Seguridad" }));
}

/// Evento que detecta el propio núcleo (el ayudante no responde, se borró el historial…).
pub fn evento_nucleo(e: &Estado, tipo: &str, grave: bool, texto: &str) {
    let ahora = crate::datos::ahora();
    let origen: i64 = e.0.datos.c().query_row("SELECT COALESCE(MAX(origen),0)+1 FROM seguridad_eventos WHERE serie='nucleo'", [], |r| r.get(0)).unwrap_or(1);
    let _ = e.0.datos.c().execute(
        "INSERT INTO seguridad_eventos (serie,origen,tipo,grave,texto,momento,ultima) VALUES ('nucleo',?1,?2,?3,?4,?5,?5)",
        params![origen, tipo, grave, texto, ahora],
    );
    if grave {
        alertar(e, texto);
    }
}

fn guardar_eventos(e: &Estado, r: &Value) {
    let serie = r["serie"].as_str().unwrap_or("").to_string();
    for ev in r["eventos"].as_array().into_iter().flatten() {
        let origen = ev["id"].as_i64().unwrap_or(0);
        let veces = ev["veces"].as_i64().unwrap_or(1);
        let grave = ev["grave"].as_bool().unwrap_or(true);
        let antes: Option<i64> = e.0.datos.c().query_row("SELECT veces FROM seguridad_eventos WHERE serie=?1 AND origen=?2", params![serie, origen], |x| x.get(0)).ok();
        let texto = ev["texto"].as_str().unwrap_or("");
        match antes {
            None => {
                let _ = e.0.datos.c().execute(
                    "INSERT INTO seguridad_eventos (serie,origen,tipo,grave,texto,detalle,momento,ultima,veces) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![serie, origen, ev["tipo"].as_str().unwrap_or(""), grave, texto, ev["detalle"].to_string(), ev["momento"].as_i64().unwrap_or(0), ev["ultima"].as_i64().unwrap_or(0), veces],
                );
                if grave {
                    alertar(e, texto);
                }
            }
            Some(v) if v != veces => {
                // Se repitió: vuelve a salir el aviso rojo (sin otro mensaje: ya se avisó de este grupo).
                let _ = e.0.datos.c().execute(
                    "UPDATE seguridad_eventos SET veces=?3, ultima=?4, texto=?5, detalle=?6, revisado_por=NULL, revisado_en=NULL WHERE serie=?1 AND origen=?2",
                    params![serie, origen, veces, ev["ultima"].as_i64().unwrap_or(0), texto, ev["detalle"].to_string()],
                );
                crate::avisos::emitir(0, "seguridad", json!({ "agente": "Crewdeck", "texto": texto, "sala_nombre": "Seguridad", "repetido": true }));
            }
            _ => {}
        }
    }
}

/// Cada 5 s: estado del ayudante y avisos nuevos del guardia. Si el ayudante deja de responder con el blindado activo,
/// es grave (el guardia puede estar apagado).
pub fn al_arrancar(e: Estado) {
    if crate::plataforma::es_android() {
        return;
    }
    tokio::spawn(async move {
        let mut fallos = 0u32;
        // ¿Systemd volvió a arrancar el núcleo solo (perro guardián, una señal)? Lo anota el propio núcleo en su base de
        // datos (con el blindado, root no la puede tocar), aunque alguien borre el historial del ayudante.
        if let Some(n) = systemd_num("crewdeck.service", "NRestarts").await {
            let antes = ajuste_num(&e, "nucleo_nrestarts");
            if n > antes && blindado_activo_guardado(&e) {
                // No grave: el ayudante ya avisa (con la causa); esto queda en el historial aunque alguien borre el suyo.
                evento_nucleo(&e, "nucleo_reiniciado", false, "El núcleo de Crewdeck terminó de golpe y systemd lo volvió a arrancar (se colgó, alguien lo congeló o lo mató)");
            }
            if n != antes {
                let _ = e.0.datos.poner_ajuste("nucleo_nrestarts", &n.to_string());
            }
        }
        loop {
            match crate::ayudante::pedir("guardia_estado", json!({}), Duration::from_secs(8)).await {
                Ok(v) => {
                    if v["blindado"]["activo"] != true && blindado_activo_guardado(&e) {
                        let _ = e.0.datos.poner_ajuste("seguridad_blindado", "0");
                    }
                    if let Some(p) = v["blindado"]["pid"].as_u64().filter(|_| v["blindado"]["activo"] == true) {
                        let _ = e.0.datos.poner_ajuste("seguridad_blindado", "1");
                        let antes = ajuste_num(&e, "seguridad_ayudante_pid");
                        if p != antes {
                            let _ = e.0.datos.poner_ajuste("seguridad_ayudante_pid", &p.to_string());
                            if antes > 0 {
                                AYUDANTE_NUEVO.store(crate::datos::ahora() as u64, Ordering::Relaxed);
                            }
                        }
                    }
                    if fallos >= 2 && blindado_activo() {
                        evento_nucleo(&e, "ayudante_vuelve", false, "El ayudante de Crewdeck vuelve a responder");
                    }
                    fallos = 0;
                    RESPONDE.store(true, Ordering::Relaxed);
                    let antes = BLOQUEADO.swap(v["boveda"]["bloqueada"].is_string(), Ordering::Relaxed);
                    let ahora = bloqueado();
                    *ULTIMO.lock().unwrap_or_else(|x| x.into_inner()) = Some(v.clone());
                    if antes && !ahora {
                        // Desbloqueado: si este proceso no ve la bóveda (otro espacio de montajes), se reinicia.
                        let datos = e.0.config.datos.clone();
                        if mismo_disco(&datos, &datos.join("secretos")) {
                            eprintln!("Secretos desbloqueados: se reinicia el núcleo para ver la bóveda");
                            std::process::exit(75);
                        }
                        crate::chat::reanudar_todos(&e);
                    }
                    // El ayudante se reinició: su historial tiene que contarlo (si no, alguien borró avisos).
                    let cambio = AYUDANTE_NUEVO.load(Ordering::Relaxed);
                    if cambio > 0 && crate::datos::ahora() as u64 > cambio + 60 {
                        AYUDANTE_NUEVO.store(0, Ordering::Relaxed);
                        let n: i64 = e.0.datos.c().query_row("SELECT COUNT(*) FROM seguridad_eventos WHERE tipo IN ('guardia_reiniciado','reinicio','blindado','ayudante_no_responde') AND ultima >= ?1", [cambio as i64 - 300], |r| r.get(0)).unwrap_or(0);
                        if n == 0 {
                            evento_nucleo(&e, "historial_incompleto", true, "El ayudante de Crewdeck se reinició y su historial no lo cuenta: alguien pudo borrar avisos de /var/lib/crewdeck-guardia");
                        }
                    }
                    let serie = e.0.datos.ajuste("seguridad_serie").unwrap_or_default();
                    let desde = ajuste_num(&e, "seguridad_seq");
                    if let Ok(r) = crate::ayudante::pedir("guardia_eventos", json!({ "desde": if serie.is_empty() { 0 } else { desde } }), Duration::from_secs(8)).await {
                        let nueva = r["serie"].as_str().unwrap_or("").to_string();
                        if !nueva.is_empty() && nueva != serie {
                            if !serie.is_empty() {
                                evento_nucleo(&e, "historial_borrado", true, "El historial del guardia del ayudante se borró o se rehízo (alguien tocó /var/lib/crewdeck-guardia)");
                            }
                            let _ = e.0.datos.poner_ajuste("seguridad_serie", &nueva);
                            let _ = e.0.datos.poner_ajuste("seguridad_cadena_n", "0");
                            let _ = e.0.datos.poner_ajuste("seguridad_cadena_h", "");
                            let todos = crate::ayudante::pedir("guardia_eventos", json!({ "desde": 0 }), Duration::from_secs(8)).await.unwrap_or(r.clone());
                            guardar_eventos(&e, &todos);
                            let _ = e.0.datos.poner_ajuste("seguridad_seq", &todos["seq"].as_u64().unwrap_or(0).to_string());
                        } else {
                            guardar_eventos(&e, &r);
                            if let Some(s) = r["seq"].as_u64() {
                                if s != desde {
                                    let _ = e.0.datos.poner_ajuste("seguridad_seq", &s.to_string());
                                }
                            }
                        }
                        revisar_cadena(&e, &r).await;
                    }
                }
                Err(_) => {
                    fallos += 1;
                    RESPONDE.store(false, Ordering::Relaxed);
                    if fallos == 2 && blindado_activo() {
                        evento_nucleo(&e, "ayudante_no_responde", true, "El ayudante de Crewdeck no responde: el guardia del modo blindado puede estar apagado (alguien lo paró o lo mató)");
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    });
}

/// Cadena firmada del historial del guardia: el núcleo guarda el último eslabón que vio y, cuando cambia (o cada 10
/// min), pregunta si el archivo sigue cuadrando y si ese eslabón sigue en él. Si no, alguien editó o recortó el historial.
async fn revisar_cadena(e: &Estado, r: &Value) {
    use std::sync::atomic::AtomicI64;
    static ULTIMA: AtomicI64 = AtomicI64::new(0);
    let Some(n) = r["cadena"]["n"].as_u64() else { return }; // ayudante de antes de la cadena
    let h = r["cadena"]["h"].as_str().unwrap_or("");
    let n0 = ajuste_num(e, "seguridad_cadena_n");
    let h0 = e.0.datos.ajuste("seguridad_cadena_h").unwrap_or_default();
    let ahora = crate::datos::ahora();
    if n == n0 && h == h0 && ahora - ULTIMA.load(Ordering::Relaxed) < 600 {
        return;
    }
    let Ok(v) = crate::ayudante::pedir("guardia_verificar", json!({ "n": n0, "h": h0 }), Duration::from_secs(8)).await else { return };
    ULTIMA.store(ahora, Ordering::Relaxed);
    let cabeza = format!("{}:{}", v["cabeza"]["n"], v["cabeza"]["h"].as_str().unwrap_or(""));
    let fallo = if v["integra"] == false {
        Some(("historial_alterado", format!("El historial del guardia (/var/lib/crewdeck-guardia/eventos.jsonl) se modificó a mano: {}", v["motivo"].as_str().unwrap_or("la cadena de firmas no cuadra"))))
    } else if v["contiene"] == false {
        Some(("historial_recortado", "Faltan avisos en el historial del guardia: alguien borró las últimas líneas de /var/lib/crewdeck-guardia/eventos.jsonl".to_string()))
    } else {
        None
    };
    if let Some((tipo, texto)) = fallo {
        // Un aviso por cada estado roto (no cada 10 min mientras siga igual).
        if e.0.datos.ajuste("seguridad_cadena_aviso").as_deref() != Some(cabeza.as_str()) {
            let _ = e.0.datos.poner_ajuste("seguridad_cadena_aviso", &cabeza);
            evento_nucleo(e, tipo, true, &texto);
        }
        if v["integra"] == false {
            return; // se sigue comprobando contra el último eslabón bueno
        }
    }
    if let Some(cn) = v["cabeza"]["n"].as_u64() {
        let _ = e.0.datos.poner_ajuste("seguridad_cadena_n", &cn.to_string());
        let _ = e.0.datos.poner_ajuste("seguridad_cadena_h", v["cabeza"]["h"].as_str().unwrap_or(""));
    }
}

/// Al detener el núcleo con el blindado activo: aviso antes de irse (si no lo detuvo Crewdeck, alguien lo hizo).
pub async fn al_detener(e: &Estado) {
    if blindado_activo() {
        let _ = tokio::time::timeout(Duration::from_secs(4), crate::telegram::avisar_admins_esperando(e, "Seguridad de Crewdeck: Crewdeck se está deteniendo (si lo actualizaste o reiniciaste tú, es normal)")).await;
    }
}

fn sin_revisar(e: &Estado) -> (i64, Option<String>) {
    let c = e.0.datos.c();
    let n = c.query_row("SELECT COUNT(*) FROM seguridad_eventos WHERE grave=1 AND revisado_por IS NULL", [], |r| r.get(0)).unwrap_or(0);
    let t = c.query_row("SELECT texto FROM seguridad_eventos WHERE grave=1 AND revisado_por IS NULL ORDER BY ultima DESC LIMIT 1", [], |r| r.get(0)).ok();
    (n, t)
}

/// Lo que va en /api/yo: el aviso rojo (administradores) y el modo bloqueado (todos).
pub fn para_yo(e: &Estado, u: &crate::datos::Usuario) -> Value {
    let pin = bloqueado() && ultimo()["boveda"]["pide_pin"] == true;
    if u.rol != "administrador" {
        return json!({ "bloqueado": bloqueado(), "pide_pin": pin });
    }
    let (n, t) = sin_revisar(e);
    json!({ "bloqueado": bloqueado(), "pide_pin": pin, "sin_revisar": n, "ultimo": t, "blindado": blindado_activo() })
}

fn respaldo_cifrado(e: &Estado) -> Option<i64> {
    e.0.datos.c().query_row("SELECT MAX(momento) FROM bitacora WHERE tipo='respaldo' AND texto LIKE '%respaldo completo (con secretos)%'", [], |r| r.get::<_, Option<i64>>(0)).ok().flatten()
}

// ---------- API ----------

/// GET /api/seguridad (administradores)
pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let u = ultimo();
    let (n, _) = sin_revisar(&e);
    let ultimo_respaldo = respaldo_cifrado(&e);
    // Las cuotas de la bóveda vienen por número de agente: se les pone el nombre.
    let mut boveda = u["boveda"].clone();
    if let Some(l) = boveda["cuotas"]["agentes"].as_array_mut() {
        for a in l.iter_mut() {
            if let Some(ag) = a["agente"].as_i64().and_then(|id| e.0.datos.agente(id)) {
                a["nombre"] = json!(ag.nombre);
            }
        }
    }
    Ok(Json(json!({
        "ayudante": RESPONDE.load(Ordering::Relaxed),
        "blindado": u["blindado"],
        "boveda": boveda,
        "bloqueado": bloqueado(),
        "sin_revisar": n,
        "respaldo": { "ultimo": ultimo_respaldo, "reciente": ultimo_respaldo.is_some_and(|m| crate::datos::ahora() - m < 30 * 86400) },
        "aviso_tpm": AVISO_TPM,
        "servidor": std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim(),
    })))
}

#[derive(Deserialize)]
pub struct Pagina {
    antes: Option<i64>,
    limite: Option<i64>,
}

/// GET /api/seguridad/eventos?antes=&limite=
pub async fn eventos(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Pagina>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let lim = q.limite.unwrap_or(50).clamp(1, 200);
    let antes = q.antes.unwrap_or(i64::MAX);
    let c = e.0.datos.c();
    let mut st = c
        .prepare("SELECT id,tipo,grave,texto,detalle,momento,ultima,veces,revisado_por,revisado_en FROM seguridad_eventos WHERE id<?1 ORDER BY id DESC LIMIT ?2")
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer el historial"))?;
    let l: Vec<Value> = st
        .query_map(params![antes, lim], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "tipo": r.get::<_, String>(1)?, "grave": r.get::<_, bool>(2)?, "texto": r.get::<_, String>(3)?,
                "detalle": r.get::<_, Option<String>>(4)?.and_then(|d| serde_json::from_str::<Value>(&d).ok()).unwrap_or(Value::Null),
                "momento": r.get::<_, i64>(5)?, "ultima": r.get::<_, i64>(6)?, "veces": r.get::<_, i64>(7)?,
                "revisado_por": r.get::<_, Option<String>>(8)?, "revisado_en": r.get::<_, Option<i64>>(9)?,
            }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    Ok(Json(json!({ "eventos": l })))
}

/// POST /api/seguridad/revisado: quita el aviso rojo (para todos los administradores) hasta que pase algo nuevo.
pub async fn revisado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    let n = e.0.datos.c().execute("UPDATE seguridad_eventos SET revisado_por=?1, revisado_en=?2 WHERE revisado_por IS NULL", params![u.usuario, crate::datos::ahora()]).unwrap_or(0);
    if n > 0 {
        crate::bitacora::anotar(&e, "seguridad", &format!("{} marcó como revisados {n} avisos de seguridad", u.usuario), Value::Null);
        crate::avisos::emitir(0, "seguridad", json!({ "agente": "Crewdeck", "texto": "", "revisado": true }));
    }
    Ok(Json(json!({ "ok": true, "revisados": n })))
}

#[derive(Deserialize)]
pub struct ConClave {
    /// La web la manda como `mi_contrasena` (ventana «Confirma que eres tú»).
    #[serde(default, alias = "mi_contrasena")]
    contrasena: String,
    #[serde(default)]
    codigo: String,
    activo: Option<bool>,
    modo: Option<String>,
    /// PIN del TPM (poner) o palabras de recuperación (quitar el PIN).
    pin: Option<String>,
    palabras: Option<String>,
    /// Cuota de la bóveda por agente, en MB (0 = sin límite).
    mb: Option<u64>,
}

fn args_admin(e: &Estado, u: &crate::datos::Usuario, contrasena: &str) -> Value {
    json!({ "usuario": u.usuario, "contrasena": contrasena, "admins": crate::portero::admins_de(e) })
}

fn de_ayudante(m: String) -> crate::api::Error {
    let st = if m.contains("no reconoce") || m.contains("aún no conoce") || m.contains("Demasiados") { StatusCode::FORBIDDEN } else { StatusCode::BAD_REQUEST };
    error(st, &m)
}

async fn refrescar() {
    if let Ok(v) = crate::ayudante::pedir("guardia_estado", json!({}), Duration::from_secs(8)).await {
        BLOQUEADO.store(v["boveda"]["bloqueada"].is_string(), Ordering::Relaxed);
        *ULTIMO.lock().unwrap_or_else(|x| x.into_inner()) = Some(v);
    }
}

/// POST /api/seguridad/blindado {activo, contrasena, codigo}
pub async fn blindado(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConClave>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    exigir_reautenticacion(&e, dir.ip(), &u, &p.contrasena, &p.codigo)?;
    let activar = p.activo.unwrap_or(true);
    let accion = if activar { "blindado_activar" } else { "blindado_desactivar" };
    let r = crate::ayudante::pedir(accion, args_admin(&e, &u, &p.contrasena), Duration::from_secs(120)).await.map_err(de_ayudante)?;
    crate::bitacora::anotar(&e, "seguridad", &format!("{} {} el modo blindado desde {}", u.usuario, if activar { "activó" } else { "desactivó" }, dir.ip()), Value::Null);
    refrescar().await;
    Ok(Json(r))
}

/// POST /api/seguridad/cuotas {mb, contrasena, codigo}: cuota de cada agente en la bóveda (la activa si la bóveda es
/// de antes: para los agentes un momento).
pub async fn cuotas(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConClave>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    exigir_reautenticacion(&e, dir.ip(), &u, &p.contrasena, &p.codigo)?;
    let mut a = args_admin(&e, &u, &p.contrasena);
    a["mb"] = json!(p.mb);
    let r = crate::ayudante::pedir("boveda_cuotas", a, Duration::from_secs(180)).await.map_err(de_ayudante)?;
    crate::bitacora::anotar(&e, "seguridad", &format!("{} puso la cuota de la bóveda por agente en {} desde {}", u.usuario, match r["mb"].as_u64() { Some(0) => "sin límite".to_string(), Some(m) => format!("{m} MB"), None => "?".into() }, dir.ip()), Value::Null);
    refrescar().await;
    Ok(Json(r))
}

fn qr_svg(texto: &str) -> String {
    qrcode::QrCode::with_error_correction_level(texto.as_bytes(), qrcode::EcLevel::M)
        .map(|q| q.render::<qrcode::render::svg::Color>().min_dimensions(180, 180).quiet_zone(true).build())
        .unwrap_or_default()
}

/// POST /api/seguridad/tpm/preparar {modo: activar|regenerar, contrasena, codigo} → las 24 palabras (una sola vez).
pub async fn tpm_preparar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConClave>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    exigir_reautenticacion(&e, dir.ip(), &u, &p.contrasena, &p.codigo)?;
    let modo = p.modo.as_deref().unwrap_or("activar");
    if !matches!(modo, "activar" | "regenerar") {
        return Err(error(StatusCode::BAD_REQUEST, "Modo no válido"));
    }
    let mut a = args_admin(&e, &u, &p.contrasena);
    a["modo"] = json!(modo);
    let mut r = crate::ayudante::pedir("tpm_preparar", a, Duration::from_secs(60)).await.map_err(de_ayudante)?;
    let palabras: Vec<String> = r["palabras"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    r["qr"] = json!(qr_svg(&palabras.join(" ")));
    r["servidor"] = json!(std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim());
    r["aviso_tpm"] = json!(AVISO_TPM);
    r["fecha"] = json!(crate::datos::ahora());
    Ok(Json(r))
}

#[derive(Deserialize)]
pub struct Confirmar {
    id: String,
    respuestas: Value,
}

/// POST /api/seguridad/tpm/confirmar {id, respuestas: {"4": "palabra", …}}
pub async fn tpm_confirmar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Confirmar>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    let r = crate::ayudante::pedir("tpm_confirmar", json!({ "id": p.id, "respuestas": p.respuestas }), Duration::from_secs(180)).await.map_err(de_ayudante)?;
    crate::bitacora::anotar(&e, "seguridad", &format!("{} confirmó la clave de recuperación del TPM", u.usuario), Value::Null);
    refrescar().await;
    Ok(Json(r))
}

/// POST /api/seguridad/tpm/desactivar {contrasena, codigo}
pub async fn tpm_desactivar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConClave>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    exigir_reautenticacion(&e, dir.ip(), &u, &p.contrasena, &p.codigo)?;
    let r = crate::ayudante::pedir("tpm_desactivar", args_admin(&e, &u, &p.contrasena), Duration::from_secs(180)).await.map_err(de_ayudante)?;
    refrescar().await;
    Ok(Json(r))
}

#[derive(Deserialize)]
pub struct Palabras {
    #[serde(default)]
    palabras: String,
    /// Con PIN en el TPM: al arrancar se abre con el PIN (las palabras siguen sirviendo).
    pin: Option<String>,
}

/// POST /api/seguridad/tpm/pin {pin, contrasena, codigo}: pone un PIN al TPM (al arrancar, Crewdeck esperará el PIN).
pub async fn tpm_pin(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConClave>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    exigir_reautenticacion(&e, dir.ip(), &u, &p.contrasena, &p.codigo)?;
    let mut a = args_admin(&e, &u, &p.contrasena);
    a["pin"] = json!(p.pin.unwrap_or_default());
    let r = crate::ayudante::pedir("tpm_pin_poner", a, Duration::from_secs(120)).await.map_err(de_ayudante)?;
    crate::bitacora::anotar(&e, "seguridad", &format!("{} puso un PIN al TPM de los secretos", u.usuario), Value::Null);
    refrescar().await;
    Ok(Json(r))
}

/// POST /api/seguridad/tpm/quitar-pin {palabras, contrasena, codigo}: quita el PIN (hace falta la clave de recuperación).
pub async fn tpm_quitar_pin(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConClave>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    exigir_reautenticacion(&e, dir.ip(), &u, &p.contrasena, &p.codigo)?;
    let palabras = p.palabras.unwrap_or_default();
    if palabras.len() > 2000 {
        return Err(error(StatusCode::BAD_REQUEST, "Demasiado largo"));
    }
    let mut a = args_admin(&e, &u, &p.contrasena);
    a["palabras"] = json!(palabras);
    let r = crate::ayudante::pedir("tpm_pin_quitar", a, Duration::from_secs(120)).await.map_err(de_ayudante)?;
    crate::bitacora::anotar(&e, "seguridad", &format!("{} quitó el PIN del TPM de los secretos", u.usuario), Value::Null);
    refrescar().await;
    Ok(Json(r))
}

/// POST /api/seguridad/desbloquear {palabras}: modo bloqueado → abre los secretos con la clave de recuperación.
pub async fn desbloquear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Palabras>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    if p.palabras.len() > 2000 || p.pin.as_ref().is_some_and(|x| x.len() > 256) {
        return Err(error(StatusCode::BAD_REQUEST, "Demasiado largo"));
    }
    let r = match &p.pin {
        Some(pin) => {
            let r = crate::ayudante::pedir("boveda_pin", json!({ "pin": pin }), Duration::from_secs(120)).await.map_err(de_ayudante)?;
            crate::bitacora::anotar(&e, "seguridad", &format!("{} abrió los secretos con el PIN del TPM desde {}", u.usuario, dir.ip()), Value::Null);
            r
        }
        None => {
            let r = crate::ayudante::pedir("boveda_desbloquear", json!({ "palabras": p.palabras }), Duration::from_secs(120)).await.map_err(de_ayudante)?;
            crate::bitacora::anotar(&e, "seguridad", &format!("{} desbloqueó los secretos con la clave de recuperación desde {}", u.usuario, dir.ip()), Value::Null);
            r
        }
    };
    refrescar().await;
    if !bloqueado() {
        let datos = e.0.config.datos.clone();
        if mismo_disco(&datos, &datos.join("secretos")) {
            // Este proceso no ve el montaje nuevo: se reinicia (systemd lo vuelve a arrancar en 3 s).
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_millis(800)).await;
                std::process::exit(75);
            });
        } else {
            // Las cuentas de los agentes, otra vez en sus contenedores (se reinician los que no la ven) y a seguir.
            let e2 = e.clone();
            tokio::spawn(async move {
                for f in e2.0.datos.agentes() {
                    if crate::ia_local::es_local(&f.tipo) {
                        continue;
                    }
                    if let Err(m) = crate::agentes::preparar_cuenta(f.id, &crate::api::montajes(&e2, f.id)).await {
                        eprintln!("No se pudo preparar la cuenta de «{}» en la bóveda: {m}", f.nombre);
                    }
                }
                crate::chat::reanudar_todos(&e2);
            });
        }
    }
    Ok(Json(r))
}

/// POST /api/seguridad/descartar {contrasena, codigo}: sin clave → secretos vacíos, para restaurar un respaldo.
pub async fn descartar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConClave>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    exigir_reautenticacion(&e, dir.ip(), &u, &p.contrasena, &p.codigo)?;
    let r = crate::ayudante::pedir("boveda_descartar", args_admin(&e, &u, &p.contrasena), Duration::from_secs(180)).await.map_err(de_ayudante)?;
    refrescar().await;
    let datos = e.0.config.datos.clone();
    tokio::spawn(async move {
        // secretos/ cambió de sistema de archivos: el núcleo vuelve a arrancar para verla bien.
        tokio::time::sleep(Duration::from_millis(800)).await;
        let _ = datos;
        std::process::exit(75);
    });
    Ok(Json(r))
}

/// Para quien no es administrador en modo bloqueado (la web lo enseña).
pub async fn estado_publico(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    usuario_actual(&e, &h)?;
    Ok(Json(json!({ "bloqueado": bloqueado() })))
}
