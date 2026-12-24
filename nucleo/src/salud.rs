//! Fase 4, M4: salud SMART de los discos de este servidor, con avisos antes de que fallen (DISENO §5.6).
//! Cada 6 h se lee SMART (ayudante root) y se guarda una foto diaria por disco para ver cuánto suben
//! los ciclos del cabezal (*Load_Cycle_Count*) al día.

use crate::api::{admin, Estado, R};
use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use rusqlite::params;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

const CADA: Duration = Duration::from_secs(6 * 3600);
/// Ciclos del cabezal al día a partir de los que se avisa (300 000 de vida típica = menos de un año a este ritmo).
pub(crate) const CICLOS_DIA: f64 = 1000.0;
/// Desgaste de un SSD NVMe (%).
const DESGASTE: f64 = 90.0;

static ULTIMA: Mutex<Option<(i64, Vec<Value>)>> = Mutex::new(None);

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS smart_dias (
           serie TEXT NOT NULL, dia INTEGER NOT NULL, ciclos INTEGER, reasignados INTEGER, horas INTEGER,
           PRIMARY KEY (serie, dia));",
    )
}

/// Problemas de un disco: (clave corta, texto). Vacío = bien.
pub(crate) fn evaluar(disco: &str, s: &Value, ciclos_dia: Option<f64>) -> Vec<(&'static str, String)> {
    let n = |k: &str| s[k].as_i64().unwrap_or(0);
    let modelo = s["modelo"].as_str().map(|m| format!(" ({m})")).unwrap_or_default();
    let mut v = vec![];
    if s["bien"] == false {
        v.push(("falla", format!("el disco {disco}{modelo} dice que va a fallar (SMART): copia sus datos cuanto antes")));
    }
    let (r, p, i) = (n("reasignados"), n("pendientes"), n("irrecuperables"));
    if r + p + i > 0 {
        v.push(("sectores", format!("el disco {disco}{modelo} tiene sectores dañados (reasignados {r}, pendientes {p}, irrecuperables {i}): vigílalo y ten copia")));
    }
    if n("errores_medio") > 0 {
        v.push(("nvme", format!("el disco {disco}{modelo} tiene {} errores de medio (NVMe)", n("errores_medio"))));
    }
    if s["desgaste_pct"].as_f64().is_some_and(|d| d >= DESGASTE) {
        v.push(("desgaste", format!("el SSD {disco}{modelo} está gastado al {}%", n("desgaste_pct"))));
    }
    if let Some(c) = ciclos_dia.filter(|c| *c >= CICLOS_DIA) {
        v.push(("ciclos", format!("el disco {disco}{modelo} aparca el cabezal {c:.0} veces al día (Load_Cycle {}): revisa su ahorro de energía (APM)", n("ciclos_cabezal"))));
    }
    v
}

/// Discos enteros de este servidor (sin loop, zram ni lectores de CD).
async fn discos() -> Vec<String> {
    let Ok(o) = tokio::process::Command::new("lsblk").args(["-dnpo", "NAME,TYPE"]).output().await else { return vec![] };
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|l| l.split_once(' ').filter(|x| x.1.trim() == "disk").map(|x| x.0.to_string()))
        .filter(|n| !n.starts_with("/dev/loop") && !n.starts_with("/dev/zram") && !n.starts_with("/dev/sr"))
        .collect()
}

/// Ciclos al día desde la foto más antigua de los últimos 3 días (necesita al menos ~20 h de diferencia).
fn ritmo(e: &Estado, serie: &str, ciclos: i64, hoy: i64) -> Option<f64> {
    let (dia, antes): (i64, i64) = e.0.datos.c().query_row(
        "SELECT dia, ciclos FROM smart_dias WHERE serie=?1 AND dia>=?2 AND dia<?3 AND ciclos IS NOT NULL ORDER BY dia LIMIT 1",
        params![serie, hoy - 3, hoy],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).ok()?;
    let dias = (hoy - dia) as f64;
    (dias >= 1.0 && ciclos >= antes).then(|| (ciclos - antes) as f64 / dias)
}

