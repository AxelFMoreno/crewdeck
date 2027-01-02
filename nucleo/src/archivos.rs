//! Explorador de archivos (DISENO §5.24), primera parte: navegar, ver, descargar, subir, crear carpetas, renombrar,
//! mover dentro de una fuente y mandar a la papelera. Administradores: discos y carpetas; cada usuario (no invitado), su carpeta personal.
//!
//! **Fuentes**: los discos montados por Crewdeck (`/mnt/crewdeck/*`) y las carpetas dadas de alta en Crewdeck.
//! Toda ruta llega como «fuente + ruta relativa» y se comprueba que, ya resuelta (enlaces incluidos), sigue dentro
//! de la fuente. Lo que el servicio no puede escribir (por permisos o por ProtectSystem) sale como solo lectura.

use crate::api::{error, Estado, R};
use crate::datos::Usuario;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

const PAPELERA: &str = ".papelera-crewdeck";
const MAX_LISTA: usize = 5000;

/// Archivos que los agentes nunca abren (AGENTES.md): en el explorador se marcan, y la vista previa no los muestra.
pub(crate) fn sensible(nombre: &str) -> bool {
    let n = nombre.to_lowercase();
    n.starts_with(".env")
        || [".db", ".sqlite", ".sqlite3", ".key", ".pem", ".p12", ".pfx"].iter().any(|x| n.ends_with(x))
        || n.contains(".sqlite")
        || ["id_rsa", "id_ed25519", "id_ecdsa", "admin_config.json", "iptv-data.json"].contains(&n.as_str())
}

extern "C" {
    fn access(ruta: *const std::ffi::c_char, modo: i32) -> i32;
}
fn escribible(p: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return false };
    unsafe { access(c.as_ptr(), 2) == 0 }
}

/// Las fuentes: (id, nombre, raíz, tipo).
fn fuentes(e: &Estado) -> Vec<(String, String, PathBuf, &'static str)> {
    let mut v = vec![];
    let base = format!("{}/", crate::ayudante::BASE_MONTAJES);
    // (punto, es de red): las carpetas de otros equipos (SMB/NFS) van en su propio grupo «Carpetas de red».
    let mut puntos: Vec<(String, bool)> = std::fs::read_to_string("/proc/mounts")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut c = l.split_whitespace();
            let p = c.nth(1)?.replace("\\040", " ");
            Some((p, matches!(c.next(), Some("cifs" | "smb3" | "nfs" | "nfs4"))))
        })
        .filter(|(x, _)| x.starts_with(&base) && !x[base.len()..].contains('/'))
        .collect();
    puntos.sort();
    puntos.dedup_by(|a, b| a.0 == b.0);
    for (p, red) in puntos {
        let n = p[base.len()..].to_string();
        v.push((format!("disco:{n}"), n, PathBuf::from(&p), if red { "red" } else { "disco" }));
    }
    if let Ok(mut q) = e.0.datos.c().prepare("SELECT id,nombre,ruta FROM carpetas ORDER BY nombre") {
        let filas: Vec<(i64, String, String)> = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        for (id, n, r) in filas {
            v.push((format!("carpeta:{id}"), n, PathBuf::from(r), "carpeta"));
        }
    }
    // Nubes montadas (encargo 53).
    for n in crate::nubes::nubes(e).into_iter().filter(|n| crate::nubes::montada(n.id)) {
        v.push((format!("nube:{}", n.id), n.nombre, PathBuf::from(crate::nubes::punto(n.id)), "nube"));
    }
    // Otros discos montados fuera de Crewdeck (fstab, a mano) y la raíz del sistema: solo lectura (ver `solo_mirar`).
    for p in otros_montajes(e) {
        let n = Path::new(&p).file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_else(|| p.clone());
        v.push((format!("montaje:{p}"), n, PathBuf::from(&p), "montaje"));
    }
    v.push(("sistema".to_string(), "Sistema (/)".to_string(), PathBuf::from("/"), "sistema"));
    v
}

/// Sistemas de archivos de disco o de red que se muestran como «Otros discos».
const TIPOS_MONTAJE: &[&str] = &["ext4", "ext3", "ext2", "xfs", "btrfs", "f2fs", "zfs", "ntfs3", "ntfs", "fuseblk", "vfat", "exfat", "cifs", "smb3", "nfs", "nfs4", "autofs"];

/// Puntos de montaje de discos que no montó Crewdeck (p. ej. por fstab): ni la raíz, ni /boot, ni los de Crewdeck,
/// ni carpetas del sistema o de Docker.
fn otros_montajes(e: &Estado) -> Vec<String> {
    let base = format!("{}/", crate::ayudante::BASE_MONTAJES);
    let mut v: Vec<String> = std::fs::read_to_string("/proc/mounts")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split_whitespace().collect();
            (c.len() > 2 && TIPOS_MONTAJE.contains(&c[2])).then(|| c[1].replace("\\040", " "))
        })
        .filter(|p| p != "/" && !p.starts_with(&base) && p.as_str() != crate::ayudante::BASE_MONTAJES && !vedada(e, Path::new(p)))
        .filter(|p| !["/boot", "/snap", "/var/lib/docker", "/var/snap", "/tmp", "/home", "/var", "/usr", "/opt", "/srv/crewdeck"].iter().any(|x| p == x || p.starts_with(&format!("{x}/"))))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Fuentes de «solo mirar»: otros discos y la raíz. Se ven y se descargan, pero no se cambia nada desde aquí
