//! Importar el disco de una máquina que ya existe (ene-2027): un `.qcow2`, `.img`/`.raw`, `.vmdk`, `.vdi` o `.vhdx`
//! de otro equipo o de un respaldo se **copia** (el original no se toca) a un disco nuevo y se crea la máquina con él.
//!
//! Es la única acción de máquinas en la que root recibe una ruta del núcleo, así que la vuelve a comprobar entera:
//! - solo archivos normales dentro de `/mnt/crewdeck/` (discos y carpetas de red montados desde el panel), nunca
//!   dentro de los datos de Crewdeck (secretos, base de datos) ni siguiendo enlaces que salgan de ahí;
//! - el formato lo dice `qemu-img info` y se le fuerza al copiar (sin adivinar); se rechazan los discos encadenados
//!   (`backing file`) y los de datos externos (`data-file`), que harían leer a root otros archivos;
//! - debe caber en el disco de las máquinas con margen.
//!
//! Copiar decenas de GB tarda: el núcleo lo lanza en segundo plano y la web pregunta cómo va.

use crate::api::{admin, error, Estado, R};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const FORMATOS: [&str; 6] = ["qcow2", "raw", "vmdk", "vdi", "vhdx", "vpc"];
const MB: u64 = 1024 * 1024;

// ---------- Lado root ----------

fn datos_root() -> std::path::PathBuf {
    let d = std::env::var("CREWDECK_DATOS").unwrap_or_else(|_| "/var/lib/crewdeck".into());
    std::fs::canonicalize(&d).unwrap_or_else(|_| d.into())
}

/// La ruta real del disco a importar, si se puede usar.
pub(crate) fn origen_valido(p: &str, datos: &std::path::Path) -> Result<std::path::PathBuf, String> {
    if !p.starts_with('/') || p.contains('\0') {
        return Err("Ruta del disco no válida".into());
    }
    let r = std::fs::canonicalize(p).map_err(|_| "No encuentro ese archivo".to_string())?;
    let base = std::path::Path::new(crate::ayudante::BASE_MONTAJES);
    if !r.starts_with(base) || r.parent() == Some(base) {
        return Err("Solo se importan discos que estén en un disco o una carpeta de red montados desde el panel".into());
    }
    if r.starts_with(datos) {
        return Err("Ese archivo está en los datos de Crewdeck".into());
    }
    let m = std::fs::metadata(&r).map_err(|e| e.to_string())?;
    if !m.is_file() {
        return Err("Eso no es un archivo".into());
    }
    // Auditoría 2027-01-01: quien copia es root. Solo lo que el propio Crewdeck (usuario crewdeck) podría leer: si no,
    // un administrador metería en una máquina (y leería desde dentro) un archivo que solo root puede abrir.
    if !lo_lee_crewdeck(&m) {
        return Err("Crewdeck no tiene permiso para leer ese archivo: dale permiso de lectura (o cópialo a una carpeta suya) y vuelve a intentarlo".into());
    }
    if m.len() < MB {
        return Err("Ese archivo es demasiado pequeño para ser un disco".into());
    }
    Ok(r)
}

/// Permisos clásicos para el usuario y el grupo `crewdeck` (sin ACL ni grupos secundarios: por lo seguro).
fn lo_lee_crewdeck(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    let uid = crate::ayudante::id_de("/etc/passwd", "crewdeck");
    let gid = crate::ayudante::id_de("/etc/group", "crewdeck");
    puede_leer(m.uid(), m.gid(), m.mode(), uid, gid)
}

pub(crate) fn puede_leer(duenio: u32, grupo: u32, modo: u32, uid: Option<u32>, gid: Option<u32>) -> bool {
    if uid == Some(duenio) {
        modo & 0o400 != 0
    } else if gid == Some(grupo) {
        modo & 0o040 != 0
    } else {
        modo & 0o004 != 0
    }
}

