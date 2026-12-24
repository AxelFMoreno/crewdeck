//! Máquinas virtuales, V4 (Plan de la fase 6): instantáneas y plantillas.
//!
//! Primera versión: **todo con la máquina apagada** (disco y NVRAM juntos). Las instantáneas son las internas de
//! qcow2 que guarda libvirt (`snapshot-create-as`, `snapshot-revert`, `snapshot-delete`). Las plantillas son una
//! copia completa del disco (`qemu-img convert`) en `images/crewdeck/plantillas/<id>.qcow2`, con un `<id>.json`
//! pequeño al lado; crear desde una plantilla también copia: nada de discos encadenados, así que borrar una
//! plantilla no rompe ninguna máquina.
//!
//! **Los id los genera el ayudante** (solo `[a-z0-9]`, con una letra delante). El nombre visible lo valida él
//! también y va como descripción de la instantánea o dentro del JSON de la plantilla: al ayudante nunca llega
//! texto libre que pueda pasar por una opción de `virsh` o `qemu-img`.

use crate::api::{admin, error, Estado, R};
use crate::vms::{campo, propia, uuid_valido, virsh, GB, IMAGENES};
use crate::vms_crear::nombre_valido;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;

fn dir_plantillas() -> String {
    format!("{IMAGENES}/crewdeck/plantillas")
}

// ---------- Validación (la usan los dos lados) ----------

