//! Usuarios y roles (DISENO §5.15): cuentas locales con rol administrador, miembro o invitado.
//! Solo un administrador las gestiona, y cada cambio pide de nuevo su contraseña. Nunca se queda el servidor sin administrador.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;

pub const ROLES: [&str; 3] = ["administrador", "miembro", "invitado"];
const MIN_CONTRASENA: usize = 10;

/// Mismas reglas que el primer administrador (asistente): 3 a 32, letras y números sin acentos, punto, - y _.
fn nombre_valido(n: &str) -> bool {
    crate::api::usuario_valido(n)
}

fn administradores(e: &Estado) -> i64 {
    e.0.datos.c().query_row("SELECT COUNT(*) FROM usuarios WHERE rol='administrador'", [], |r| r.get(0)).unwrap_or(0)
}

fn rol_de(e: &Estado, id: i64) -> R<(String, String)> {
    e.0.datos
        .c()
        .query_row("SELECT usuario, rol FROM usuarios WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|_| error(StatusCode::NOT_FOUND, "Ese usuario no existe"))
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let ahora = crate::datos::ahora();
    let l: Vec<Value> = {
        let c = e.0.datos.c();
        let mut q = c
            .prepare(
                "SELECT u.id, u.usuario, u.rol, u.totp_secreto IS NOT NULL, u.creado,
                        (SELECT COUNT(*) FROM sesiones s WHERE s.usuario_id=u.id AND s.expira>?1),
                        (SELECT MAX(s.creada) FROM sesiones s WHERE s.usuario_id=u.id)
                 FROM usuarios u ORDER BY u.rol='administrador' DESC, u.usuario",
            )
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base de datos"))?;
        let v = q
            .query_map([ahora], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "usuario": r.get::<_, String>(1)?, "rol": r.get::<_, String>(2)?,
                    "totp_activo": r.get::<_, bool>(3)?, "creado": r.get::<_, i64>(4)?,
                    "sesiones": r.get::<_, i64>(5)?, "ultima_sesion": r.get::<_, Option<i64>>(6)?,
                }))
            })
            .map(|f| f.filter_map(Result::ok).collect())
            .unwrap_or_default();
        v
    };
    Ok(Json(json!({ "usuarios": l, "roles": ROLES, "yo": yo.id, "min_contrasena": MIN_CONTRASENA })))
}

#[derive(Deserialize)]
pub struct Nuevo {
    usuario: String,
    contrasena: String,
    rol: String,
    /// La del administrador que hace el cambio.
    mi_contrasena: String,
}

pub async fn crear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Nuevo>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let usuario = p.usuario.trim();
    if !nombre_valido(usuario) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido: de 3 a 32 letras (sin acentos), números, punto, - y _"));
    }
    if !ROLES.contains(&p.rol.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Rol no válido"));
    }
    if p.contrasena.chars().count() < MIN_CONTRASENA {
        return Err(error(StatusCode::BAD_REQUEST, &format!("La contraseña debe tener al menos {MIN_CONTRASENA} caracteres")));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let hash = crate::api::hashear(&p.contrasena)?;
    let id = e.0.datos.crear_usuario(usuario, &hash, &p.rol).map_err(|_| error(StatusCode::CONFLICT, "Ya existe un usuario con ese nombre"))?;
    crate::archivos::apartar_personal(&e, id, "sobrante");
    if p.rol == "administrador" {
        crate::portero::sincronizar_admins(&e, &yo.usuario, &p.mi_contrasena).await;
    }
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "usuario": usuario, "rol": p.rol }))))
}

#[derive(Deserialize)]
pub struct Cambio {
    rol: Option<String>,
    /// Contraseña nueva (restablecer): cierra todas sus sesiones.
    contrasena: Option<String>,
    /// Quitar su verificación en dos pasos (si perdió el teléfono).
    #[serde(default)]
    quitar_totp: bool,
    #[serde(default)]
    cerrar_sesiones: bool,
    mi_contrasena: String,
}

