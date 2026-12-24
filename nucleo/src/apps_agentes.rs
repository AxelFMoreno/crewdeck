//! «Dar acceso a los agentes» (2026-12-24, decisión del proyecto): una app de la casa (un contenedor con un puerto
//! publicado) se abre a los agentes que elija el administrador, y solo a esos.
//!
//! Los agentes salen por el proxy de Crewdeck (`salida.rs`); cada uno lleva su token. Aquí se guarda qué agente
//! llega a qué contenedor y puerto, y se escribe en la lista del proxy como `@<huella del token> <ip>:<puerto>`.
//! Solo se escribe si ese contenedor sigue publicando ese puerto: si la app se borra y otra ocupa el puerto, el
//! acceso no pasa solo a la otra. Los agentes con «Internet libre» ya llegan a todo; a ellos solo les sirven las
//! instrucciones.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Mutex;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_accesos (
           contenedor TEXT NOT NULL, puerto INTEGER NOT NULL,
           agente INTEGER NOT NULL REFERENCES agentes(id) ON DELETE CASCADE,
           nota TEXT NOT NULL DEFAULT '', creado INTEGER NOT NULL,
           PRIMARY KEY (contenedor, puerto, agente));",
    )
}

/// Lo que vale ahora mismo: (agente, contenedor, puerto, dirección, nota). Se rehace al cambiar algo, al arrancar
/// y cada 15 minutos; lo usan la lista del proxy (que es síncrona) y las instrucciones de cada agente.
static VIGENTES: Mutex<Vec<(i64, String, u16, String, String)>> = Mutex::new(Vec::new());

/// La IP de este servidor en la red de casa (la de la interfaz de la ruta por defecto). Desde el proxy se llega a
/// los puertos publicados por ella.
pub fn ip_servidor() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect(("1.1.1.1", 9)).ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then(|| ip.to_string())
}

fn filas(e: &Estado) -> Vec<(String, u16, i64, String)> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT contenedor, puerto, agente, nota FROM app_accesos ORDER BY contenedor, puerto, agente") else { return vec![] };
    q.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u16, r.get(2)?, r.get(3)?))).map(|f| f.flatten().collect()).unwrap_or_default()
}

/// Solo las filas cuyo contenedor sigue publicando ese puerto, con la dirección por la que se llega.
pub(crate) fn vigentes_de(filas: &[(String, u16, i64, String)], publicados: &std::collections::HashMap<u16, String>, ip: Option<&str>) -> Vec<(i64, String, u16, String, String)> {
    let Some(ip) = ip else { return vec![] };
    filas
        .iter()
        .filter(|(ct, p, _, _)| publicados.get(p).is_some_and(|n| n == ct))
        .map(|(ct, p, a, nota)| (*a, ct.clone(), *p, format!("{ip}:{p}"), nota.clone()))
        .collect()
}

/// Vuelve a calcular lo vigente y reescribe la lista del proxy. Devuelve los agentes afectados (para sus reglas).
pub async fn al_dia(e: &Estado) -> Vec<i64> {
    let publicados = crate::docker::puertos_publicados().await;
    let v = vigentes_de(&filas(e), &publicados, ip_servidor().as_deref());
    let mut agentes: Vec<i64> = v.iter().map(|x| x.0).collect();
    {
        let mut g = VIGENTES.lock().unwrap_or_else(|x| x.into_inner());
        agentes.extend(g.iter().map(|x| x.0));
        *g = v;
    }
    agentes.sort_unstable();
    agentes.dedup();
    crate::ia_local::salida_al_dia(e);
    agentes
}

/// Para la lista del proxy: agente → `ip:puerto`.
pub fn para_salida() -> Vec<(i64, String)> {
    VIGENTES.lock().unwrap_or_else(|x| x.into_inner()).iter().map(|x| (x.0, x.3.clone())).collect()
}

/// La sección de sus reglas (vacía si no tiene ninguna app).
pub fn instrucciones(agente: i64) -> String {
    let v: Vec<(String, u16, String, String)> = VIGENTES.lock().unwrap_or_else(|x| x.into_inner()).iter().filter(|x| x.0 == agente).map(|x| (x.1.clone(), x.2, x.3.clone(), x.4.clone())).collect();
    if v.is_empty() {
        return String::new();
    }
    let mut s = String::from("\n# Apps de la casa\n\nPuedes usar estas apps por HTTP (con curl, fetch o su API), solo en esa dirección y ese puerto. Pasa por el proxy de Crewdeck como el resto de tu salida; no hace falta configurar nada:\n");
    for (ct, _, dir, nota) in v {
        s.push_str(&format!("- `{ct}`: http://{dir}{}\n", if nota.is_empty() { String::new() } else { format!(" — {nota}") }));
    }
    s.push_str("No cambies su configuración ni borres datos si no te lo piden, y no metas en ellas contraseñas que no te hayan dado para eso.\n");
    s
}

// ---------- Administradores ----------