/// Id de una instantánea (`c…`) o de una plantilla (`p…`): la letra y de 7 a 39 letras minúsculas o números.
fn id_valido(s: &str, letra: u8) -> bool {
    (8..=40).contains(&s.len()) && s.as_bytes()[0] == letra && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

pub(crate) fn id_instantanea_valido(s: &str) -> bool {
    id_valido(s, b'c')
}

pub(crate) fn id_plantilla_valido(s: &str) -> bool {
    id_valido(s, b'p')
}

/// Un id nuevo: la letra, los segundos y 6 cifras al azar.
fn id_nuevo(letra: char) -> Result<String, String> {
    let azar: String = std::fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(|e| e.to_string())?.chars().filter(|c| c.is_ascii_hexdigit()).take(6).collect::<String>().to_lowercase();
    let id = format!("{letra}{}{azar}", crate::datos::ahora());
    id_valido(&id, letra as u8).then_some(id).ok_or_else(|| "No se pudo crear el identificador".into())
}

const NOMBRE_MAL: &str = "Nombre no válido: hasta 40 letras, números, espacios, - _ .";

// ---------- Lado root (ayudante) ----------

/// El texto de un elemento XML sencillo (sin atributos), con las entidades básicas deshechas.
fn elemento(xml: &str, nombre: &str) -> Option<String> {
    let (abre, cierra) = (format!("<{nombre}>"), format!("</{nombre}>"));
    let i = xml.find(&abre)? + abre.len();
    let f = xml[i..].find(&cierra)? + i;
    Some(xml[i..f].replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

/// Lee el XML de una instantánea: (descripción, creada). Solo la parte de la instantánea, no la de la máquina que lleva dentro.
fn leer_instantanea(xml: &str) -> (String, u64) {
    let fin = ["<domain ", "<domain>"].iter().filter_map(|m| xml.find(m)).min().unwrap_or(xml.len());
    let propio = &xml[..fin];
    (elemento(propio, "description").unwrap_or_default(), elemento(propio, "creationTime").and_then(|t| t.trim().parse().ok()).unwrap_or(0))
}

/// Las instantáneas de Crewdeck de la máquina (las que tienen un id nuestro), de la más vieja a la más nueva.
fn instantaneas(u: &str) -> Result<Vec<Value>, String> {
    let actual = virsh(&["snapshot-current", "--domain", u, "--name"]).map(|s| s.trim().to_string()).unwrap_or_default();
    let mut v = Vec::new();
    for n in virsh(&["snapshot-list", "--domain", u, "--name"])?.lines().map(str::trim).filter(|n| id_instantanea_valido(n)) {
        let (nombre, creada) = leer_instantanea(&virsh(&["snapshot-dumpxml", "--domain", u, "--snapshotname", n])?);
        v.push(json!({ "id": n, "nombre": if nombre.is_empty() { n.to_string() } else { nombre }, "creada": creada, "actual": n == actual }));
    }
    v.sort_by_key(|x| x["creada"].as_u64().unwrap_or(0));
    Ok(v)
}

/// La máquina es nuestra, está apagada y la instantánea existe.
fn instantanea_de(a: &Value) -> Result<(String, String), String> {
    let iid = a["instantanea"].as_str().unwrap_or("");
    if !id_instantanea_valido(iid) {
        return Err("Esa instantánea no existe".into());
    }
    let u = crate::vms_crear::apagada(a)?;
    if !virsh(&["snapshot-list", "--domain", &u, "--name"])?.lines().any(|l| l.trim() == iid) {
        return Err("Esa instantánea no existe".into());
    }
    Ok((u, iid.to_string()))
}

/// Explica los fallos conocidos de las instantáneas internas.
fn explicar(m: String) -> String {
    let b = m.to_lowercase();
    if b.contains("pflash") || b.contains("nvram") || b.contains("uefi") {
        "Esta máquina arranca con UEFI y la versión de libvirt de este servidor no hace instantáneas internas de esas máquinas".into()
    } else if b.contains("qcow2") || b.contains("raw") {
        "Las instantáneas necesitan que todos los discos de la máquina sean qcow2".into()
    } else {
        m
    }
}

fn instantanea_crear(a: &Value) -> Result<Value, String> {
    let nombre = a["nombre"].as_str().unwrap_or("");
    if !nombre_valido(nombre) {
        return Err(NOMBRE_MAL.into());
    }
    let u = crate::vms_crear::apagada(a)?;
    let id = id_nuevo('c')?;
    virsh(&["snapshot-create-as", "--domain", &u, "--name", &id, "--description", nombre, "--atomic"]).map_err(explicar)?;
    Ok(json!({ "id": id }))
}

fn instantanea_volver(a: &Value) -> Result<Value, String> {
    let (u, iid) = instantanea_de(a)?;
    virsh(&["snapshot-revert", "--domain", &u, "--snapshotname", &iid]).map_err(explicar)?;
    Ok(json!({ "ok": true }))
}

fn instantanea_borrar(a: &Value) -> Result<Value, String> {
    let (u, iid) = instantanea_de(a)?;
    virsh(&["snapshot-delete", "--domain", &u, "--snapshotname", &iid]).map_err(explicar)?;
    Ok(json!({ "ok": true }))
}

/// Ruta del disco de una plantilla, si existe y es un archivo normal (sin enlaces).
pub(crate) fn ruta_plantilla(id: &str) -> Result<String, String> {
    if !id_plantilla_valido(id) {
        return Err("Esa plantilla no existe".into());
    }
    let p = format!("{}/{id}.qcow2", dir_plantillas());
    let ok = |r: &str| std::fs::symlink_metadata(r).is_ok_and(|m| m.file_type().is_file());
    if !ok(&p) || !ok(&format!("{}/{id}.json", dir_plantillas())) {
        return Err("Esa plantilla no existe".into());
    }
    Ok(p)
}

/// Tamaño virtual (en bytes) de un disco qcow2.
pub(crate) fn tamano_virtual(p: &str) -> Result<u64, String> {
    let info: Value = serde_json::from_str(&crate::ayudante::orden("qemu-img", &["info", "--output=json", "-U", p], None)?).map_err(|e| e.to_string())?;
    info["virtual-size"].as_u64().ok_or_else(|| "qemu-img no dijo el tamaño del disco".into())
}

fn plantillas() -> Value {
    let mut v: Vec<Value> = std::fs::read_dir(dir_plantillas())
        .map(|d| {
            d.flatten()
                .filter_map(|x| {
                    let f = x.file_name().to_string_lossy().to_string();
                    let id = f.strip_suffix(".json").filter(|i| id_plantilla_valido(i))?;
                    let disco = ruta_plantilla(id).ok()?;
                    let j: Value = serde_json::from_str(&std::fs::read_to_string(x.path()).ok()?).ok()?;
                    let nombre = j["nombre"].as_str().filter(|n| nombre_valido(n))?;
                    let sistema = j["sistema"].as_str().filter(|s| crate::vms_crear::sistema_valido(s)).unwrap_or("otro");
                    let tamano = std::fs::metadata(&disco).map(|m| m.len()).unwrap_or(0);
                    Some(json!({ "id": id, "nombre": nombre, "sistema": sistema, "cpu": j["cpu"].as_u64().unwrap_or(1), "ram_mb": j["ram_mb"].as_u64().unwrap_or(512), "disco_gb": j["disco_gb"].as_u64().unwrap_or(1), "tamano": tamano, "creada": j["creada"].as_u64().unwrap_or(0) }))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|x| x["nombre"].as_str().unwrap_or("").to_lowercase());
    json!(v)
}

fn plantilla_crear(a: &Value) -> Result<Value, String> {
    let nombre = a["nombre"].as_str().unwrap_or("");
    if !nombre_valido(nombre) {
        return Err(NOMBRE_MAL.into());
    }
    let u = crate::vms_crear::apagada(a)?;
    if plantillas().as_array().is_some_and(|l| l.iter().any(|p| p["nombre"] == nombre)) {
        return Err("Ya hay una plantilla con ese nombre".into());
    }
    let d = crate::vms_crear::discos(&u)?.into_iter().next().ok_or("Esta máquina no tiene disco")?;
    if !crate::vms_crear::disco_nuestro(&d) {
        return Err("Ese disco no es de Crewdeck: no se copia".into());
    }
    let info: Value = serde_json::from_str(&crate::ayudante::orden("qemu-img", &["info", "--output=json", "-U", &d], None)?).map_err(|e| e.to_string())?;
    let (virtual_, ocupa) = (info["virtual-size"].as_u64().unwrap_or(0), info["actual-size"].as_u64().unwrap_or(0));
    let (_, _, libre) = crate::vms_crear::limites();
    if ocupa / GB + 10 > libre {
        return Err(format!("No hay sitio: quedarían menos de 10 GB libres ({libre} GB libres ahora)"));
    }
    let datos = virsh(&["dominfo", &u])?;
    let sistema = virsh(&["metadata", &u, "--uri", crate::vms::MARCA]).ok().and_then(|m| crate::vms::leer_marca(&m)).unwrap_or("otro");
    let id = id_nuevo('p')?;
    std::fs::create_dir_all(dir_plantillas()).map_err(|e| e.to_string())?;
    let (disco, ficha) = (format!("{}/{id}.qcow2", dir_plantillas()), format!("{}/{id}.json", dir_plantillas()));
    let tmp = format!("{}/.copiando-{id}.qcow2", dir_plantillas());
    crate::ayudante::orden("qemu-img", &["convert", "-q", "-O", "qcow2", &d, &tmp], None).map_err(|m| {
        let _ = std::fs::remove_file(&tmp);
        format!("No se pudo copiar el disco: {m}")
    })?;
    let j = json!({
        "nombre": nombre, "sistema": sistema,
        "cpu": campo(&datos, "CPU(s)").parse::<u64>().unwrap_or(1),
        "ram_mb": campo(&datos, "Max memory").split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) / 1024,
        "disco_gb": virtual_.div_ceil(GB), "creada": crate::datos::ahora(),
    });
    let r = std::fs::rename(&tmp, &disco).and_then(|_| std::fs::write(&ficha, j.to_string()));
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(&disco);
        let _ = std::fs::remove_file(&ficha);
        return Err(format!("No se pudo guardar la plantilla: {e}"));
    }
    Ok(json!({ "id": id }))
}

fn plantilla_borrar(a: &Value) -> Result<Value, String> {
    let id = a["plantilla"].as_str().unwrap_or("");
    let disco = ruta_plantilla(id)?;
    std::fs::remove_file(&disco).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(format!("{}/{id}.json", dir_plantillas()));
    Ok(json!({ "ok": true }))
}

/// Las acciones de V4. `None` si no es de aquí.
pub fn atender_root(accion: &str, a: &Value) -> Option<Result<Value, String>> {
    Some(match accion {
        "vm_instantanea_lista" => propia(a).and_then(|(u, _)| instantaneas(&u)).map(|l| json!(l)),
        "vm_instantanea_crear" => instantanea_crear(a),
        "vm_instantanea_volver" => instantanea_volver(a),
        "vm_instantanea_borrar" => instantanea_borrar(a),
        "vm_plantillas" => Ok(plantillas()),
        "vm_plantilla_crear" => plantilla_crear(a),
        "vm_plantilla_borrar" => plantilla_borrar(a),
        _ => return None,
    })
}

// ---------- Lado del panel ----------

/// Las operaciones copian o reescriben discos enteros: espera amplia.
const LARGO: u64 = 1800;

fn vm_id(id: &str) -> R<()> {
    if uuid_valido(id) {
        Ok(())
    } else {
        Err(error(StatusCode::NOT_FOUND, "Esa máquina no existe"))
    }
}

fn nombre_de(n: &str) -> R<String> {
    let n = n.trim();
    if nombre_valido(n) {
        Ok(n.to_string())
    } else {
        Err(error(StatusCode::BAD_REQUEST, NOMBRE_MAL))
    }
}

pub async fn instantaneas_ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    vm_id(&id)?;
    let l = crate::vms::pedir("vm_instantanea_lista", json!({ "id": id }), 60).await?;
    Ok(Json(json!({ "instantaneas": l })))
}

#[derive(Deserialize)]
pub struct Nombre {
    nombre: String,
}

pub async fn instantanea_crear_api(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<Nombre>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    vm_id(&id)?;
    let nombre = nombre_de(&p.nombre)?;
    let v = crate::vms::pedir("vm_instantanea_crear", json!({ "id": id, "nombre": nombre }), LARGO).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} hizo la instantánea «{nombre}» de una máquina virtual", yo.usuario), json!({ "ruta": "vms", "vm": id }));
    Ok((StatusCode::CREATED, Json(v)))
}

#[derive(Deserialize)]
pub struct Volver {
    mi_contrasena: String,
}

pub async fn instantanea_volver_api(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path((id, iid)): Path<(String, String)>, Json(p): Json<Volver>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    vm_id(&id)?;
    if !id_instantanea_valido(&iid) {
        return Err(error(StatusCode::NOT_FOUND, "Esa instantánea no existe"));
    }
    let v = crate::vms::pedir("vm_instantanea_volver", json!({ "id": id, "instantanea": iid }), LARGO).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} volvió una máquina virtual a la instantánea {iid} (se perdió lo posterior)", yo.usuario), json!({ "ruta": "vms", "vm": id }));
    crate::vms::despertador().notify_one();
    Ok(Json(v))
}

pub async fn instantanea_borrar_api(State(e): State<Estado>, h: HeaderMap, Path((id, iid)): Path<(String, String)>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    vm_id(&id)?;
    if !id_instantanea_valido(&iid) {
        return Err(error(StatusCode::NOT_FOUND, "Esa instantánea no existe"));
    }
    let v = crate::vms::pedir("vm_instantanea_borrar", json!({ "id": id, "instantanea": iid }), LARGO).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} borró la instantánea {iid} de una máquina virtual", yo.usuario), json!({ "ruta": "vms", "vm": id }));
    Ok(Json(v))
}

