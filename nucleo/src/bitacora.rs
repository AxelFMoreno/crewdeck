//! Fase 5, X1: bitácora (DISENO §5.10). Registro automático de lo que pasa en la casa: agentes, aprobaciones,
//! avisos, energía, respaldos, equipos y notas. La escribe solo Crewdeck (nadie la edita) y se guarda un año.
//! Resumen diario o semanal por Telegram a los administradores.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

pub const TIPOS: &[(&str, &str)] = &[
    ("agente", "Agentes"),
    ("aprobacion", "Aprobaciones"),
    ("aviso", "Avisos"),
    ("energia", "Energía"),
    ("respaldo", "Respaldos"),
    ("equipo", "Equipos"),
    ("nota", "Notas"),
    ("sistema", "Sistema"),
    ("tarea", "Tareas programadas"),
];
const GUARDAR_DIAS: i64 = 365;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS bitacora (
            id INTEGER PRIMARY KEY,
            momento INTEGER NOT NULL,
            tipo TEXT NOT NULL,
            texto TEXT NOT NULL,
            enlace TEXT
         );
         CREATE INDEX IF NOT EXISTS bitacora_momento ON bitacora(momento);",
    )
}

/// Anota una línea. `enlace`: a qué lleva (p. ej. `{"sala":3}`, `{"aprobacion":7}`, `{"equipo":2}`, `{"nota":5}`), o Null.
pub fn anotar(e: &Estado, tipo: &str, texto: &str, enlace: Value) {
    let enlace = if enlace.is_null() { None } else { Some(enlace.to_string()) };
    let texto: String = texto.chars().take(500).collect();
    let _ = e.0.datos.c().execute(
        "INSERT INTO bitacora (momento,tipo,texto,enlace) VALUES (?1,?2,?3,?4)",
        params![crate::datos::ahora(), tipo, texto, enlace],
    );
}

#[derive(Deserialize)]
pub struct Filtro {
    /// AAAA-MM-DD en la hora local del servidor (por defecto, hoy).
    dia: Option<String>,
    tipo: Option<String>,
}

