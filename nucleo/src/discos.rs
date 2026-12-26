//! Discos (fase 2, S3, primera parte): solo lectura, sin root. `lsblk` da discos, particiones, montajes y uso.
//! Montar, formatear y SMART esperan al ayudante del sistema (§4).

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use std::net::SocketAddr;
use std::time::Duration;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};

const COLUMNAS: &str = "NAME,PATH,TYPE,SIZE,FSTYPE,FSVER,LABEL,UUID,MOUNTPOINTS,FSSIZE,FSUSED,FSAVAIL,MODEL,SERIAL,TRAN,ROTA,RM,RO,HOTPLUG";

fn num(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

fn booleano(v: &Value) -> bool {
    v.as_bool().unwrap_or_else(|| matches!(v.as_str(), Some("1") | Some("true")) || v.as_u64() == Some(1))
}

/// Montajes de un dispositivo (lsblk da `mountpoints` como lista, con `null` si no está montado).
/// Las anclas del portero de Docker (montajes bind de carpetas ya registradas) no se enseñan: repiten el mismo sistema
/// de archivos una vez por carpeta y llenaban la tarjeta del disco.
fn montajes(d: &Value) -> Vec<String> {
    let ancla = format!("{}/", crate::portero::ANCLAS);
    d["mountpoints"].as_array().map(|a| a.iter().filter_map(|m| m.as_str()).filter(|m| !m.starts_with(&ancla)).map(String::from).collect()).unwrap_or_default()
}

/// Clase del disco para la interfaz: nvme, ssd, hdd, usb, sd, virtual u otro.
fn clase(d: &Value) -> &'static str {
    let tran = d["tran"].as_str().unwrap_or("");
    let nombre = d["name"].as_str().unwrap_or("");
    if tran == "usb" || (booleano(&d["rm"]) && tran != "nvme") {
        "usb"
    } else if tran == "nvme" || nombre.starts_with("nvme") {
        "nvme"
    } else if nombre.starts_with("mmcblk") {
        "sd"
    } else if nombre.starts_with("vd") || nombre.starts_with("xvd") || d["model"].as_str().is_some_and(|m| m.to_lowercase().contains("virtual") || m.to_lowercase().contains("qemu")) {
        "virtual"
    } else if booleano(&d["rota"]) {
        "hdd"
    } else if tran == "sata" || tran == "ata" || tran == "sas" || tran == "scsi" {
        "ssd"
    } else {
        "otro"
    }
}

