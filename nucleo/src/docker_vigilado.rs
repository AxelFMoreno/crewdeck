//! Docker vigilado (2026-12-31), la parte del núcleo: ver, activar o apagar el socket de Docker de un proyecto y
//! autorizar lo que el portero rechazó de lo que pidió por ese socket. Todo lo decide el ayudante (`portero/vigilado.rs`):
//! el núcleo solo pasa la contraseña y el código del portero, que comprueba él.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

async fn estado_portero() -> Option<Value> {
    if !crate::ayudante::disponible() {
        return None;
    }
    crate::ayudante::pedir("portero_estado", json!({}), Duration::from_secs(10)).await.ok()
}

/// GET `/api/docker/proyectos/{nombre}/docker-vigilado`: si está activado, lo que espera autorización y lo último que hizo.
pub async fn ver(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    crate::docker::proyecto_gestionado(&e, &nombre)?;
    let Some(v) = estado_portero().await else {
        return Ok(Json(json!({ "disponible": false })));
    };
    let activo = v["vigilados"].get(&nombre).cloned();
    let pendientes: Vec<Value> = v["pendientes"].as_array().into_iter().flatten().filter(|p| p["proyecto"].as_str() == Some(nombre.as_str())).cloned().collect();
    let acciones: Vec<Value> = v["acciones"].as_array().into_iter().flatten().filter(|a| a["proyecto"].as_str() == Some(nombre.as_str())).take(30).cloned().collect();
    Ok(Json(json!({
        "disponible": true,
        "valido": crate::portero::proyecto_vigilable(&nombre),
        "activo": activo.is_some(),
        "desde": activo.as_ref().map(|a| a["fecha"].clone()),
        "por": activo.as_ref().map(|a| a["por"].clone()),
        "pendientes": pendientes,
        "acciones": acciones,
    })))
}

#[derive(Deserialize)]
pub struct Cambio {
    activar: bool,
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    #[serde(default)]
    codigo_portero: String,
}

/// POST `/api/docker/proyectos/{nombre}/docker-vigilado`: activarlo (contraseña + código del portero) o apagarlo
/// (contraseña). Los contenedores que ya tienen el socket lo pierden al apagarlo; al activarlo, hay que «Aplicar».
pub async fn cambiar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(nombre): Path<String>, Json(b): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::docker::proyecto_gestionado(&e, &nombre)?;
    if !crate::portero::proyecto_vigilable(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre del proyecto no vale para el Docker vigilado (solo minúsculas, números, - y _)"));
    }
    if !crate::ayudante::disponible() {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "El ayudante del sistema no está en marcha"));
    }
    let delicado = if b.activar {
        json!([format!("Los contenedores del proyecto {nombre} podrán manejar Docker, solo para sus propios contenedores, volúmenes y redes, con las mismas reglas del portero")])
    } else {
        json!([format!("El proyecto {nombre} dejará de poder manejar Docker")])
    };
    crate::api::exigir_reautenticacion(&e, dir.ip(), &yo, &b.mi_contrasena, &b.codigo).map_err(|mut x| {
        if let Some(v) = x.2.as_mut() {
            v["delicado"] = delicado.clone();
            if b.activar {
                v["portero"] = json!(true);
            }
        }
        x
    })?;
    cambiar_ya(&e, &yo, &nombre, b.activar, &b.mi_contrasena, &b.codigo_portero, &delicado).await?;
    Ok(Json(json!({ "ok": true, "activo": b.activar })))
}

/// Activa o apaga en el ayudante (que comprueba contraseña y código del portero) y lo anota. La contraseña de Crewdeck
/// (y su código) ya la comprobó quien llama: aquí o al aplicar un proyecto que monta el socket de Docker.
pub(crate) async fn cambiar_ya(e: &Estado, yo: &crate::datos::Usuario, nombre: &str, activar: bool, contrasena: &str, codigo_portero: &str, delicado: &Value) -> R<()> {
    let admins = crate::portero::admins_de(e);
    let v = crate::ayudante::pedir(
        "portero_vigilado",
        json!({ "proyecto": nombre, "activar": activar, "usuario": yo.usuario, "contrasena": contrasena, "codigo_portero": codigo_portero, "admins": admins }),
        Duration::from_secs(20),
    )
    .await
    .map_err(|m| error(StatusCode::FORBIDDEN, &m))?;
    if let Some(x) = crate::portero::falta_codigo(&v, if yo.totp_activo { "contrasena_y_codigo" } else { "contrasena" }, Some(delicado)) {
        return Err(x);
    }
    crate::bitacora::anotar(
        e,
        "docker",
        &format!("{} {} el Docker vigilado del proyecto {nombre}", yo.usuario, if activar { "activó" } else { "apagó" }),
        json!({ "ruta": format!("docker/proyecto/{nombre}") }),
    );
    Ok(())
}

#[derive(Deserialize)]
pub struct Autorizar {
    clave: String,
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    #[serde(default)]
    codigo_portero: String,
}

/// POST `/api/docker/proyectos/{nombre}/docker-vigilado/autorizar`: aprueba lo que el portero rechazó de un contenedor
/// que pidió el proyecto por su socket (lo que se enseña en la página, exactamente eso).
pub async fn autorizar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(nombre): Path<String>, Json(b): Json<Autorizar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::docker::proyecto_gestionado(&e, &nombre)?;
    let v = estado_portero().await.ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "El ayudante del sistema no está en marcha"))?;
    let p = v["pendientes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["proyecto"].as_str() == Some(nombre.as_str()) && p["ventana"].as_str() == Some(b.clave.as_str()))
        .cloned()
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "Ya no hay nada pendiente de autorizar con ese nombre (caduca a los 15 minutos): vuelve a intentarlo desde la app"))?;
    let delicado = json!(p["resumen"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(|s| format!("{}: {s}", b.clave.split_once(':').map(|x| x.1).unwrap_or(&b.clave)))).collect::<Vec<_>>());
    if b.mi_contrasena.is_empty() {
        return Err(crate::api::Error(
            StatusCode::FORBIDDEN,
            "Para autorizarlo escribe tu contraseña y el código del portero".into(),
            Some(json!({ "pide": if yo.totp_activo { "contrasena_y_codigo" } else { "contrasena" }, "portero": true, "delicado": delicado })),
        ));
    }
    crate::docker::autorizar(&e, dir.ip(), &yo, &b.clave, &b.mi_contrasena, &b.codigo, &b.codigo_portero, &format!("Docker vigilado de {nombre}")).await?;
    crate::bitacora::anotar(&e, "docker", &format!("{} autorizó {} (Docker vigilado de {nombre})", yo.usuario, b.clave), json!({ "ruta": format!("docker/proyecto/{nombre}") }));
    Ok(Json(json!({ "ok": true })))
}