/// `qemu-img info` del archivo: (formato, tamaño virtual, lo que ocupa). Rechaza lo encadenado.
pub(crate) fn analizar_info(j: &str) -> Result<(String, u64, u64), String> {
    let v: Value = serde_json::from_str(j).map_err(|_| "qemu-img no reconoce ese archivo".to_string())?;
    let texto = v.to_string();
    if v.get("backing-filename").is_some() || v.get("full-backing-filename").is_some() || texto.contains("\"data-file\"") {
        return Err("Ese disco depende de otro archivo (backing file o data-file): conviértelo antes en uno solo con «qemu-img convert»".into());
    }
    let f = v["format"].as_str().unwrap_or("").to_string();
    if !FORMATOS.contains(&f.as_str()) {
        return Err(format!("Formato no admitido ({}): qcow2, raw/img, vmdk, vdi o vhdx", if f.is_empty() { "desconocido" } else { &f }));
    }
    let virt = v["virtual-size"].as_u64().ok_or("qemu-img no dio el tamaño del disco")?;
    let ocupa = v["actual-size"].as_u64().unwrap_or(virt);
    Ok((f, virt, ocupa))
}

fn info(origen: &std::path::Path) -> Result<(String, u64, u64), String> {
    let o = origen.to_string_lossy();
    analizar_info(&crate::ayudante::orden("qemu-img", &["info", "--output=json", "-U", "--", &o], None)?)
}

fn libre(dir: &str) -> u64 {
    crate::archivos::espacio(std::path::Path::new(dir)).1.unwrap_or(0)
}

pub fn atender_root(accion: &str, a: &Value) -> Option<Result<Value, String>> {
    Some(match accion {
        "vm_importar_info" => (|| {
            let o = origen_valido(a["origen"].as_str().unwrap_or(""), &datos_root())?;
            let (f, virt, ocupa) = info(&o)?;
            Ok(json!({ "formato": f, "virtual": virt, "ocupa": ocupa, "libre": libre(&crate::vms_crear::dir_discos_raiz()) }))
        })(),
        "vm_importar" => importar(a),
        _ => return None,
    })
}

fn importar(a: &Value) -> Result<Value, String> {
    let nombre = a["nombre"].as_str().unwrap_or("");
    let sistema = a["sistema"].as_str().unwrap_or("");
    if !crate::vms_crear::nombre_valido(nombre) {
        return Err("Nombre no válido: hasta 40 letras, números, espacios, - _ .".into());
    }
    if !crate::vms_crear::sistema_valido(sistema) {
        return Err("Sistema no válido".into());
    }
    let uefi = match a["arranque"].as_str().unwrap_or("bios") {
        "bios" => false,
        "uefi" => true,
        _ => return Err("Arranque no válido: BIOS o UEFI".into()),
    };
    let cpu = a["cpu"].as_u64().ok_or("Falta «cpu»")? as u32;
    let ram = a["ram_mb"].as_u64().ok_or("Falta «ram_mb»")?;
    crate::vms_crear::comprobar_recursos(cpu, ram, None, crate::vms_crear::limites())?;
    let casa = match a["red"].as_str().unwrap_or("nat") {
        "nat" => None,
        "casa" => Some(crate::vms_crear::interfaz_casa()?),
        _ => return Err("Red no válida".into()),
    };
    let origen = origen_valido(a["origen"].as_str().unwrap_or(""), &datos_root())?;
    let (formato, virt, ocupa) = info(&origen)?;
    let dir = crate::vms_crear::dir_discos_raiz();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // La copia en qcow2 ocupa como mucho lo que ocupa el original (los huecos no se copian); 2 GB de margen.
    if libre(&dir) < ocupa + 2 * 1024 * MB {
        return Err(format!("No cabe: la copia necesita unos {} GB libres en el disco de las máquinas", (ocupa + 2 * 1024 * MB).div_ceil(crate::vms::GB)));
    }
    if crate::vms::estados()?.iter().any(|(u, _)| crate::vms::virsh(&["domname", u]).is_ok_and(|n| n.trim() == nombre)) {
        return Err("Ya hay una máquina con ese nombre".into());
    }
    let r = crate::vms::requisitos();
    if r["listo"] != true {
        return Err(r["ayuda"].as_str().unwrap_or("Este servidor no está listo para máquinas virtuales").into());
    }
    let u = crate::vms_crear::uuid_nuevo_raiz()?;
    let disco_p = format!("{dir}/{u}.qcow2");
    let o = origen.to_string_lossy();
    if let Err(m) = crate::ayudante::orden("qemu-img", &["convert", "-q", "-U", "-f", &formato, "-O", "qcow2", "--", &o, &disco_p], None) {
        let _ = std::fs::remove_file(&disco_p);
        return Err(format!("No se pudo copiar el disco: {m}"));
    }
    let x = crate::vms_crear::xml_con_arranque(nombre, &u, sistema, cpu, ram, &disco_p, None, !crate::vms::sin_kvm(), casa.as_deref(), None, uefi);
    if let Err(m) = crate::ayudante::orden("virsh", &["-q", "-c", "qemu:///system", "define", "/dev/stdin"], Some(&x)) {
        let _ = std::fs::remove_file(&disco_p);
        return Err(format!("libvirt no aceptó la máquina: {m}"));
    }
    if a["al_arrancar"] == true {
        let _ = crate::vms::virsh(&["autostart", &u]);
    }
    Ok(json!({ "id": u, "formato": formato, "virtual": virt }))
}