/// (el servicio tampoco podría: ProtectSystem=strict), y otros módulos (SMB, NFS, copias, respaldos) no las usan.
fn solo_mirar(fuente: &str) -> bool {
    fuente == "sistema" || fuente.starts_with("montaje:")
}

fn no_cambiar(fuente: &str) -> R<()> {
    if solo_mirar(fuente) {
        return Err(error(StatusCode::FORBIDDEN, "Esta fuente es solo para mirar: para cambiar archivos, monta el disco desde Discos"));
    }
    Ok(())
}

/// Lo que nunca se abre desde «Sistema» ni «Otros discos»: los datos y la configuración de Crewdeck (bóveda, base de
/// datos, código del portero), los discos de Crewdeck (tienen su propia fuente) y los sistemas de archivos del núcleo.
fn vedada(e: &Estado, p: &Path) -> bool {
    vedadas(e).iter().any(|x| p.starts_with(x))
}

fn vedadas(e: &Estado) -> Vec<PathBuf> {
    let datos = std::fs::canonicalize(&e.0.config.datos).unwrap_or_else(|_| e.0.config.datos.clone());
    let mut v: Vec<PathBuf> = ["/proc", "/sys", "/dev", "/run", "/etc/crewdeck", "/var/lib/crewdeck", "/root", "/etc/shadow", "/etc/gshadow", "/etc/sudoers", "/etc/sudoers.d", "/etc/ssh", crate::ayudante::BASE_MONTAJES].iter().map(PathBuf::from).collect();
    v.push(datos);
    v
}

/// Auditoría 2027-01-01: una carpeta que **contiene** algo vedado (p. ej. `/var/lib` o `/`) tampoco se copia entera
/// desde «Sistema» u «Otros discos»: la copia recursiva la haría el núcleo, que sí puede leer su base de datos y la
/// bóveda (también con el modo blindado).
fn contiene_vedada(e: &Estado, p: &Path) -> bool {
    vedadas(e).iter().any(|x| x.starts_with(p))
}

/// Carpeta personal de un usuario (DISENO §5.15): privada, solo la ve su dueño (también entre administradores).
pub(crate) fn dir_personal(e: &Estado, u: &Usuario) -> PathBuf {
    let d = e.0.config.datos.join("personal").join(u.id.to_string());
    if !d.is_dir() {
        let _ = std::fs::create_dir_all(&d);
        let _ = std::fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    }
    d
}

/// Aparta la carpeta personal de un id (al quitar un usuario, o si sobró una al crear otro con ese id: los ids se reutilizan).
/// No borra nada: queda en `personal/.borrados/<id>-<nombre>-<fecha>` para que un administrador la recupere.
pub(crate) fn apartar_personal(e: &Estado, id: i64, nombre: &str) -> Option<String> {
    let base = e.0.config.datos.join("personal");
    let d = base.join(id.to_string());
    if !d.exists() {
        return None;
    }
    let destino = base.join(".borrados").join(format!("{id}-{nombre}-{}", crate::docker::marca_tiempo()));
    let _ = std::fs::create_dir_all(destino.parent()?);
    let _ = std::fs::set_permissions(base.join(".borrados"), std::os::unix::fs::PermissionsExt::from_mode(0o700));
    std::fs::rename(&d, &destino).ok()?;
    Some(destino.to_string_lossy().to_string())
}

/// Raíz de una fuente para quien pide (`None` = el propio núcleo, p. ej. SMB: sin carpeta personal).
/// Los miembros solo tienen su carpeta personal; discos y carpetas son de administradores.
fn raiz(e: &Estado, u: Option<&Usuario>, fuente: &str) -> R<PathBuf> {
    let r = if fuente == "personal" {
        let u = u.ok_or_else(|| error(StatusCode::BAD_REQUEST, "La carpeta personal no se puede usar aquí"))?;
        dir_personal(e, u)
    } else {
        if u.is_some_and(|u| u.rol != "administrador") {
            return Err(error(StatusCode::FORBIDDEN, "Solo tienes acceso a tu carpeta personal"));
        }
        if u.is_none() && solo_mirar(fuente) {
            return Err(error(StatusCode::FORBIDDEN, "Esa fuente es solo para mirar desde Archivos"));
        }
        fuentes(e).into_iter().find(|f| f.0 == fuente).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa fuente no existe o no está montada"))?.2
    };
    std::fs::canonicalize(&r).map_err(|_| error(StatusCode::NOT_FOUND, "No se puede abrir esa fuente"))
}

/// Quién usa el explorador: administradores y miembros (estos, solo su carpeta personal). Invitados, no.
fn quien(e: &Estado, h: &HeaderMap) -> R<Usuario> {
    let u = crate::api::usuario_actual(e, h)?;
    if u.rol == "invitado" {
        return Err(error(StatusCode::FORBIDDEN, "Los invitados no usan el explorador de archivos"));
    }
    crate::ocultos::revisar_sesion(e, &u, h);
    Ok(u)
}

/// Ruta relativa limpia: sin `..`, sin raíz, sin componentes raros.
fn relativa(r: &str) -> R<PathBuf> {
    let mut p = PathBuf::new();
    for c in Path::new(r.trim_start_matches('/')).components() {
        match c {
            Component::Normal(x) => p.push(x),
            Component::CurDir => {}
            _ => return Err(error(StatusCode::BAD_REQUEST, "Ruta no válida")),
        }
    }
    Ok(p)
}

