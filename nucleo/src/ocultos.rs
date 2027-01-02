//! Archivos ocultos en Archivos (2027-01-01, pedido del proyecto): lo que empieza por «.» no se lista ni se abre
//! hasta que un **administrador** vuelve a escribir su contraseña (y su código, si tiene segundo factor).
//!
//! - **Lectura** (lo normal): 10 minutos para ver, abrir y descargar ocultos en cualquier fuente.
//! - **Lectura y escritura**: además de la contraseña, hay que escribir el nombre de la carpeta; solo vale para esa
//!   carpeta y lo que tiene dentro, y también dura 10 minutos.
//! - El permiso va unido a la sesión que lo pidió: si otra sesión de la misma persona usa Archivos, se retira.
//! - **Siempre fuera**, con o sin permiso: `.env*`, `.ssh`, `.gnupg` y parecidos (claves), y los datos de Crewdeck.
//! - Los agentes no usan Archivos (no tienen sesión web), así que nunca ven ocultos por aquí.
//! - Activar, pasar a escritura y quitar quedan en la bitácora.

use crate::api::{error, Estado, R};
use crate::datos::Usuario;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// Cuánto dura el permiso (segundos).
pub(crate) const DURACION: i64 = 600;

/// Carpetas ocultas que nunca se abren desde Archivos: guardan claves.
const CARPETAS_VEDADAS: &[&str] = &[".ssh", ".gnupg", ".password-store", ".aws", ".docker", ".kube", ".azure", ".gcloud"];

struct Permiso {
    /// Huella de la sesión que lo pidió (nunca el token tal cual).
    sesion: String,
    hasta: i64,
    /// Con escritura: la fuente y la carpeta (real) donde se puede cambiar lo oculto.
    escritura: Option<(String, PathBuf, String)>,
}

static PERMISOS: LazyLock<Mutex<HashMap<i64, Permiso>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn huella(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Al entrar a Archivos con una sesión: si el permiso es de otra sesión o ya caducó, se retira.
pub(crate) fn revisar_sesion(e: &Estado, u: &Usuario, h: &HeaderMap) {
    let token = crate::api::token_sesion(e, h).map(|t| huella(&t));
    let mut m = PERMISOS.lock().unwrap_or_else(|x| x.into_inner());
    if let Some(p) = m.get(&u.id) {
        if p.hasta <= crate::datos::ahora() || token.as_deref() != Some(p.sesion.as_str()) || u.rol != "administrador" {
            m.remove(&u.id);
        }
    }
}

/// ¿Puede ver ocultos ahora mismo?
pub(crate) fn lectura(u: &Usuario) -> bool {
    u.rol == "administrador" && PERMISOS.lock().unwrap_or_else(|x| x.into_inner()).get(&u.id).is_some_and(|p| p.hasta > crate::datos::ahora())
}

/// ¿Puede cambiar algo oculto en `p` (ruta real) de la fuente `fuente`?
pub(crate) fn escritura_en(u: &Usuario, fuente: &str, p: &Path) -> bool {
    u.rol == "administrador"
        && PERMISOS.lock().unwrap_or_else(|x| x.into_inner()).get(&u.id).is_some_and(|x| {
            x.hasta > crate::datos::ahora() && x.escritura.as_ref().is_some_and(|(f, d, _)| f == fuente && p.starts_with(d))
        })
}

/// ¿Alguna parte de `p`, contada desde la raíz de la fuente, empieza por «.»?
pub(crate) fn es_oculta(base: &Path, p: &Path) -> bool {
    p.strip_prefix(base).unwrap_or(p).components().any(|c| matches!(c, Component::Normal(x) if x.to_string_lossy().starts_with('.')))
}

/// Un nombre que nunca se enseña, ni con permiso.
pub(crate) fn nombre_vedado(n: &str) -> bool {
    let n = n.to_lowercase();
    n.starts_with(".env") || CARPETAS_VEDADAS.contains(&n.as_str())
}

/// Una ruta que nunca se abre, ni con permiso (alguna de sus partes es un nombre vedado).
pub(crate) fn ruta_vedada(base: &Path, p: &Path) -> bool {
    p.strip_prefix(base).unwrap_or(p).components().any(|c| matches!(c, Component::Normal(x) if nombre_vedado(&x.to_string_lossy())))
}

fn estado_de(u: &Usuario) -> Value {
    let m = PERMISOS.lock().unwrap_or_else(|x| x.into_inner());
    let ahora = crate::datos::ahora();
    match m.get(&u.id).filter(|p| p.hasta > ahora && u.rol == "administrador") {
        Some(p) => json!({
            "activo": true,
            "quedan": p.hasta - ahora,
            "escritura": p.escritura.as_ref().map(|(f, _, r)| json!({ "fuente": f, "ruta": r })),
        }),
        None => json!({ "activo": false, "quedan": 0, "escritura": null }),
    }
}

fn solo_admin(u: &Usuario) -> R<()> {
    if u.rol != "administrador" {
        return Err(error(StatusCode::FORBIDDEN, "Solo los administradores pueden ver archivos ocultos"));
    }
    Ok(())
}

/// GET /api/archivos/ocultos: si hay permiso, cuánto le queda y si lleva escritura.
pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    Ok(Json(estado_de(&u)))
}