// ---------- Lado del panel ----------

#[derive(Clone)]
struct Importacion {
    id: u64,
    nombre: String,
    estado: &'static str,
    tamano: u64,
    empezo: i64,
    error: Option<String>,
    vm: Option<String>,
}

fn lista() -> &'static Mutex<Vec<Importacion>> {
    static L: OnceLock<Mutex<Vec<Importacion>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(vec![]))
}

fn poner(id: u64, f: impl FnOnce(&mut Importacion)) {
    if let Some(t) = lista().lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|t| t.id == id) {
        f(t);
    }
}

#[derive(Deserialize)]
pub struct Origen {
    fuente: String,
    ruta: String,
}

fn ruta_origen(e: &Estado, fuente: &str, ruta: &str) -> R<String> {
    let p = crate::archivos::ruta_real(e, fuente, ruta)?;
    if !p.is_file() {
        return Err(error(StatusCode::BAD_REQUEST, "Elige el archivo del disco"));
    }
    Ok(p.to_string_lossy().to_string())
}

/// Antes de importar: qué formato y tamaño tiene (para proponer y avisar).
pub async fn revisar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Origen>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let o = ruta_origen(&e, &p.fuente, &p.ruta)?;
    crate::vms::pedir("vm_importar_info", json!({ "origen": o }), 60).await.map(Json)
}

#[derive(Deserialize)]
pub struct Nueva {
    nombre: String,
    sistema: String,
    cpu: u32,
    ram_mb: u64,
    #[serde(default)]
    red: Option<String>,
    #[serde(default)]
    al_arrancar: bool,
    #[serde(default)]
    arranque: Option<String>,
    fuente: String,
    ruta: String,
}