/// Resuelve fuente + ruta a una ruta real que **existe** y está dentro de la fuente (los enlaces no pueden escapar).
fn resolver(e: &Estado, u: Option<&Usuario>, fuente: &str, ruta: &str) -> R<(PathBuf, PathBuf)> {
    let base = raiz(e, u, fuente)?;
    let p = std::fs::canonicalize(base.join(relativa(ruta)?)).map_err(|_| error(StatusCode::NOT_FOUND, "No existe"))?;
    if !p.starts_with(&base) {
        return Err(error(StatusCode::FORBIDDEN, "Esa ruta sale de la fuente"));
    }
    if solo_mirar(fuente) && vedada(e, &p) {
        return Err(error(StatusCode::FORBIDDEN, "Esa carpeta no se abre desde aquí (datos de Crewdeck o del sistema)"));
    }
    if let Some(u) = u {
        ver_oculto(e, u, &base, &p)?;
    }
    Ok((base, p))
}

/// Lo oculto (algo de la ruta empieza por «.») solo con el permiso de `ocultos`; lo vedado (claves), nunca.
/// Los datos de Crewdeck tampoco, aunque estén dentro de un disco o una carpeta.
fn ver_oculto(e: &Estado, u: &Usuario, base: &Path, p: &Path) -> R<()> {
    if !crate::ocultos::es_oculta(base, p) {
        return Ok(());
    }
    if crate::ocultos::ruta_vedada(base, p) || vedadas(e).iter().any(|x| p.starts_with(x)) {
        return Err(error(StatusCode::FORBIDDEN, "Esto no se abre desde Archivos: puede guardar claves"));
    }
    if !crate::ocultos::lectura(u) {
        return Err(error(StatusCode::FORBIDDEN, "Es un archivo oculto: actívalos en Ordenar → Mostrar ocultos"));
    }
    Ok(())
}

/// Para cambiar algo (crear, subir, renombrar, mover, borrar): si es oculto, hace falta el permiso de escritura
/// de `ocultos` para esa carpeta.
fn cambiar_oculto(u: &Usuario, fuente: &str, base: &Path, p: &Path) -> R<()> {
    if crate::ocultos::es_oculta(base, p) && !crate::ocultos::escritura_en(u, fuente, p) {
        return Err(error(StatusCode::FORBIDDEN, "Para cambiar archivos ocultos activa «ver y cambiar» en esta carpeta (Ordenar → Mostrar ocultos)"));
    }
    Ok(())
}

/// Como `nuevo_en`, para cambiar lo que hay (o habrá) en esa ruta: comprueba también los ocultos.
fn nuevo_para_cambiar(e: &Estado, u: &Usuario, fuente: &str, carpeta: &str, nombre: &str) -> R<(PathBuf, PathBuf)> {
    let (base, p) = nuevo_en(e, Some(u), fuente, carpeta, nombre)?;
    cambiar_oculto(u, fuente, &base, &p)?;
    Ok((base, p))
}

/// La carpeta en la que se pide «ver y cambiar ocultos»: existe, se puede escribir y no es de solo mirar.
/// Devuelve la ruta real y la ruta tal como se ve en Archivos.
pub(crate) fn carpeta_para_ocultos(e: &Estado, u: &Usuario, fuente: &str, ruta: &str) -> R<(PathBuf, String)> {
    no_cambiar(fuente)?;
    let (base, dir) = resolver(e, Some(u), fuente, ruta)?;
    if !dir.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "No es una carpeta"));
    }
    if !escribible(&dir) {
        return Err(error(StatusCode::FORBIDDEN, "Crewdeck no puede escribir en esa carpeta"));
    }
    Ok((dir.clone(), rel(&base, &dir)))
}

/// Para el índice de búsqueda: la carpeta de datos de Crewdeck (se salta si está dentro de un disco o una carpeta).
pub(crate) fn dir_datos_real(e: &Estado) -> PathBuf {
    std::fs::canonicalize(&e.0.config.datos).unwrap_or_else(|_| e.0.config.datos.clone())
}

/// Para el índice de búsqueda: discos de Crewdeck y carpetas añadidas que existen (ni nubes, ni «otros discos», ni el sistema).
pub(crate) fn fuentes_compartidas(e: &Estado) -> Vec<(String, String, PathBuf)> {
    fuentes(e)
        .into_iter()
        .filter(|f| f.3 == "disco" || f.3 == "red" || f.3 == "carpeta")
        .filter_map(|f| std::fs::canonicalize(&f.2).ok().filter(|p| p.is_dir()).map(|p| (f.0, f.1, p)))
        .collect()
}

/// Para el índice de búsqueda: (id de usuario, carpeta personal) de las que existen.
pub(crate) fn carpetas_personales(e: &Estado) -> Vec<(i64, PathBuf)> {
    let base = e.0.config.datos.join("personal");
    let mut v: Vec<(i64, PathBuf)> = std::fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|x| x.file_name().to_str()?.parse::<i64>().ok().map(|id| (id, x.path())))
        .filter(|(_, p)| p.symlink_metadata().map(|m| m.is_dir()).unwrap_or(false))
        .collect();
    v.sort();
    v
}