pub async fn cambiar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let (nombre, rol_actual) = rol_de(&e, id)?;
    if let Some(r) = &p.rol {
        if !ROLES.contains(&r.as_str()) {
            return Err(error(StatusCode::BAD_REQUEST, "Rol no válido"));
        }
        if rol_actual == "administrador" && r != "administrador" && administradores(&e) <= 1 {
            return Err(error(StatusCode::CONFLICT, "Es el único administrador: nombra antes a otro"));
        }
    }
    if let Some(c) = &p.contrasena {
        if c.chars().count() < MIN_CONTRASENA {
            return Err(error(StatusCode::BAD_REQUEST, &format!("La contraseña debe tener al menos {MIN_CONTRASENA} caracteres")));
        }
        if id == yo.id {
            return Err(error(StatusCode::BAD_REQUEST, "Tu propia contraseña se cambia en Ajustes > Seguridad"));
        }
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let mut hecho = vec![];
    if let Some(r) = &p.rol {
        if *r != rol_actual {
            e.0.datos.c().execute("UPDATE usuarios SET rol=?1 WHERE id=?2", params![r, id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
            hecho.push("rol");
        }
    }
    if let Some(c) = &p.contrasena {
        let hash = crate::api::hashear(c)?;
        e.0.datos.cambiar_hash(id, &hash).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
        hecho.push("contrasena");
    }
    if p.quitar_totp && e.0.datos.totp_quitar(&nombre) {
        hecho.push("totp");
    }
    // Con contraseña nueva o rol cambiado, que vuelva a entrar (sus permisos cambian ya).
    let mut cerradas = 0;
    if p.cerrar_sesiones || p.contrasena.is_some() || hecho.contains(&"rol") {
        if id != yo.id {
            cerradas = e.0.datos.c().execute("DELETE FROM sesiones WHERE usuario_id=?1", [id]).unwrap_or(0);
            crate::intermediario::olvidar_usuario(id);
        }
    }
    // Revisión externa, punto 1: al bajar de rol se quita lo que ya no le corresponde (VPN, carpetas de Crewdeck
    // sincronizadas; un invitado no sincroniza nada).
    let mut retirado = json!({});
    if let Some(r) = p.rol.as_ref().filter(|_| hecho.contains(&"rol")) {
        if rol_actual == "administrador" {
            retirado["vpn"] = json!(crate::vpn::baja_creados_por(&e, &nombre).await);
        }
        if r == "invitado" || rol_actual == "administrador" {
            retirado["sincronizadas"] = json!(crate::sincronizar::baja_de_usuario(&e, id, r != "invitado").await);
        }
        if r == "invitado" {
            retirado["telefonos"] = json!(crate::dispositivos::baja_de_usuario(&e, id).await);
        }
        if retirado.as_object().is_some_and(|o| o.values().any(|v| v.as_array().is_some_and(|a| !a.is_empty()))) {
            crate::bitacora::anotar(&e, "sistema", &format!("{} cambió el rol de {nombre}: se dio de baja lo que ya no le corresponde", yo.usuario), retirado.clone());
        }
    }
    if hecho.contains(&"rol") || hecho.contains(&"contrasena") {
        crate::portero::sincronizar_admins(&e, &yo.usuario, &p.mi_contrasena).await;
    }
    Ok(Json(json!({ "id": id, "cambiado": hecho, "sesiones_cerradas": cerradas, "retirado": retirado })))
}

#[derive(Deserialize)]
pub struct Borrar {
    mi_contrasena: String,
}

pub async fn quitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Borrar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if id == yo.id {
        return Err(error(StatusCode::BAD_REQUEST, "No puedes quitar tu propia cuenta: que lo haga otro administrador"));
    }
    let (nombre, rol) = rol_de(&e, id)?;
    if rol == "administrador" && administradores(&e) <= 1 {
        return Err(error(StatusCode::CONFLICT, "Es el único administrador"));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    // Revisión externa, punto 1: antes de borrar la cuenta, todo lo que le daba acceso (teléfonos, VPN, Syncthing).
    let telefonos = crate::dispositivos::baja_de_usuario(&e, id).await;
    let vpn = crate::vpn::baja_creados_por(&e, &nombre).await;
    let sincronizadas = crate::sincronizar::baja_de_usuario(&e, id, false).await;
    {
        let c = e.0.datos.c();
        let _ = crate::datos::Datos::anotar_ultimo_id(&c, id);
        let _ = c.execute("DELETE FROM sesiones WHERE usuario_id=?1", [id]);
        crate::intermediario::olvidar_usuario(id);
        c.execute("DELETE FROM usuarios WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo quitar"))?;
    }
    crate::notas::al_quitar_usuario(&e, id);
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó la cuenta de {nombre}", yo.usuario), json!({ "telefonos": telefonos, "vpn": vpn, "sincronizadas": sincronizadas }));
    let carpeta = crate::archivos::apartar_personal(&e, id, &nombre);
    if rol == "administrador" {
        crate::portero::sincronizar_admins(&e, &yo.usuario, &p.mi_contrasena).await;
    }
    Ok(Json(json!({ "id": id, "usuario": nombre, "quitado": true, "carpeta_personal_apartada": carpeta })))
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn nombres() {
        assert!(super::nombre_valido("lucas") && super::nombre_valido("maria.g") && super::nombre_valido("tv_sala-2"));
        assert!(!super::nombre_valido("") && !super::nombre_valido("ab") && !super::nombre_valido("a b") && !super::nombre_valido("a/b"));
    }
}