pub async fn importar_api(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Nueva>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let nombre = p.nombre.trim().to_string();
    if !crate::vms_crear::nombre_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido: hasta 40 letras, números, espacios, - _ ."));
    }
    if !crate::vms_crear::sistema_valido(&p.sistema) {
        return Err(error(StatusCode::BAD_REQUEST, "Sistema no válido"));
    }
    let arranque = p.arranque.unwrap_or_else(|| "bios".into());
    if !matches!(arranque.as_str(), "bios" | "uefi") {
        return Err(error(StatusCode::BAD_REQUEST, "Arranque no válido: BIOS o UEFI"));
    }
    let o = ruta_origen(&e, &p.fuente, &p.ruta)?;
    {
        let l = lista().lock().unwrap_or_else(|x| x.into_inner());
        if l.iter().any(|t| t.estado == "copiando" && t.nombre == nombre) {
            return Err(error(StatusCode::CONFLICT, "Ya se está importando una máquina con ese nombre"));
        }
        if l.iter().filter(|t| t.estado == "copiando").count() >= 2 {
            return Err(error(StatusCode::CONFLICT, "Ya hay dos importaciones en marcha: espera a que acabe una"));
        }
    }
    // Lo rápido primero (formato, encadenados, espacio), para no dejar un trabajo que falle al instante.
    let inf = crate::vms::pedir("vm_importar_info", json!({ "origen": o }), 60).await?;
    let ocupa = inf["ocupa"].as_u64().unwrap_or(0);
    let id = {
        let mut l = lista().lock().unwrap_or_else(|x| x.into_inner());
        let id = l.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        l.retain(|t| t.estado == "copiando" || crate::datos::ahora() - t.empezo < 86400);
        l.push(Importacion { id, nombre: nombre.clone(), estado: "copiando", tamano: ocupa, empezo: crate::datos::ahora(), error: None, vm: None });
        id
    };
    let a = json!({ "nombre": nombre, "sistema": p.sistema, "cpu": p.cpu, "ram_mb": p.ram_mb, "red": p.red.unwrap_or_else(|| "nat".into()), "al_arrancar": p.al_arrancar, "arranque": arranque, "origen": o });
    let (sistema, usuario, ruta_vista) = (p.sistema.clone(), yo.usuario.clone(), format!("{}{}", p.fuente.trim_start_matches("disco:"), p.ruta));
    tokio::spawn(async move {
        // Hasta 4 horas: un disco grande por una carpeta de red lenta.
        match crate::ayudante::pedir("vm_importar", a, Duration::from_secs(4 * 3600)).await {
            Ok(v) => {
                let vm = v["id"].as_str().unwrap_or("").to_string();
                let _ = e.0.datos.c().execute("INSERT OR REPLACE INTO vm_marcas (vm, sistema) VALUES (?1, ?2)", rusqlite::params![vm, sistema]);
                crate::bitacora::anotar(&e, "sistema", &format!("{usuario} importó la máquina virtual «{nombre}» desde {ruta_vista}"), json!({ "ruta": "vms" }));
                poner(id, |t| {
                    t.estado = "hecho";
                    t.vm = Some(vm);
                });
            }
            Err(m) => poner(id, |t| {
                t.estado = "error";
                t.error = Some(m);
            }),
        }
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": id, "estado": "copiando", "tamano": ocupa }))))
}

pub async fn importaciones(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let ahora = crate::datos::ahora();
    let l: Vec<Value> = lista()
        .lock()
        .unwrap_or_else(|x| x.into_inner())
        .iter()
        .map(|t| json!({ "id": t.id, "nombre": t.nombre, "estado": t.estado, "tamano": t.tamano, "segundos": ahora - t.empezo, "error": t.error, "vm": t.vm }))
        .collect();
    Ok(Json(json!({ "importaciones": l })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn info_de_qemu_img() {
        let bien = r#"{"virtual-size": 21474836480, "filename": "/mnt/crewdeck/datos/vm.qcow2", "format": "qcow2", "actual-size": 5368709120}"#;
        assert_eq!(analizar_info(bien).unwrap(), ("qcow2".into(), 21474836480, 5368709120));
        let raw = r#"{"virtual-size": 10737418240, "format": "raw"}"#;
        assert_eq!(analizar_info(raw).unwrap().0, "raw");
        let encadenado = r#"{"virtual-size": 1, "format": "qcow2", "backing-filename": "/etc/shadow"}"#;
        assert!(analizar_info(encadenado).unwrap_err().contains("depende de otro archivo"));
        let externo = r#"{"virtual-size": 1, "format": "qcow2", "format-specific": {"type": "qcow2", "data": {"data-file": "/root/x"}}}"#;
        assert!(analizar_info(externo).is_err());
        assert!(analizar_info(r#"{"virtual-size": 1, "format": "luks"}"#).unwrap_err().contains("no admitido"));
        assert!(analizar_info("no es json").is_err());
    }

    #[test]
    fn arranque_uefi_sin_arranque_seguro() {
        let x = crate::vms_crear::xml_con_arranque("A", "0f8fad5b-d9cb-469f-a165-70867728950e", "linux", 1, 512, "/d", None, true, None, None, true);
        assert!(x.contains("firmware='efi'") && x.contains("enabled='no' name='secure-boot'") && x.contains("bus='virtio'"));
        let b = crate::vms_crear::xml_con_arranque("A", "0f8fad5b-d9cb-469f-a165-70867728950e", "linux", 1, 512, "/d", None, true, None, None, false);
        assert!(!b.contains("efi"));
    }

    #[test]
    fn solo_lo_que_lee_crewdeck() {
        let (c, g) = (Some(998), Some(997));
        assert!(puede_leer(998, 0, 0o600, c, g), "suyo");
        assert!(!puede_leer(0, 0, 0o600, c, g), "de root y privado");
        assert!(puede_leer(0, 997, 0o640, c, g), "por su grupo");
        assert!(!puede_leer(0, 997, 0o604, c, g), "su grupo sin lectura aunque otros sí: no");
        assert!(puede_leer(0, 0, 0o644, c, g), "para todos");
        assert!(!puede_leer(0, 0, 0o640, None, None));
    }

    #[test]
    fn origenes() {
        let datos = std::path::Path::new("/var/lib/crewdeck");
        for malo in ["", "relativa.qcow2", "/etc/shadow", "/mnt/crewdeck", "/mnt/crewdeck/../etc/passwd", "/proc/self/mem"] {
            assert!(origen_valido(malo, datos).is_err(), "{malo}");
        }
    }
}