/// Nombre visible de cada fuente (para las etiquetas).
pub(crate) fn nombres_fuentes(e: &Estado) -> std::collections::HashMap<String, String> {
    fuentes(e).into_iter().map(|f| (f.0, f.1)).collect()
}

/// Para otros módulos (miniaturas): la ruta real de un archivo que quien pide puede leer (mismas reglas que descargar).
pub(crate) fn ruta_para_leer(e: &Estado, h: &HeaderMap, fuente: &str, ruta: &str) -> R<PathBuf> {
    let u = quien(e, h)?;
    let (_, p) = resolver(e, Some(&u), fuente, ruta)?;
    if !p.is_file() {
        return Err(error(StatusCode::BAD_REQUEST, "No es un archivo"));
    }
    Ok(p)
}

/// Para otros módulos (estante): quién usa el explorador.
pub(crate) fn quien_pub(e: &Estado, h: &HeaderMap) -> R<Usuario> {
    quien(e, h)
}

/// Carpeta de destino donde quien pide puede escribir: (raíz de la fuente, carpeta real).
pub(crate) fn carpeta_para_escribir(e: &Estado, u: &Usuario, fuente: &str, ruta: &str) -> R<(PathBuf, PathBuf)> {
    no_cambiar(fuente)?;
    let (base, dir) = resolver(e, Some(u), fuente, ruta)?;
    if !dir.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "El destino no es una carpeta"));
    }
    if !escribible(&dir) {
        return Err(error(StatusCode::FORBIDDEN, "Crewdeck no puede escribir en esa carpeta"));
    }
    cambiar_oculto(u, fuente, &base, &dir)?;
    Ok((base, dir))
}

/// Algo que copiar (o mover) desde una fuente: existe, es de quien pide y no es la raíz de la fuente. Se devuelve la
/// ruta sin resolver el último enlace (un enlace se copia como enlace), con la carpeta que lo contiene ya resuelta.
pub(crate) fn origen_para_copiar(e: &Estado, u: &Usuario, fuente: &str, ruta: &str, mover: bool) -> R<PathBuf> {
    if mover {
        no_cambiar(fuente)?;
    }
    let r = relativa(ruta)?;
    let nombre = r.file_name().map(|x| x.to_string_lossy().to_string()).ok_or_else(|| error(StatusCode::BAD_REQUEST, "No se puede copiar una fuente entera"))?;
    let padre = r.parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let (base, p) = nuevo_en(e, Some(u), fuente, &padre, &nombre)?;
    if mover {
        cambiar_oculto(u, fuente, &base, &p)?;
    }
    if p.symlink_metadata().is_err() {
        return Err(error(StatusCode::NOT_FOUND, &format!("«{nombre}» ya no existe")));
    }
    if solo_mirar(fuente) && (vedada(e, &p) || contiene_vedada(e, &p)) {
        return Err(error(StatusCode::FORBIDDEN, "Eso no se copia desde aquí (datos de Crewdeck o del sistema)"));
    }
    Ok(p)
}

/// Un archivo para la vista previa (p. ej. ver un comprimido por dentro): quien pide debe poder verlo, y nunca uno sensible.
pub(crate) fn ruta_para_ver(e: &Estado, h: &HeaderMap, fuente: &str, ruta: &str) -> R<PathBuf> {
    let u = quien(e, h)?;
    let (_, p) = resolver(e, Some(&u), fuente, ruta)?;
    if !p.is_file() {
        return Err(error(StatusCode::BAD_REQUEST, "No es un archivo"));
    }
    if p.file_name().is_some_and(|n| sensible(&n.to_string_lossy())) {
        return Err(error(StatusCode::FORBIDDEN, "Este archivo puede tener claves: no se muestra en la vista previa"));
    }
    Ok(p)
}

/// Ruta real de fuente + ruta (para otros módulos, p. ej. carpetas compartidas por SMB).
pub(crate) fn ruta_real(e: &Estado, fuente: &str, ruta: &str) -> R<PathBuf> {
    resolver(e, None, fuente, ruta).map(|(_, p)| p)
}

/// Para crear algo nuevo: la carpeta padre debe existir y estar dentro; el nombre, ser un nombre simple.
fn nuevo_en(e: &Estado, u: Option<&Usuario>, fuente: &str, carpeta: &str, nombre: &str) -> R<(PathBuf, PathBuf)> {
    if !nombre_valido(nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido (sin / ni caracteres de control; hasta 255 bytes)"));
    }
    let (base, dir) = resolver(e, u, fuente, carpeta)?;
    if !dir.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "El destino no es una carpeta"));
    }
    let p = dir.join(nombre);
    if let Some(u) = u {
        ver_oculto(e, u, &base, &p)?;
    }
    Ok((base, p))
}

fn nombre_valido(n: &str) -> bool {
    !n.is_empty() && n.len() <= 255 && n != "." && n != ".." && n != PAPELERA && !n.chars().any(|c| c == '/' || c.is_control())
}

fn rel(base: &Path, p: &Path) -> String {
    format!("/{}", p.strip_prefix(base).unwrap_or(p).to_string_lossy())
}

fn segundos(t: std::io::Result<std::time::SystemTime>) -> Option<u64> {
    t.ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
}