#[derive(Deserialize)]
pub struct Pedir {
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    /// «lectura» o «escritura».
    modo: String,
    /// Para escritura: la carpeta donde se permite y su nombre escrito a mano.
    #[serde(default)]
    fuente: String,
    #[serde(default)]
    ruta: String,
    #[serde(default)]
    confirmacion: String,
}

/// El nombre que hay que escribir para dar escritura en una carpeta: el de la carpeta, o el de la fuente en su raíz.
pub(crate) fn nombre_a_confirmar(e: &Estado, fuente: &str, ruta: &str) -> String {
    let r = ruta.trim_matches('/');
    match r.rsplit('/').next().filter(|x| !x.is_empty()) {
        Some(n) => n.to_string(),
        None => crate::archivos::nombres_fuentes(e).get(fuente).cloned().unwrap_or_else(|| fuente.to_string()),
    }
}

/// POST /api/archivos/ocultos: activa el permiso (contraseña otra vez; para escritura, también el nombre de la carpeta).
pub async fn pedir(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Pedir>) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    solo_admin(&u)?;
    let token = crate::api::token_sesion(&e, &h).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Inicia sesión"))?;
    let escritura = match p.modo.as_str() {
        "lectura" => None,
        "escritura" => {
            let (carpeta, texto) = crate::archivos::carpeta_para_ocultos(&e, &u, &p.fuente, &p.ruta)?;
            let esperado = nombre_a_confirmar(&e, &p.fuente, &p.ruta);
            if p.confirmacion.trim() != esperado {
                return Err(error(StatusCode::BAD_REQUEST, &format!("Para confirmar escribe el nombre de la carpeta tal cual: «{esperado}»")));
            }
            Some((p.fuente.clone(), carpeta, texto))
        }
        _ => return Err(error(StatusCode::BAD_REQUEST, "Modo no válido")),
    };
    crate::api::exigir_reautenticacion(&e, dir.ip(), &u, &p.mi_contrasena, &p.codigo)?;
    let texto = match &escritura {
        Some((f, _, r)) => {
            let fuente = crate::archivos::nombres_fuentes(&e).get(f).cloned().unwrap_or_else(|| f.clone());
            format!("{} activó ver y cambiar archivos ocultos en «{fuente}» {r} (10 min)", u.usuario)
        }
        None => format!("{} activó ver archivos ocultos en Archivos (10 min, solo lectura)", u.usuario),
    };
    PERMISOS.lock().unwrap_or_else(|x| x.into_inner()).insert(u.id, Permiso { sesion: huella(&token), hasta: crate::datos::ahora() + DURACION, escritura });
    crate::bitacora::anotar(&e, "seguridad", &texto, Value::Null);
    Ok(Json(estado_de(&u)))
}

