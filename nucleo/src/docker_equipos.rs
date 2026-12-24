//! Fase 4, M4: contenedores de otros equipos por SSH (DISENO §5.6): ver, y arrancar, reiniciar o detener.
//! El usuario vinculado necesita poder usar Docker (grupo `docker`). Este servidor tiene su propia página Docker (S1).

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde_json::{json, Value};

/// Nombre o id de contenedor válidos (sin nada que el shell pueda interpretar).
pub(crate) fn nombre_valido(n: &str) -> bool {
    !n.is_empty() && n.len() <= 128 && !n.starts_with('-') && n.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Salud a partir del texto de estado de `docker ps` («Up 3 hours (healthy)»).
fn salud(estado: &str) -> Option<&'static str> {
    if estado.contains("(healthy)") {
        Some("bien")
    } else if estado.contains("(unhealthy)") {
        Some("mal")
    } else if estado.contains("(health: starting)") {
        Some("empezando")
    } else {
        None
    }
}

pub(crate) fn analizar(salida: &str) -> Vec<Value> {
    let mut v: Vec<Value> = salida
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .map(|c| {
            let estado = c["Status"].as_str().unwrap_or("");
            json!({
                "id": c["ID"], "nombre": c["Names"], "imagen": c["Image"], "estado": c["State"], "texto": estado,
                "salud": salud(estado), "proyecto": c["Labels"].as_str().and_then(|l| l.split(',').find_map(|x| x.strip_prefix("com.docker.compose.project="))),
                "puertos": c["Ports"],
            })
        })
        .collect();
    v.sort_by_key(|c| (c["estado"] != "running", c["nombre"].as_str().unwrap_or("").to_lowercase()));
    v
}

fn explicar(usuario: &str, salida: &str) -> String {
    if salida.contains("permission denied") && salida.contains("docker.sock") {
        format!("El usuario {usuario} no puede usar Docker en ese equipo. Crewdeck puede añadirlo al grupo docker con «Arreglar».")
    } else if salida.contains("command not found") || salida.contains("no se encontró") {
        "Ese equipo no tiene Docker".into()
    } else {
        salida.trim().lines().last().unwrap_or("Docker no respondió").to_string()
    }
}

fn usuario(e: &Estado, id: i64) -> R<(String, String)> {
    if id == 0 {
        return Err(error(StatusCode::BAD_REQUEST, "Los contenedores de este servidor están en la página Docker"));
    }
    e.0.datos.c().query_row("SELECT nombre, usuario FROM equipos WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| error(StatusCode::NOT_FOUND, "Ese equipo no existe"))
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (_, u) = usuario(&e, id)?;
    let (codigo, salida) = if crate::equipo_agente::es_agente(&e, id) {
        match crate::equipo_agente::ultimo(id) {
            Ok(r) => match r.docker {
                Some(d) => (0, d),
                None => return Err(error(StatusCode::BAD_GATEWAY, "Ese equipo no tiene Docker")),
            },
            Err(m) => return Err(error(StatusCode::BAD_GATEWAY, &m)),
        }
    } else {
        crate::equipos::ejecutar(&e, id, "docker ps -a --no-trunc --format '{{json .}}'", 30).await
    };
    if codigo != 0 {
        return Err(error(StatusCode::BAD_GATEWAY, &explicar(&u, &salida)));
    }
    let c = analizar(&salida);
    let encendidos = c.iter().filter(|x| x["estado"] == "running").count();
    Ok(Json(json!({ "equipo": id, "encendidos": encendidos, "contenedores": c })))
}

pub async fn accion(State(e): State<Estado>, h: HeaderMap, Path((id, contenedor, accion)): Path<(i64, String, String)>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let (nombre, u) = usuario(&e, id)?;
    let orden = match accion.as_str() {
        "arrancar" => "start",
        "reiniciar" => "restart",
        "detener" => "stop",
        _ => return Err(error(StatusCode::BAD_REQUEST, "La acción debe ser arrancar, reiniciar o detener")),
    };
    if !nombre_valido(&contenedor) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre de contenedor no válido"));
    }
    let (codigo, salida) = if crate::equipo_agente::es_agente(&e, id) {
        match crate::equipo_agente::ordenar(id, &format!("docker_{accion}"), &contenedor, 100).await {
            Ok(s) => (0, s),
            Err(m) => (1, m),
        }
    } else {
        crate::equipos::ejecutar(&e, id, &format!("docker {orden} {contenedor}"), 90).await
    };
    let ok = codigo == 0;
    let _ = e.0.datos.c().execute(
        "INSERT INTO energia_historial (momento,equipo,equipo_nombre,accion,por,ok,detalle) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![crate::datos::ahora(), id, nombre, format!("docker {accion} {contenedor}"), yo.usuario, ok as i64, (!ok).then(|| explicar(&u, &salida))],
    );
    if !ok {
        return Err(error(StatusCode::BAD_GATEWAY, &explicar(&u, &salida)));
    }
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn contenedores() {
        assert!(nombre_valido("mooi-web_1") && nombre_valido("3f2a9c"));
        assert!(!nombre_valido("a;rm -rf /") && !nombre_valido("-v") && !nombre_valido("") && !nombre_valido("a b") && !nombre_valido("$(x)"));
        let s = r#"{"ID":"abc","Names":"web","Image":"nginx","State":"running","Status":"Up 3 hours (healthy)","Labels":"com.docker.compose.project=sitio,x=y","Ports":"0.0.0.0:80->80/tcp"}
{"ID":"def","Names":"apagado","Image":"redis","State":"exited","Status":"Exited (0) 2 days ago","Labels":"","Ports":""}
no es json"#;
        let v = analizar(s);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0]["nombre"], "web");
        assert_eq!(v[0]["salud"], "bien");
        assert_eq!(v[0]["proyecto"], "sitio");
        assert_eq!(v[1]["salud"], Value::Null);
    }
}