pub async fn lista_fuentes(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    let mut todas = vec![("personal".to_string(), "Mi carpeta".to_string(), dir_personal(&e, &u), "personal")];
    if u.rol == "administrador" {
        todas.extend(fuentes(&e));
    }
    let v: Vec<Value> = todas
        .into_iter()
        .map(|(id, nombre, r, tipo)| {
            let existe = r.is_dir();
            let (total, libre) = espacio(&r);
            json!({ "id": id, "nombre": nombre, "tipo": tipo, "ruta": r, "existe": existe, "escritura": existe && !solo_mirar(&id) && escribible(&r), "total": total, "libre": libre })
        })
        .collect();
    Ok(Json(json!({ "fuentes": v })))
}

#[repr(C)]
struct Statvfs {
    bsize: u64,
    frsize: u64,
    blocks: u64,
    bfree: u64,
    bavail: u64,
    files: u64,
    ffree: u64,
    favail: u64,
    fsid: u64,
    flag: u64,
    namemax: u64,
    _relleno: [i32; 6],
}
extern "C" {
    fn statvfs(ruta: *const std::ffi::c_char, buf: *mut Statvfs) -> i32;
}
pub(crate) fn espacio(p: &Path) -> (Option<u64>, Option<u64>) {
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()) else { return (None, None) };
    let mut s: Statvfs = unsafe { std::mem::zeroed() };
    if unsafe { statvfs(c.as_ptr(), &mut s) } != 0 {
        return (None, None);
    }
    (Some(s.blocks * s.frsize), Some(s.bavail * s.frsize))
}

/// Lo que se deja libre siempre en un disco al recibir archivos: ajuste `margen_libre_gb` (por defecto 2 GB). Así nadie
/// llena el disco de datos de Crewdeck (base de datos, secretos, turnos de los agentes) subiendo archivos.
pub(crate) fn margen_libre(e: &Estado) -> u64 {
    e.0.datos.ajuste("margen_libre_gb").and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(2).min(1 << 20) << 30
}

/// Bytes que caben en el disco de `dir` dejando el margen (None si no se puede medir).
pub(crate) fn cabe_en(e: &Estado, dir: &Path) -> Option<u64> {
    espacio(dir).1.map(|l| l.saturating_sub(margen_libre(e)))
}

/// Cuota de la carpeta personal de quien no es administrador: ajuste `cuota_personal_gb` (sin ajuste o 0, sin cuota).
pub(crate) fn cuota_personal(e: &Estado) -> Option<u64> {
    e.0.datos.ajuste("cuota_personal_gb").and_then(|s| s.trim().parse::<u64>().ok()).filter(|g| *g > 0).map(|g| g.min(1 << 20) << 30)
}

/// Lo que ocupa una carpeta (sin seguir enlaces).
pub(crate) fn tamano_carpeta(p: &Path) -> u64 {
    let mut total = 0u64;
    let mut pila = vec![p.to_path_buf()];
    while let Some(d) = pila.pop() {
        for x in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(m) = x.path().symlink_metadata() else { continue };
            if m.is_dir() {
                pila.push(x.path());
            } else {
                total = total.saturating_add(m.len());
            }
        }
    }
    total
}

/// Un turno por persona para las subidas con cuota.
fn turno_cuota(id: i64) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    static TURNOS: std::sync::Mutex<Option<std::collections::HashMap<i64, std::sync::Arc<tokio::sync::Mutex<()>>>>> = std::sync::Mutex::new(None);
    TURNOS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).entry(id).or_default().clone()
}

/// Lo que se puede escribir todavía: espacio libre menos el margen y, en la carpeta personal de quien no es
/// administrador, lo que le queda de cuota.
pub(crate) async fn limite_subida(e: &Estado, u: &Usuario, personal: Option<&Path>, dir: &Path) -> u64 {
    let mut limite = cabe_en(e, dir).unwrap_or(u64::MAX);
    if let (Some(base), Some(c), false) = (personal, cuota_personal(e), u.rol == "administrador") {
        let base = base.to_path_buf();
        let usado = tokio::task::spawn_blocking(move || tamano_carpeta(&base)).await.unwrap_or(0);
        limite = limite.min(c.saturating_sub(usado));
    }
    limite
}