async fn revisar(e: &Estado) {
    let ahora = crate::datos::ahora();
    let hoy = ahora / 86400;
    let equipo = crate::sistema::nombre_equipo();
    let mut lista = vec![];
    for d in discos().await {
        let Ok(s) = crate::ayudante::pedir("smart", json!({ "ruta": d }), Duration::from_secs(60)).await else { continue };
        if s["disponible"] == false {
            continue;
        }
        let corto = d.trim_start_matches("/dev/").to_string();
        let serie = s["serie"].as_str().filter(|x| !x.is_empty()).unwrap_or(&corto).to_string();
        let ciclos = s["ciclos_cabezal"].as_i64();
        let por_dia = ciclos.and_then(|c| ritmo(e, &serie, c, hoy));
        let _ = e.0.datos.c().execute(
            "INSERT INTO smart_dias (serie,dia,ciclos,reasignados,horas) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(serie,dia) DO NOTHING",
            params![serie, hoy, ciclos, s["reasignados"].as_i64(), s["horas"].as_i64()],
        );
        let problemas = evaluar(&corto, &s, por_dia);
        for clave in ["falla", "sectores", "nvme", "desgaste", "ciclos"] {
            let p = problemas.iter().find(|x| x.0 == clave);
            let tipo = format!("smart:{serie}:{clave}");
            crate::monitoreo::aviso_externo(e, 0, &equipo, &tipo, p.is_some(), &format!("{equipo}: {}", p.map(|x| x.1.as_str()).unwrap_or("")), &format!("{equipo}: el disco {corto} ya no muestra ese problema"));
        }
        lista.push(json!({
            "disco": corto, "modelo": s["modelo"], "serie": serie, "bien": s["bien"], "temperatura": s["temperatura"], "horas": s["horas"],
            "reasignados": s["reasignados"], "pendientes": s["pendientes"], "irrecuperables": s["irrecuperables"],
            "ciclos_cabezal": ciclos, "ciclos_dia": por_dia.map(|c| c.round()), "desgaste_pct": s["desgaste_pct"],
            "problemas": problemas.iter().map(|p| p.1.clone()).collect::<Vec<_>>(),
        }));
    }
    let _ = e.0.datos.c().execute("DELETE FROM smart_dias WHERE dia < ?1", [hoy - 400]);
    *ULTIMA.lock().unwrap_or_else(|x| x.into_inner()) = Some((ahora, lista));
}

pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(90)).await;
        loop {
            revisar(&e).await;
            tokio::time::sleep(CADA).await;
        }
    });
}

/// La última revisión SMART de los discos de este servidor.
pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let u = ULTIMA.lock().unwrap_or_else(|x| x.into_inner()).clone();
    Ok(Json(json!({
        "revisado": u.as_ref().map(|x| x.0), "cada_horas": CADA.as_secs() / 3600, "ciclos_dia_aviso": CICLOS_DIA,
        "discos": u.map(|x| x.1).unwrap_or_default(),
    })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn evalua() {
        let bien = json!({ "bien": true, "reasignados": 0, "pendientes": 0, "irrecuperables": 0, "ciclos_cabezal": 57211, "modelo": "WD10" });
        assert!(evaluar("sda", &bien, Some(12.0)).is_empty());
        assert!(evaluar("sda", &bien, None).is_empty());
        let claves = |v: Vec<(&'static str, String)>| v.into_iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(claves(evaluar("sda", &bien, Some(4200.0))), vec!["ciclos"]);
        let mal = json!({ "bien": false, "reasignados": 8, "pendientes": 0, "irrecuperables": 1 });
        assert_eq!(claves(evaluar("sdb", &mal, None)), vec!["falla", "sectores"]);
        let nvme = json!({ "bien": true, "errores_medio": 2, "desgaste_pct": 95 });
        assert_eq!(claves(evaluar("nvme0n1", &nvme, None)), vec!["nvme", "desgaste"]);
    }
}