fn particion(p: &Value, datos: &str) -> Value {
    let m = montajes(p);
    let sistema = m.iter().any(|x| x == "/" || x == "/boot" || x == "/boot/efi" || x == "/usr");
    let de_datos = crate::sistema::montaje_de(datos).is_some_and(|x| m.contains(&x));
    // El servicio corre con ProtectSystem: systemd vuelve a montar aquí la carpeta de datos, /var/tmp y la base
    // de montajes (/mnt/crewdeck). Son el mismo sistema de archivos que otro montaje del disco: no se muestran.
    // Por la propagación, un disco montado desde el panel también aparece dos veces: una sola.
    let mut m = m;
    m.dedup();
    let mut vistos = std::collections::HashSet::new();
    m.retain(|x| vistos.insert(x.clone()));
    if m.len() > 1 {
        m.retain(|x| x != datos && x != "/var/tmp" && x != "/tmp" && x != crate::ayudante::BASE_MONTAJES);
    }
    let hijos: Vec<Value> = p["children"].as_array().map(|a| a.iter().map(|h| particion(h, datos)).collect()).unwrap_or_default();
    let protegido = sistema || de_datos || hijos.iter().any(|h| h["protegido"] == true) || m.iter().any(|x| x == "[SWAP]");
    json!({
        "nombre": p["name"], "ruta": p["path"], "tipo": p["type"],
        "tam": num(&p["size"]), "fs": p["fstype"], "fs_version": p["fsver"], "etiqueta": p["label"], "uuid": p["uuid"],
        "montajes": m, "usado": num(&p["fsused"]), "libre": num(&p["fsavail"]), "tam_fs": num(&p["fssize"]),
        "sistema": sistema, "datos_crewdeck": de_datos,
        "protegido": protegido, "hijos": hijos,
    })
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let datos = e.0.config.datos.to_string_lossy().to_string();
    let salida = tokio::process::Command::new("lsblk")
        .args(["--json", "--bytes", "--output", COLUMNAS])
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "No se encontró lsblk en este equipo"))?;
    if !salida.status.success() {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "lsblk no pudo leer los discos"));
    }
    let v: Value = serde_json::from_slice(&salida.stdout).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Respuesta de lsblk no válida"))?;
    let mut discos = vec![];
    // Los RAID cuelgan de cada uno de sus discos en lsblk: se sacan aparte (una sola vez).
    let mut raids: Vec<Value> = vec![];
    for d in v["blockdevices"].as_array().into_iter().flatten() {
        let tipo = d["type"].as_str().unwrap_or("");
        let nombre = d["name"].as_str().unwrap_or("");
        // Fuera: loop (snaps), zram, ram y lectores de CD.
        if tipo != "disk" || nombre.starts_with("zram") || nombre.starts_with("ram") {
            continue;
        }
        let p = particion(d, &datos);
        let todas = p["hijos"].as_array().cloned().unwrap_or_default();
        let (de_raid, partes): (Vec<Value>, Vec<Value>) = todas.into_iter().partition(|x| x["tipo"].as_str().is_some_and(|t| t.starts_with("raid")));
        let miembro_de: Vec<Value> = de_raid.iter().map(|x| x["nombre"].clone()).collect();
        for r in de_raid {
            if !raids.iter().any(|x| x["ruta"] == r["ruta"]) {
                raids.push(r);
            }
        }
        let sistema = p["sistema"] == true || partes.iter().any(|x| tiene(x, "sistema"));
        let de_datos = p["datos_crewdeck"] == true || partes.iter().any(|x| tiene(x, "datos_crewdeck"));
        let (usado, total) = suma_uso(&p);
        discos.push(json!({
            "nombre": nombre, "ruta": d["path"], "modelo": d["model"].as_str().map(str::trim), "serie": d["serial"],
            "clase": clase(d), "conexion": d["tran"], "extraible": booleano(&d["rm"]) || booleano(&d["hotplug"]), "solo_lectura": booleano(&d["ro"]),
            "tam": num(&d["size"]), "usado": usado, "tam_montado": total,
            "sistema": sistema, "datos_crewdeck": de_datos,
            // Formatear desde el panel nunca se permitirá en estos (DISENO §5.20).
            "protegido": sistema || de_datos,
            "particiones": partes,
            "raid": miembro_de.first(),
            "fs": d["fstype"], "montajes": p["montajes"],
        }));
    }
    // Lo que se puede hacer depende del ayudante del sistema (root) y de las herramientas instaladas.
    let est = if crate::ayudante::disponible() { crate::ayudante::pedir("estado", json!({}), Duration::from_secs(5)).await.ok() } else { None };
    let herr = est.as_ref().map(|v| v["herramientas"].clone()).unwrap_or(Value::Null);
    let formatos: Vec<&str> = ["ext4", "xfs", "btrfs", "exfat"].into_iter().filter(|f| herr[*f] == true).collect();
    // Estado de cada RAID (nivel, sincronizando, degradado…) junto a lo que dice lsblk (formato, montajes, uso).
    if !raids.is_empty() {
        let est = crate::ayudante::pedir("raid_estado", json!({}), Duration::from_secs(20)).await.ok();
        for r in raids.iter_mut() {
            if let Some(x) = est.as_ref().and_then(|v| v["raids"].as_array().and_then(|l| l.iter().find(|x| x["dispositivo"] == r["ruta"]))) {
                r["raid"] = x.clone();
            }
        }
    }
    Ok(Json(json!({
        "discos": discos,
        "raids": raids,
        "mdadm": herr["mdadm"] == true,
        "ayudante": est.is_some(),
        "acciones": est.is_some(),
        "smart": herr["smartctl"] == true,
        "formatos": formatos,
        "base_montajes": crate::ayudante::BASE_MONTAJES,
    })))
}

fn tiene(p: &Value, campo: &str) -> bool {
    p[campo] == true || p["hijos"].as_array().is_some_and(|h| h.iter().any(|x| tiene(x, campo)))
}

