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

/// Cada minuto: borra lo de más de un año y, a la hora elegida, manda el resumen (una vez por día o por semana).
pub fn al_arrancar(e: Estado) {
    anotar(&e, "sistema", &format!("Crewdeck arrancó (versión {})", env!("CARGO_PKG_VERSION")), Value::Null);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let _ = e.0.datos.c().execute("DELETE FROM bitacora WHERE momento<?1", [crate::datos::ahora() - GUARDAR_DIAS * 86400]);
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
    fn dias() {
        assert!(super::dia_valido("2026-12-17"));
        assert!(!super::dia_valido("2026-12-1"));
        assert!(!super::dia_valido("2026/12/17"));
        assert!(!super::dia_valido("2026-12-1x"));
    }
}