/// DELETE /api/archivos/ocultos: vuelve a esconderlos ya.
pub async fn quitar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = crate::archivos::quien_pub(&e, &h)?;
    if PERMISOS.lock().unwrap_or_else(|x| x.into_inner()).remove(&u.id).is_some() {
        crate::bitacora::anotar(&e, "seguridad", &format!("{} volvió a esconder los archivos ocultos", u.usuario), Value::Null);
    }
    Ok(Json(estado_de(&u)))
}

#[cfg(test)]
pub(crate) fn dar_para_prueba(id: i64, token: &str, escritura: Option<(&str, &Path)>) {
    PERMISOS.lock().unwrap().insert(
        id,
        Permiso { sesion: huella(token), hasta: crate::datos::ahora() + DURACION, escritura: escritura.map(|(f, d)| (f.to_string(), d.to_path_buf(), "/".into())) },
    );
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn u(id: i64, rol: &str) -> Usuario {
        Usuario { id, usuario: "x".into(), rol: rol.into(), tema: String::new(), menu_plegado: false, totp_activo: false }
    }

    #[test]
    fn rutas_ocultas_y_vedadas() {
        let b = Path::new("/mnt/crewdeck/datos");
        assert!(!es_oculta(b, Path::new("/mnt/crewdeck/datos/fotos/a.jpg")));
        assert!(es_oculta(b, Path::new("/mnt/crewdeck/datos/.config/x")));
        assert!(es_oculta(b, Path::new("/mnt/crewdeck/datos/p/.gitignore")));
        // La raíz de la fuente puede estar bajo una carpeta con punto: solo cuenta lo de dentro.
        assert!(!es_oculta(Path::new("/home/a/.local/x"), Path::new("/home/a/.local/x/y")));
        assert!(ruta_vedada(b, Path::new("/mnt/crewdeck/datos/u/.ssh/id_ed25519")));
        assert!(ruta_vedada(b, Path::new("/mnt/crewdeck/datos/app/.env.local")));
        assert!(ruta_vedada(b, Path::new("/mnt/crewdeck/datos/app/.ENV")));
        // Todo lo que empiece por «.env» cuenta (mejor de más que de menos).
        assert!(ruta_vedada(b, Path::new("/mnt/crewdeck/datos/app/.envoltorio")));
        assert!(!ruta_vedada(b, Path::new("/mnt/crewdeck/datos/app/.config")));
        assert!(nombre_vedado(".gnupg") && !nombre_vedado(".bashrc"));
    }

    #[test]
    fn permisos_por_rol_y_carpeta() {
        let a = u(9101, "administrador");
        let m = u(9102, "miembro");
        assert!(!lectura(&a));
        dar_para_prueba(9101, "t", None);
        dar_para_prueba(9102, "t", None);
        assert!(lectura(&a));
        assert!(!lectura(&m), "un miembro nunca ve ocultos");
        assert!(!escritura_en(&a, "disco:d", Path::new("/mnt/crewdeck/d/.x")));
        dar_para_prueba(9101, "t", Some(("disco:d", Path::new("/mnt/crewdeck/d/proy"))));
        assert!(escritura_en(&a, "disco:d", Path::new("/mnt/crewdeck/d/proy/.git/config")));
        assert!(!escritura_en(&a, "disco:d", Path::new("/mnt/crewdeck/d/otra/.x")));
        assert!(!escritura_en(&a, "disco:e", Path::new("/mnt/crewdeck/d/proy/.x")));
        PERMISOS.lock().unwrap().remove(&9101);
        PERMISOS.lock().unwrap().remove(&9102);
    }
}