#[derive(Deserialize)]
pub struct Donde {
    fuente: String,
    #[serde(default)]
    ruta: String,
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Donde>) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    let (base, dir) = resolver(&e, Some(&u), &q.fuente, &q.ruta)?;
    if !dir.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "No es una carpeta"));
    }
    let leer = std::fs::read_dir(&dir).map_err(|_| error(StatusCode::FORBIDDEN, "Crewdeck no tiene permiso para leer esta carpeta"))?;
    let ver_ocultos = crate::ocultos::lectura(&u);
    let mut sin_ver = 0usize;
    let mut v = vec![];
    let mut cortada = false;
    for x in leer.flatten() {
        if v.len() >= MAX_LISTA {
            cortada = true;
            break;
        }
        let nombre = x.file_name().to_string_lossy().to_string();
        if nombre == PAPELERA && dir == base {
            continue;
        }
        // Ocultos: sin permiso no se listan (solo se cuentan); las claves (.env, .ssh…) nunca.
        if nombre.starts_with('.') {
            if crate::ocultos::nombre_vedado(&nombre) {
                continue;
            }
            if !ver_ocultos {
                sin_ver += 1;
                continue;
            }
        }
        let Ok(m) = x.path().symlink_metadata() else { continue };
        let enlace = m.file_type().is_symlink();
        // Del enlace se muestra a dónde apunta solo si sigue dentro de la fuente.
        let destino = if enlace { std::fs::canonicalize(x.path()).ok().filter(|d| d.starts_with(&base)) } else { None };
        let md = if enlace { destino.as_ref().and_then(|d| d.metadata().ok()) } else { Some(m.clone()) };
        let tipo = match &md {
            Some(m) if m.is_dir() => "carpeta",
            Some(m) if m.is_file() => "archivo",
            Some(_) => "otro",
            None if enlace && std::fs::canonicalize(x.path()).is_ok() => "enlace_fuera",
            None => "enlace_roto",
        };
        v.push(json!({
            "nombre": nombre,
            "tipo": tipo,
            "enlace": enlace,
            "tam": md.as_ref().filter(|m| m.is_file()).map(|m| m.len()),
            "modificado": md.as_ref().and_then(|m| segundos(m.modified())),
            "mime": if tipo == "archivo" { Some(mime_guess::from_path(&nombre).first_or_octet_stream().to_string()) } else { None },
            "oculto": nombre.starts_with('.'),
            "sensible": tipo == "archivo" && sensible(&nombre),
        }));
    }
    v.sort_by(|a, b| (a["tipo"] != "carpeta").cmp(&(b["tipo"] != "carpeta")).then_with(|| a["nombre"].as_str().unwrap_or("").to_lowercase().cmp(&b["nombre"].as_str().unwrap_or("").to_lowercase())));
    Ok(Json(json!({ "fuente": q.fuente, "ruta": rel(&base, &dir), "escritura": !solo_mirar(&q.fuente) && escribible(&dir), "elementos": v, "cortada": cortada, "ocultos_sin_ver": sin_ver, "ver_ocultos": ver_ocultos })))
}

#[derive(Deserialize)]
pub struct Descargar {
    fuente: String,
    ruta: String,
    /// `1` = para la vista previa (solo tipos seguros; nunca archivos sensibles).
    #[serde(default)]
    ver: Option<u8>,
}