/// Contenedor por su id o nombre: (nombre, puertos publicados TCP). Los de Crewdeck y los agentes no se abren.
async fn contenedor(e: &Estado, id: &str) -> R<(String, Vec<u16>)> {
    let (nombre, _, puertos, _) = crate::docker::datos_para_acceso(e, id).await?;
    if nombre.starts_with("crewdeck-") {
        return Err(error(StatusCode::FORBIDDEN, "Es de Crewdeck: no se abre a los agentes desde aquí"));
    }
    Ok((nombre, puertos))
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (nombre, puertos) = contenedor(&e, &id).await?;
    let filas: Vec<(String, u16, i64, String)> = filas(&e).into_iter().filter(|f| f.0 == nombre).collect();
    let agentes: Vec<Value> = e
        .0
        .datos
        .agentes()
        .into_iter()
        .filter(|a| !crate::ia_local::es_local(&a.tipo))
        .map(|a| {
            let suyos: Vec<u16> = filas.iter().filter(|f| f.2 == a.id).map(|f| f.1).collect();
            json!({ "id": a.id, "nombre": a.nombre, "puertos": suyos, "internet_libre": crate::salida::libre(a.id) })
        })
        .collect();
    let notas: serde_json::Map<String, Value> = filas.iter().map(|f| (f.1.to_string(), json!(f.3))).collect();
    Ok(Json(json!({ "contenedor": nombre, "puertos": puertos, "agentes": agentes, "notas": notas, "ip": ip_servidor() })))
}

#[derive(Deserialize)]
pub struct Cambio {
    puerto: u16,
    #[serde(default)]
    agentes: Vec<i64>,
    #[serde(default)]
    nota: String,
}

pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let (nombre, puertos) = contenedor(&e, &id).await?;
    if !puertos.contains(&p.puerto) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese puerto no lo publica este contenedor"));
    }
    let nota: String = p.nota.trim().chars().filter(|c| !c.is_control()).take(200).collect();
    let validos: Vec<i64> = e.0.datos.agentes().into_iter().filter(|a| !crate::ia_local::es_local(&a.tipo)).map(|a| a.id).collect();
    if let Some(x) = p.agentes.iter().find(|x| !validos.contains(x)) {
        return Err(error(StatusCode::BAD_REQUEST, &format!("El agente {x} no existe o no tiene contenedor")));
    }
    let antes: Vec<i64> = filas(&e).into_iter().filter(|f| f.0 == nombre && f.1 == p.puerto).map(|f| f.2).collect();
    {
        let c = e.0.datos.c();
        c.execute("DELETE FROM app_accesos WHERE contenedor=?1 AND puerto=?2", params![nombre, p.puerto]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
        for a in &p.agentes {
            c.execute("INSERT OR IGNORE INTO app_accesos (contenedor, puerto, agente, nota, creado) VALUES (?1,?2,?3,?4,?5)", params![nombre, p.puerto, a, nota, crate::datos::ahora()])
                .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
        }
    }
    let nombres: Vec<String> = p.agentes.iter().map(|a| crate::peticiones::nombre_agente(&e, *a)).collect();
    let texto = if nombres.is_empty() { format!("{} cerró «{nombre}» (puerto {}) a los agentes", yo.usuario, p.puerto) } else { format!("{} abrió «{nombre}» (puerto {}) a {}", yo.usuario, p.puerto, nombres.join(", ")) };
    crate::bitacora::anotar(&e, "sistema", &texto, json!({ "ruta": "docker", "contenedor": nombre, "puerto": p.puerto }));
    let mut tocados = al_dia(&e).await;
    tocados.extend(antes);
    tocados.sort_unstable();
    tocados.dedup();
    crate::api::refrescar_reglas(&e, &tocados).await;
    ver(State(e), h, Path(id)).await
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn solo_lo_que_sigue_publicado() {
        let filas = vec![("jellyfin".to_string(), 8096u16, 1i64, "películas".to_string()), ("viejo".into(), 9000, 1, String::new()), ("jellyfin".into(), 8096, 2, String::new())];
        let mut p = std::collections::HashMap::new();
        p.insert(8096u16, "jellyfin".to_string());
        p.insert(9000, "otra-app".to_string());
        let v = vigentes_de(&filas, &p, Some("192.168.0.10"));
        assert_eq!(v.len(), 2, "el 9000 ahora es de otra app: no pasa a ella");
        assert_eq!(v[0], (1, "jellyfin".into(), 8096, "192.168.0.10:8096".into(), "películas".into()));
        assert!(vigentes_de(&filas, &p, None).is_empty(), "sin IP no se abre nada");
        // Lo que se escribe en la lista del proxy es una regla válida de host:puerto.
        assert_eq!(crate::salida::regla(&v[0].3), Some(crate::salida::Regla::Exacto("192.168.0.10".into(), 8096)));
    }

    #[test]
    fn tabla() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE agentes (id INTEGER PRIMARY KEY, nombre TEXT);").unwrap();
        crear_tablas(&c).unwrap();
        crear_tablas(&c).unwrap();
        c.execute("INSERT INTO agentes VALUES (1,'eco')", []).unwrap();
        c.execute("INSERT INTO app_accesos (contenedor,puerto,agente,creado) VALUES ('x',80,1,0)", []).unwrap();
        c.execute("DELETE FROM agentes WHERE id=1", []).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM app_accesos", [], |r| r.get::<_, i64>(0)).unwrap(), 0, "al borrar el agente se van sus accesos");
    }
}