pub async fn plantillas_ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let l = crate::vms::pedir("vm_plantillas", json!({}), 30).await?;
    Ok(Json(json!({ "plantillas": l })))
}

pub async fn plantilla_crear_api(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<Nombre>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    vm_id(&id)?;
    let nombre = nombre_de(&p.nombre)?;
    let v = crate::vms::pedir("vm_plantilla_crear", json!({ "id": id, "nombre": nombre }), LARGO).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} creó la plantilla «{nombre}» copiando el disco de una máquina virtual", yo.usuario), json!({ "ruta": "vms", "vm": id }));
    Ok((StatusCode::CREATED, Json(v)))
}

pub async fn plantilla_borrar_api(State(e): State<Estado>, h: HeaderMap, Path(pid): Path<String>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if !id_plantilla_valido(&pid) {
        return Err(error(StatusCode::NOT_FOUND, "Esa plantilla no existe"));
    }
    let v = crate::vms::pedir("vm_plantilla_borrar", json!({ "plantilla": pid }), 60).await?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} borró la plantilla {pid}", yo.usuario), json!({ "ruta": "vms" }));
    Ok(Json(v))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ids() {
        assert!(id_instantanea_valido("c1766300000a1b2c3") && id_plantilla_valido("p1766300000a1b2c3"));
        for m in ["", "c", "c123456", "p1766300000a1b2c3", "C1766300000A1B2C3", "c1766300000-a1b2", "c1766300000 a1b2", "c1766300000/a1b2", "--c176630000", "c17663000\n00a1b2", &format!("c{}", "1".repeat(40))] {
            assert!(!id_instantanea_valido(m), "{m:?}");
        }
        assert!(!id_plantilla_valido("c1766300000a1b2c3") && !id_plantilla_valido("p../../etc") && !id_plantilla_valido("p17663000.json"));
    }

    #[test]
    fn ids_nuevos() {
        let (a, b) = (id_nuevo('c').unwrap(), id_nuevo('p').unwrap());
        assert!(id_instantanea_valido(&a) && id_plantilla_valido(&b), "{a} {b}");
        assert_ne!(id_nuevo('c').unwrap(), a, "al azar");
    }

    #[test]
    fn lee_la_instantanea() {
        let x = "<domainsnapshot>\n  <name>c1766300000a1b2c3</name>\n  <description>Antes de &amp; actualizar</description>\n  <state>shutoff</state>\n  <creationTime>1766300000</creationTime>\n  <memory snapshot='no'/>\n  <domain type='kvm'>\n    <name>prueba</name>\n    <description>otra</description>\n  </domain>\n</domainsnapshot>\n";
        assert_eq!(leer_instantanea(x), ("Antes de & actualizar".into(), 1766300000));
        let y = "<domainsnapshot><name>c1</name><domain><description>de la máquina</description></domain></domainsnapshot>";
        assert_eq!(leer_instantanea(y), (String::new(), 0));
    }

    #[test]
    fn errores_claros() {
        assert!(explicar("virsh falló: error: internal snapshots of a VM with pflash based firmware are not supported".into()).contains("UEFI"));
        assert!(explicar("virsh falló: error: unsupported configuration: internal snapshot for disk vda unsupported for storage type raw".into()).contains("qcow2"));
        assert_eq!(explicar("otro".into()), "otro");
        assert_eq!(crate::vms::codigo("Esa instantánea no existe"), StatusCode::NOT_FOUND);
        assert_eq!(crate::vms::codigo("Esa plantilla no existe"), StatusCode::NOT_FOUND);
        assert!(atender_root("vm_instantanea_volver", &json!({ "id": "0c6f1f2a-7d1b-4c55-9a01-000000000001", "instantanea": "--force" })).unwrap().is_err());
        assert!(atender_root("vm_plantilla_borrar", &json!({ "plantilla": "../../etc/passwd" })).unwrap().unwrap_err().contains("no existe"));
        assert!(atender_root("vm_otra", &json!({})).is_none());
    }
}