pub async fn descargar(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Descargar>) -> Result<Response, crate::api::Error> {
    let u = quien(&e, &h)?;
    let (_, p) = resolver(&e, Some(&u), &q.fuente, &q.ruta)?;
    if !p.is_file() {
        return Err(error(StatusCode::BAD_REQUEST, "No es un archivo"));
    }
    let nombre = p.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let f = tokio::fs::File::open(&p).await.map_err(|_| error(StatusCode::FORBIDDEN, "Crewdeck no tiene permiso para leer este archivo"))?;
    let tam = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let mime = mime_guess::from_path(&nombre).first_or_octet_stream();
    let ver = q.ver == Some(1);
    if ver && sensible(&nombre) {
        return Err(error(StatusCode::FORBIDDEN, "Este archivo puede tener claves: no se muestra en la vista previa (descárgalo si lo necesitas)"));
    }
    // En la vista previa solo se sirven en línea imágenes (no SVG), video, audio, PDF y texto (como texto plano).
    let tipo = mime.essence_str().to_string();
    let en_linea = ver && ((tipo.starts_with("image/") && !tipo.contains("svg")) || tipo.starts_with("video/") || tipo.starts_with("audio/") || tipo == "application/pdf" || tipo.starts_with("text/") || tipo == "application/json");
    let ctype = if en_linea && (tipo.starts_with("text/") || tipo == "application/json") { "text/plain; charset=utf-8".to_string() } else if en_linea { tipo.clone() } else { "application/octet-stream".into() };
    let codificado: String = nombre.bytes().map(|b| if b.is_ascii_alphanumeric() || b".-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let disp = format!("{}; filename*=UTF-8''{codificado}", if en_linea { "inline" } else { "attachment" });
    let cuerpo = Body::from_stream(tokio_util::io::ReaderStream::new(f));
    Ok((
        [
            (header::CONTENT_TYPE, ctype),
            (header::CONTENT_DISPOSITION, disp),
            (header::CONTENT_LENGTH, tam.to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'; img-src 'self'; media-src 'self'".into()),
        ],
        cuerpo,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct Subir {
    fuente: String,
    #[serde(default)]
    ruta: String,
    nombre: String,
    #[serde(default)]
    reemplazar: Option<u8>,
}

/// Sube un archivo (cuerpo en bruto, sin límite de tamaño). Se escribe aparte y se mueve al terminar.
pub async fn subir(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Subir>, cuerpo: Body) -> R<(StatusCode, Json<Value>)> {
    use tokio::io::AsyncWriteExt;
    use tokio_stream::StreamExt;
    let u = quien(&e, &h)?;
    no_cambiar(&q.fuente)?;
    let (base, destino) = nuevo_para_cambiar(&e, &u, &q.fuente, &q.ruta, &q.nombre)?;
    let dir = destino.parent().unwrap_or(&base).to_path_buf();
    // Con cuota, las subidas de una misma persona van de una en una: si no, varias a la vez pasarían la cuota cada una
    // con lo que quedaba al empezar (segunda auditoría).
    let _turno = if q.fuente == "personal" && cuota_personal(&e).is_some() && u.rol != "administrador" { Some(turno_cuota(u.id).lock_owned().await) } else { None };
    let limite = limite_subida(&e, &u, (q.fuente == "personal").then_some(base.as_path()), &dir).await;
    let largo = h.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok()).unwrap_or(0);
    let sin_sitio = || error(StatusCode::INSUFFICIENT_STORAGE, "No hay sitio: se deja siempre un margen libre en el disco (o se pasó la cuota de tu carpeta)");
    if largo > limite {
        return Err(sin_sitio());
    }
    if destino.symlink_metadata().is_ok() && q.reemplazar != Some(1) {
        return Err(error(StatusCode::CONFLICT, "Ya existe un archivo con ese nombre"));
    }
    if destino.is_dir() {
        return Err(error(StatusCode::CONFLICT, "Ya existe una carpeta con ese nombre"));
    }
    let mut b = [0u8; 8];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut b);
    let tmp = dir.join(format!(".subiendo-{}", hex::encode(b)));
    let mut f = tokio::fs::File::create(&tmp).await.map_err(|_| error(StatusCode::FORBIDDEN, "No se puede escribir en esta carpeta"))?;
    let mut s = cuerpo.into_data_stream();
    let mut n: u64 = 0;
    while let Some(trozo) = s.next().await {
        let ok = match trozo {
            Ok(t) => {
                n += t.len() as u64;
                n <= limite && f.write_all(&t).await.is_ok()
            }
            Err(_) => false,
        };
        if !ok {
            drop(f);
            let _ = tokio::fs::remove_file(&tmp).await;
            if n > limite {
                return Err(sin_sitio());
            }
            return Err(error(StatusCode::BAD_REQUEST, "La subida se cortó o no hay espacio"));
        }
    }
    let _ = f.flush().await;
    drop(f);
    tokio::fs::rename(&tmp, &destino).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    Ok((StatusCode::CREATED, Json(json!({ "ruta": rel(&base, &destino), "tam": n }))))
}

#[derive(Deserialize)]
pub struct NuevaCarpeta {
    fuente: String,
    #[serde(default)]
    ruta: String,
    nombre: String,
}

pub async fn crear_carpeta(State(e): State<Estado>, h: HeaderMap, Json(p): Json<NuevaCarpeta>) -> R<(StatusCode, Json<Value>)> {
    let u = quien(&e, &h)?;
    no_cambiar(&p.fuente)?;
    let (base, d) = nuevo_para_cambiar(&e, &u, &p.fuente, &p.ruta, p.nombre.trim())?;
    std::fs::create_dir(&d).map_err(|x| if x.kind() == std::io::ErrorKind::AlreadyExists { error(StatusCode::CONFLICT, "Ya existe") } else { error(StatusCode::FORBIDDEN, "No se puede crear aquí") })?;
    Ok((StatusCode::CREATED, Json(json!({ "ruta": rel(&base, &d) }))))
}

#[derive(Deserialize)]
pub struct Renombrar {
    fuente: String,
    ruta: String,
    nuevo: String,
}

pub async fn renombrar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Renombrar>) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    no_cambiar(&p.fuente)?;
    let base = raiz(&e, Some(&u), &p.fuente)?;
    let r = relativa(&p.ruta)?;
    let padre = r.parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
    let viejo = r.file_name().map(|x| x.to_string_lossy().to_string()).ok_or_else(|| error(StatusCode::BAD_REQUEST, "No se puede renombrar la fuente"))?;
    let (_, origen) = nuevo_para_cambiar(&e, &u, &p.fuente, &padre, &viejo)?;
    let (_, destino) = nuevo_para_cambiar(&e, &u, &p.fuente, &padre, p.nuevo.trim())?;
    if origen.symlink_metadata().is_err() {
        return Err(error(StatusCode::NOT_FOUND, "No existe"));
    }
    if destino.symlink_metadata().is_ok() {
        return Err(error(StatusCode::CONFLICT, "Ya existe algo con ese nombre"));
    }
    std::fs::rename(&origen, &destino).map_err(|_| error(StatusCode::FORBIDDEN, "No se pudo renombrar"))?;
    crate::etiquetas::mover_ruta(&e, u.id, &p.fuente, &rel(&base, &origen), &rel(&base, &destino));
    Ok(Json(json!({ "ruta": rel(&base, &destino) })))
}

#[derive(Deserialize)]
pub struct Mover {
    fuente: String,
    rutas: Vec<String>,
    destino: String,
}

/// Mueve dentro de la misma fuente (renombrar entre carpetas). Entre fuentes distintas llegará después (copiar y borrar).
pub async fn mover(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Mover>) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    no_cambiar(&p.fuente)?;
    let (base, dir) = resolver(&e, Some(&u), &p.fuente, &p.destino)?;
    if !dir.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "El destino no es una carpeta"));
    }
    cambiar_oculto(&u, &p.fuente, &base, &dir)?;
    let mut hechos = vec![];
    let mut fallos = vec![];
    for r in p.rutas.iter().take(1000) {
        let res = (|| -> Result<String, String> {
            let rr = relativa(r).map_err(|_| "ruta no válida".to_string())?;
            let nombre = rr.file_name().ok_or("no se puede mover la fuente")?.to_string_lossy().to_string();
            let padre = rr.parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            let (_, origen) = nuevo_para_cambiar(&e, &u, &p.fuente, &padre, &nombre).map_err(|x| x.1)?;
            let destino = dir.join(&nombre);
            if destino.starts_with(&origen) {
                return Err("no se puede mover una carpeta dentro de sí misma".into());
            }
            if destino.symlink_metadata().is_ok() {
                return Err("ya existe en el destino".into());
            }
            std::fs::rename(&origen, &destino).map_err(|_| "no se pudo mover".to_string())?;
            crate::etiquetas::mover_ruta(&e, u.id, &p.fuente, &rel(&base, &origen), &rel(&base, &destino));
            Ok(rel(&base, &destino))
        })();
        match res {
            Ok(x) => hechos.push(json!(x)),
            Err(m) => fallos.push(json!({ "ruta": r, "error": m })),
        }
    }
    Ok(Json(json!({ "movidos": hechos, "fallos": fallos })))
}