/// Uso sumado de lo montado en el disco (particiones y volúmenes dentro de ellas).
fn suma_uso(p: &Value) -> (u64, u64) {
    let mut u = (0, 0);
    if !p["montajes"].as_array().is_none_or(|a| a.is_empty()) {
        u.0 += p["usado"].as_u64().unwrap_or(0);
        u.1 += p["tam_fs"].as_u64().unwrap_or(0);
    }
    for h in p["hijos"].as_array().into_iter().flatten() {
        let x = suma_uso(h);
        u.0 += x.0;
        u.1 += x.1;
    }
    u
}

fn de_ayudante(m: String) -> crate::api::Error {
    let codigo = if m.contains("no está en marcha") || m.contains("tardó") { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::CONFLICT };
    error(codigo, &m)
}

/// Salud SMART de un disco (`nombre` = sda, nvme0n1…).
pub async fn smart(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let ruta = format!("/dev/{nombre}");
    crate::ayudante::pedir("smart", json!({ "ruta": ruta }), Duration::from_secs(60)).await.map(Json).map_err(de_ayudante)
}

#[derive(serde::Deserialize)]
pub struct PedidoMontar {
    ruta: String,
    nombre: String,
    #[serde(default = "si")]
    solo_lectura: bool,
    #[serde(default = "si")]
    al_arrancar: bool,
}
fn si() -> bool {
    true
}

pub async fn montar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedidoMontar>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !crate::ayudante::nombre_montaje_valido(&p.nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre debe tener letras, números, - o _ (hasta 40)"));
    }
    let r = crate::ayudante::pedir("montar", json!({ "ruta": p.ruta, "nombre": p.nombre, "solo_lectura": p.solo_lectura, "al_arrancar": p.al_arrancar }), Duration::from_secs(60)).await.map_err(de_ayudante)?;
    // Si ese disco tenía carpetas compartidas, vuelven a estar en la red.
    if let Err(m) = crate::smb::reaplicar(&e, None).await {
        eprintln!("SMB tras montar: {m}");
    }
    Ok(Json(r))
}

#[derive(serde::Deserialize)]
pub struct PedidoDesmontar {
    punto: String,
}

pub async fn desmontar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedidoDesmontar>) -> R<Json<Value>> {
    admin(&e, &h)?;
    // Primero Samba suelta las carpetas compartidas de ese disco (si no, estaría «en uso»).
    let nombre = p.punto.rsplit('/').next().unwrap_or("").to_string();
    let _ = crate::smb::reaplicar(&e, Some(&nombre)).await;
    let r = crate::ayudante::pedir("desmontar", json!({ "punto": p.punto }), Duration::from_secs(60)).await.map_err(de_ayudante);
    if r.is_err() {
        let _ = crate::smb::reaplicar(&e, None).await;
    }
    r.map(Json)
}

#[derive(serde::Deserialize)]
pub struct PedidoFormatear {
    ruta: String,
    fs: String,
    #[serde(default)]
    etiqueta: String,
    /// Debe ser el nombre del disco o partición (sdb, sdb1…): la persona lo escribe a mano.
    confirmar: String,
    /// Contraseña de quien formatea (doble confirmación, DISENO §5.20).
    contrasena: String,
}

pub async fn formatear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PedidoFormatear>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    if crate::api::bloqueado(&e, dir.ip()) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos: espera unos minutos"));
    }
    let nombre = p.ruta.strip_prefix("/dev/").unwrap_or("");
    if nombre.is_empty() || p.confirmar.trim() != nombre {
        return Err(error(StatusCode::BAD_REQUEST, &format!("Para confirmar escribe exactamente «{nombre}»")));
    }
    let hash: String = e.0.datos.c().query_row("SELECT hash FROM usuarios WHERE id=?1", [u.id], |r| r.get(0)).unwrap_or_default();
    if !crate::api::verificar(&p.contrasena, &hash) {
        crate::api::anotar_fallo(&e, dir.ip());
        return Err(error(StatusCode::FORBIDDEN, "La contraseña no es correcta"));
    }
    eprintln!("{} formatea {} como {} (etiqueta «{}»)", u.usuario, p.ruta, p.fs, p.etiqueta);
    crate::ayudante::pedir("formatear", json!({ "ruta": p.ruta, "fs": p.fs, "etiqueta": p.etiqueta }), Duration::from_secs(900)).await.map(Json).map_err(de_ayudante)
}