fn dia_valido(d: &str) -> bool {
    let b = d.as_bytes();
    b.len() == 10 && b[4] == b'-' && b[7] == b'-' && d.chars().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// GET /api/bitacora?dia=&tipo= (administradores).
pub async fn ver(State(e): State<Estado>, h: HeaderMap, Query(f): Query<Filtro>) -> R<Json<Value>> {
    admin(&e, &h)?;
    // Antes de tomar la base: config() también la usa.
    let resumen = config(&e);
    let c = e.0.datos.c();
    let hoy: String = c.query_row("SELECT date('now','localtime')", [], |r| r.get(0)).unwrap_or_default();
    let dia = f.dia.filter(|d| !d.is_empty()).unwrap_or(hoy);
    if !dia_valido(&dia) {
        return Err(error(StatusCode::BAD_REQUEST, "El día va como AAAA-MM-DD"));
    }
    let tipo = f.tipo.filter(|t| !t.is_empty());
    if let Some(t) = &tipo {
        if !TIPOS.iter().any(|x| x.0 == t) {
            return Err(error(StatusCode::BAD_REQUEST, "Tipo desconocido"));
        }
    }
    let mut q = c
        .prepare(
            "SELECT id,momento,tipo,texto,enlace FROM bitacora
             WHERE date(momento,'unixepoch','localtime')=?1 AND (?2 IS NULL OR tipo=?2) ORDER BY momento DESC, id DESC LIMIT 2000",
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer la bitácora"))?;
    let lineas: Vec<Value> = q
        .query_map(params![dia, tipo], |r| {
            let enlace: Option<String> = r.get(4)?;
            Ok(json!({ "id": r.get::<_, i64>(0)?, "momento": r.get::<_, i64>(1)?, "tipo": r.get::<_, String>(2)?, "texto": r.get::<_, String>(3)?,
                "enlace": enlace.and_then(|x| serde_json::from_str::<Value>(&x).ok()) }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    // Días con algo anotado en los últimos 60 días (para el calendario).
    let dias: Vec<String> = c
        .prepare("SELECT DISTINCT date(momento,'unixepoch','localtime') d FROM bitacora WHERE momento>?1 ORDER BY d DESC")
        .and_then(|mut q| q.query_map([crate::datos::ahora() - 60 * 86400], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()))
        .unwrap_or_default();
    Ok(Json(json!({
        "dia": dia, "lineas": lineas, "dias": dias,
        "tipos": TIPOS.iter().map(|(k, n)| json!({ "id": k, "nombre": n })).collect::<Vec<_>>(),
        "resumen": resumen,
    })))
}

// ---------- Resumen por Telegram ----------

fn config(e: &Estado) -> Value {
    let v = e.0.datos.ajuste("bitacora_resumen").and_then(|x| serde_json::from_str::<Value>(&x).ok()).unwrap_or(Value::Null);
    json!({
        "frecuencia": v["frecuencia"].as_str().unwrap_or("no"),
        "hora": v["hora"].as_i64().unwrap_or(21),
        "telegram": crate::telegram::para_vigilante(e).is_some(),
    })
}

#[derive(Deserialize)]
pub struct PedidoResumen {
    /// «no», «diario» o «semanal» (el semanal sale los domingos).
    frecuencia: String,
    hora: i64,
}

/// PUT /api/bitacora/resumen {frecuencia, hora} (administradores).
pub async fn poner_resumen(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedidoResumen>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !["no", "diario", "semanal"].contains(&p.frecuencia.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "La frecuencia es «no», «diario» o «semanal»"));
    }
    if !(0..=23).contains(&p.hora) {
        return Err(error(StatusCode::BAD_REQUEST, "La hora va de 0 a 23"));
    }
    if p.frecuencia != "no" && crate::telegram::para_vigilante(&e).is_none() {
        return Err(error(StatusCode::CONFLICT, "Primero configura Telegram y vincula el chat de un administrador"));
    }
    let _ = e.0.datos.poner_ajuste("bitacora_resumen", &json!({ "frecuencia": p.frecuencia, "hora": p.hora }).to_string());
    Ok(Json(config(&e)))
}

/// POST /api/bitacora/resumen/probar: manda ya el resumen de las últimas 24 h (o 7 días si es semanal).
pub async fn probar_resumen(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    if crate::telegram::para_vigilante(&e).is_none() {
        return Err(error(StatusCode::CONFLICT, "Primero configura Telegram y vincula el chat de un administrador"));
    }
    let dias = if config(&e)["frecuencia"] == "semanal" { 7 } else { 1 };
    let texto = resumen(&e, dias);
    crate::telegram::avisar_admins(&e, &texto);
    Ok(Json(json!({ "texto": texto })))
}

/// Texto del resumen de los últimos `dias` días.
pub(crate) fn resumen(e: &Estado, dias: i64) -> String {
    let desde = crate::datos::ahora() - dias * 86400;
    let c = e.0.datos.c();
    let cuenta = |tipo: &str| -> i64 { c.query_row("SELECT COUNT(*) FROM bitacora WHERE momento>?1 AND tipo=?2", params![desde, tipo], |r| r.get(0)).unwrap_or(0) };
    let lineas = |tipo: &str, n: i64| -> Vec<String> {
        c.prepare("SELECT strftime('%d/%m %H:%M',momento,'unixepoch','localtime'),texto FROM bitacora WHERE momento>?1 AND tipo=?2 ORDER BY momento DESC LIMIT ?3")
            .and_then(|mut q| q.query_map(params![desde, tipo, n], |r| Ok(format!("{} {}", r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map(|f| f.filter_map(Result::ok).collect()))
            .unwrap_or_default()
    };
    let (turnos, coste): (i64, f64) = c
        .query_row("SELECT COUNT(*),COALESCE(SUM(coste_usd),0) FROM turnos WHERE momento>?1 AND error=0", [desde], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap_or((0, 0.0));
    let abiertos: i64 = c.query_row("SELECT COUNT(*) FROM avisos WHERE termino IS NULL", [], |r| r.get(0)).unwrap_or(0);

    let titulo = if dias == 1 { "Resumen del día".to_string() } else { format!("Resumen de los últimos {dias} días") };
    let mut s = format!("{titulo} en {}\n", crate::sistema::nombre_equipo());
    s.push_str(&format!("\nAgentes: {turnos} respuestas (US$ {coste:.2})"));
    let aprob = cuenta("aprobacion");
    if aprob > 0 {
        s.push_str(&format!("\nAprobaciones: {aprob}"));
    }
    s.push_str(&format!("\nAvisos: {} nuevos o cerrados; {abiertos} siguen abiertos", cuenta("aviso")));
    for (tipo, nombre, n) in [("aviso", "Avisos", 8), ("energia", "Energía", 5), ("respaldo", "Respaldos", 5), ("equipo", "Equipos", 5), ("nota", "Notas", 5)] {
        let v = lineas(tipo, n);
        if !v.is_empty() {
            s.push_str(&format!("\n\n{nombre}:"));
            for l in v {
                s.push_str(&format!("\n- {l}"));
            }
        }
    }
    if turnos == 0 && aprob == 0 && cuenta("aviso") == 0 && cuenta("energia") == 0 && cuenta("respaldo") == 0 {
        s.push_str("\n\nTodo tranquilo: no pasó nada que contar.");
    }
    s
}

/// «3 h 12 min», «45 min».
fn duracion(ms: i64) -> String {
    let m = (ms + 30_000) / 60_000;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// «1,2 M», «350 mil», «800».
fn cantidad(n: i64) -> String {
    if n >= 1_000_000 {
        format!("{:.1} M", n as f64 / 1e6).replace('.', ",")
    } else if n >= 1000 {
        format!("{} mil", (n + 500) / 1000)
    } else {
        n.to_string()
    }
}

/// Resumen de los agentes entre `desde` y `hasta` (idea de WaveMascot, ene-2027): turnos, tiempo trabajando, tokens,
/// coste, hora pico, quién trabajó más, modelos y salas. None si no hubo turnos.
pub(crate) fn resumen_agentes(c: &rusqlite::Connection, desde: i64, hasta: i64) -> Option<String> {
    let total = |d: i64, h: i64| -> (i64, i64, i64, f64) {
        c.query_row(
            "SELECT COUNT(*), COALESCE(SUM(duracion_ms),0), COALESCE(SUM(tokens),0), COALESCE(SUM(coste_usd),0) FROM turnos WHERE momento>=?1 AND momento<?2 AND error=0",
            [d, h],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap_or((0, 0, 0, 0.0))
    };
    let (n, ms, tokens, usd) = total(desde, hasta);
    if n == 0 {
        return None;
    }
    let lista = |sql: &str| -> Vec<(String, i64)> {
        let Ok(mut st) = c.prepare(sql) else { return vec![] };
        st.query_map([desde, hasta], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.flatten().collect()).unwrap_or_default()
    };
    let junta = |l: &[(String, i64)]| l.iter().map(|(a, b)| format!("{a} ({b})")).collect::<Vec<_>>().join(", ");
    let mut t = format!("Resumen semanal de los agentes: {n} turnos, {} trabajando, {} tokens", duracion(ms), cantidad(tokens));
    if usd >= 0.01 {
        t.push_str(&format!(", {usd:.2} USD").replace('.', ","));
    }
    let antes = total(desde - (hasta - desde), desde).0;
    if antes > 0 {
        let pc = ((n - antes) as f64 / antes as f64 * 100.0).round() as i64;
        t.push_str(&match pc {
            0 => " (igual que la semana anterior)".to_string(),
            p if p > 0 => format!(" (+{p} % que la semana anterior)"),
            p => format!(" ({p} % que la semana anterior)"),
        });
    }
    t.push('.');
    if let Some((h, _)) = lista("SELECT CAST(strftime('%H',momento,'unixepoch','localtime') AS INTEGER) || '', COUNT(*) FROM turnos WHERE momento>=?1 AND momento<?2 AND error=0 GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT 1").first() {
        t.push_str(&format!(" Hora pico: {h}:00."));
    }
    let ags = lista("SELECT a.nombre, COUNT(*) FROM turnos t JOIN agentes a ON a.id=t.agente WHERE t.momento>=?1 AND t.momento<?2 AND t.error=0 GROUP BY a.id ORDER BY 2 DESC, 1 LIMIT 4");
    if !ags.is_empty() {
        t.push_str(&format!(" Agentes: {}.", junta(&ags)));
    }
    let mods = lista("SELECT CASE WHEN t.modelo<>'' THEN t.modelo ELSE a.tipo END, COUNT(*) FROM turnos t JOIN agentes a ON a.id=t.agente WHERE t.momento>=?1 AND t.momento<?2 AND t.error=0 GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT 3");
    if !mods.is_empty() {
        t.push_str(&format!(" Modelos: {}.", junta(&mods)));
    }
    let salas = lista("SELECT s.nombre, COUNT(*) FROM turnos t JOIN salas s ON s.id=t.sala WHERE t.momento>=?1 AND t.momento<?2 AND t.error=0 GROUP BY s.id ORDER BY 2 DESC, 1 LIMIT 4");
    if !salas.is_empty() {
        t.push_str(&format!(" Salas: {}.", junta(&salas)));
    }
    Some(t)
}

/// Los lunes a las 8 (hora del servidor), una entrada con el resumen de la semana de los agentes.
fn resumen_semanal(e: &Estado) {
    let c = e.0.datos.c();
    let Ok((hoy, hora, dia, inicio)) = c.query_row(
        "SELECT date('now','localtime'), CAST(strftime('%H','now','localtime') AS INTEGER), CAST(strftime('%w','now','localtime') AS INTEGER),
                CAST(strftime('%s','now','localtime','start of day','utc') AS INTEGER)",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)),
    ) else {
        return;
    };
    if dia != 1 || hora < 8 || e.0.datos.ajuste("bitacora_agentes_semana").as_deref() == Some(hoy.as_str()) {
        return;
    }
    drop(c);
    let _ = e.0.datos.poner_ajuste("bitacora_agentes_semana", &hoy);
    if let Some(t) = resumen_agentes(&e.0.datos.c(), inicio - 7 * 86400, inicio) {
        anotar(e, "agente", &t, json!({ "ruta": "agentes" }));
    }
}

/// Cada minuto: borra lo de más de un año y, a la hora elegida, manda el resumen (una vez por día o por semana).
pub fn al_arrancar(e: Estado) {
    anotar(&e, "sistema", &format!("Crewdeck arrancó (versión {})", env!("CARGO_PKG_VERSION")), Value::Null);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let _ = e.0.datos.c().execute("DELETE FROM bitacora WHERE momento<?1", [crate::datos::ahora() - GUARDAR_DIAS * 86400]);
            resumen_semanal(&e);
            let cfg = config(&e);
            let frecuencia = cfg["frecuencia"].as_str().unwrap_or("no").to_string();
            if frecuencia == "no" {
                continue;
            }
            let (hoy, hora, dia_semana): (String, i64, i64) = e
                .0
                .datos
                .c()
                .query_row("SELECT date('now','localtime'), CAST(strftime('%H','now','localtime') AS INTEGER), CAST(strftime('%w','now','localtime') AS INTEGER)", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .unwrap_or_default();
            if hora != cfg["hora"].as_i64().unwrap_or(21) || (frecuencia == "semanal" && dia_semana != 0) {
                continue;
            }
            if e.0.datos.ajuste("bitacora_resumen_ultimo").as_deref() == Some(hoy.as_str()) {
                continue;
            }
            let _ = e.0.datos.poner_ajuste("bitacora_resumen_ultimo", &hoy);
            let texto = resumen(&e, if frecuencia == "semanal" { 7 } else { 1 });
            crate::telegram::avisar_admins(&e, &texto);
        }
    });
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn resumen_de_los_agentes() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE agentes (id INTEGER PRIMARY KEY, nombre TEXT, tipo TEXT);
             CREATE TABLE salas (id INTEGER PRIMARY KEY, nombre TEXT);
             CREATE TABLE turnos (id INTEGER PRIMARY KEY, agente INTEGER, momento INTEGER, coste_usd REAL, duracion_ms INTEGER, error INTEGER, tokens INTEGER, sala INTEGER, modelo TEXT NOT NULL DEFAULT '');
             INSERT INTO agentes VALUES (1,'Claude','claude'),(2,'Gemini','gemini');
             INSERT INTO salas VALUES (1,'Crewdeck'),(2,'Casa');
             INSERT INTO turnos(agente,momento,coste_usd,duracion_ms,error,tokens,sala,modelo) VALUES
               (1,1000,0.5,3600000,0,800000,1,'opus'),(1,1100,0.25,600000,0,300000,1,'opus'),(2,1200,0,1200000,0,150000,2,''),
               (2,1300,0,5000,1,0,2,''),(1,100,0,1000,0,10,NULL,'');",
        )
        .unwrap();
        assert!(super::resumen_agentes(&c, 5000, 6000).is_none());
        let t = super::resumen_agentes(&c, 900, 1900).unwrap();
        assert!(t.starts_with("Resumen semanal de los agentes: 3 turnos, 1 h 30 min trabajando, 1,2 M tokens, 0,75 USD (+200 % que la semana anterior)."), "{t}");
        assert!(t.contains("Agentes: Claude (2), Gemini (1).") && t.contains("Modelos: opus (2), gemini (1).") && t.contains("Salas: Crewdeck (2), Casa (1).") && t.contains("Hora pico: "), "{t}");
        assert!(t.chars().count() <= 500);
        assert_eq!((super::duracion(45 * 60_000), super::cantidad(350_400), super::cantidad(800)), ("45 min".into(), "350 mil".into(), "800".into()));
    }

    #[test]
    fn dias() {
        assert!(super::dia_valido("2026-12-17"));
        assert!(!super::dia_valido("2026-12-1"));
        assert!(!super::dia_valido("2026/12/17"));
        assert!(!super::dia_valido("2026-12-1x"));
    }
}