#[derive(Deserialize)]
pub struct Borrar {
    fuente: String,
    rutas: Vec<String>,
}

/// Crea la papelera sin seguir enlaces: `.papelera-crewdeck` (y la carpeta de esta vez) deben ser carpetas de verdad
/// dentro de la fuente. Un enlace (p. ej. sincronizado por Syncthing) dejaría mover archivos a cualquier carpeta.
fn papelera_segura(base: &Path, papelera: &Path) -> Result<(), String> {
    let raiz = base.join(PAPELERA);
    for d in [raiz.as_path(), papelera] {
        match std::fs::create_dir(d) {
            Ok(()) => {}
            Err(x) if x.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err("no se puede escribir en esta fuente".into()),
        }
        let m = d.symlink_metadata().map_err(|_| "no se puede escribir en esta fuente".to_string())?;
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(format!("{PAPELERA} no es una carpeta normal (¿un enlace?): bórrala o renómbrala"));
        }
    }
    let dentro = std::fs::canonicalize(papelera).ok().zip(std::fs::canonicalize(base).ok()).is_some_and(|(p, b)| p.starts_with(b));
    if !dentro {
        return Err(format!("{PAPELERA} no está dentro de la fuente"));
    }
    Ok(())
}

/// Manda a la papelera de la fuente (`.papelera-crewdeck/AAAAMMDD-HHMMSS-mmm/…`), nunca borra de verdad.
pub async fn borrar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Borrar>) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    no_cambiar(&p.fuente)?;
    let base = raiz(&e, Some(&u), &p.fuente)?;
    let papelera = base.join(PAPELERA).join(crate::docker::marca_tiempo());
    let mut hechos = vec![];
    let mut fallos = vec![];
    for r in p.rutas.iter().take(1000) {
        let res = (|| -> Result<(), String> {
            let rr = relativa(r).map_err(|_| "ruta no válida".to_string())?;
            let nombre = rr.file_name().ok_or("no se puede borrar la fuente")?.to_string_lossy().to_string();
            let padre = rr.parent().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            let (_, origen) = nuevo_para_cambiar(&e, &u, &p.fuente, &padre, &nombre).map_err(|x| x.1)?;
            if origen.symlink_metadata().is_err() {
                return Err("no existe".into());
            }
            papelera_segura(&base, &papelera)?;
            let _ = origen;
            // Sobre carpetas ya abiertas (sin seguir enlaces ni salir de la fuente): nadie puede cambiar un tramo por
            // un enlace entre la comprobación y el movimiento.
            let mal = |_| "no se pudo mover a la papelera (¿un enlace en la ruta?)".to_string();
            let b = crate::bajo::base(&base).map_err(mal)?;
            let de = crate::bajo::carpeta(&b, Path::new(&padre), None).map_err(mal)?;
            let a = crate::bajo::carpeta(&b, &Path::new(PAPELERA).join(papelera.file_name().unwrap_or_default()), Some(0o2775)).map_err(mal)?;
            crate::bajo::mover(&de, &nombre, &a, &rr.to_string_lossy().replace('/', "__")).map_err(|_| "no se pudo mover a la papelera".to_string())
        })();
        match res {
            Ok(()) => hechos.push(json!(r)),
            Err(m) => fallos.push(json!({ "ruta": r, "error": m })),
        }
    }
    Ok(Json(json!({ "a_la_papelera": hechos, "fallos": fallos, "papelera": rel(&base, &papelera) })))
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn rutas_y_nombres() {
        assert!(relativa("../etc").is_err() && relativa("a/../../b").is_err());
        assert_eq!(relativa("/a/./b").ok(), Some(PathBuf::from("a/b")));
        assert!(nombre_valido("foto 1.jpg") && !nombre_valido("a/b") && !nombre_valido("..") && !nombre_valido(PAPELERA) && !nombre_valido("x\ny"));
        let t = std::env::temp_dir().join(format!("crewdeck-papelera-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        std::fs::create_dir_all(t.join("fuente")).unwrap();
        std::fs::create_dir_all(t.join("fuera")).unwrap();
        std::os::unix::fs::symlink(t.join("fuera"), t.join("fuente").join(PAPELERA)).unwrap();
        assert!(papelera_segura(&t.join("fuente"), &t.join("fuente").join(PAPELERA).join("x")).is_err());
        assert!(!t.join("fuera").join("x").exists());
        std::fs::remove_file(t.join("fuente").join(PAPELERA)).unwrap();
        assert!(papelera_segura(&t.join("fuente"), &t.join("fuente").join(PAPELERA).join("x")).is_ok());
        let _ = std::fs::remove_dir_all(&t);
        assert!(sensible(".env.local") && sensible("datos.sqlite3") && sensible("id_ed25519") && !sensible("notas.md"));
    }
}
