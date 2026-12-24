//! Bóveda de secretos (DISENO §6.1 y §6.2): `<datos>/secretos` (las claves del custodio) en su propio sistema de
//! archivos, una imagen de 128 MB que monta el ayudante (root) al arrancar:
//! - **ext4** con el modo blindado: un sistema de archivos aparte es lo que deja poner una marca de fanotify que vale
//!   por cualquier ruta (guardia.rs).
//! - **LUKS2** con el TPM activo: cifrada con una llave maestra al azar. La llave va cerrada dos veces: con el TPM
//!   (`systemd-creds --with-key=tpm2 --tpm2-pcrs=7`, el estado del arranque seguro; las actualizaciones normales del
//!   kernel no lo cambian) y con la clave de recuperación de 24 palabras (recuperacion.rs). Si el TPM no la entrega al
//!   arrancar (otra placa, BIOS nueva, TPM borrado, disco en otro equipo), Crewdeck arranca **bloqueado** hasta que
//!   alguien escribe las palabras.
//! Sin blindado ni TPM, secretos/ es una carpeta normal (como siempre). El núcleo no nota la diferencia: usa la misma ruta.

use crate::ayudante::orden;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const DIR_IMAGEN: &str = "/var/lib/crewdeck-boveda";
pub const IMAGEN: &str = "/var/lib/crewdeck-boveda/boveda.img";
const DIR_CONF: &str = "/etc/crewdeck/boveda";
const CONF: &str = "/etc/crewdeck/boveda/estado.json";
const CRED: &str = "/etc/crewdeck/boveda/llave.cred";
const SOBRE: &str = "/etc/crewdeck/boveda/recuperacion.json";
const MAPA: &str = "crewdeck-boveda";
const MAPA_NUEVA: &str = "crewdeck-boveda-nueva";
const NOMBRE_CRED: &str = "crewdeck-boveda";
const TAM: &str = "128M";
const TEMPORAL: &str = "/run/crewdeck-boveda-nueva";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tipo {
    Carpeta,
    Ext4,
    Luks,
}

impl Tipo {
    fn nombre(self) -> &'static str {
        match self {
            Tipo::Carpeta => "carpeta",
            Tipo::Ext4 => "ext4",
            Tipo::Luks => "luks",
        }
    }
}

pub fn datos() -> PathBuf {
    std::env::var("CREWDECK_DATOS").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/var/lib/crewdeck"))
}

pub fn punto() -> PathBuf {
    datos().join("secretos")
}

fn conf() -> Value {
    std::fs::read(CONF).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn guardar_conf(v: &Value) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::create_dir_all(DIR_CONF);
    let _ = std::fs::set_permissions(DIR_CONF, std::fs::Permissions::from_mode(0o700));
    let tmp = format!("{CONF}.tmp");
    let _ = std::fs::remove_file(&tmp);
    if std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).and_then(|mut f| f.write_all(&serde_json::to_vec_pretty(v).unwrap_or_default()).and_then(|_| f.sync_all())).is_ok() {
        let _ = std::fs::rename(&tmp, CONF);
    }
}

pub fn tipo() -> Tipo {
    match conf()["tipo"].as_str() {
        Some("ext4") if Path::new(IMAGEN).exists() => Tipo::Ext4,
        Some("luks") if Path::new(IMAGEN).exists() => Tipo::Luks,
        _ => Tipo::Carpeta,
    }
}

fn montado_en(p: &Path) -> bool {
    let p = p.to_string_lossy().to_string();
    std::fs::read_to_string("/proc/mounts").unwrap_or_default().lines().any(|l| l.split_whitespace().nth(1).map(|x| x.replace("\\040", " ")) == Some(p.clone()))
}

pub fn montada() -> bool {
    montado_en(&punto())
}

struct Preparacion {
    id: String,
    modo: String,
    por: String,
    llave: [u8; 32],
    /// Al cambiar la clave: la llave de ahora, que se quita del volumen cuando la nueva ya funciona.
    vieja: Option<[u8; 32]>,
    entropia: [u8; 32],
    posiciones: [usize; 3],
    caduca: Instant,
    fallos: u8,
}

impl Drop for Preparacion {
    fn drop(&mut self) {
        // Que la llave y las palabras no se queden en la memoria más de lo necesario.
        crate::recuperacion::borrar(&mut self.llave);
        crate::recuperacion::borrar(&mut self.entropia);
        if let Some(v) = self.vieja.as_mut() {
            crate::recuperacion::borrar(v);
        }
    }
}

#[derive(Default)]
struct Estado {
    bloqueada: Option<String>,
    /// Con PIN: al arrancar la bóveda espera el PIN del TPM (no es un ataque).
    pide_pin: bool,
    /// Crewdeck está cambiando la bóveda (migrar): desmontarla es normal.
    ocupada: bool,
    preparacion: Option<Preparacion>,
    intentos: Vec<Instant>,
}

static EST: Mutex<Option<Estado>> = Mutex::new(None);

fn est<X>(f: impl FnOnce(&mut Estado) -> X) -> X {
    let mut g = EST.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Estado::default))
}

// ---------- TPM ----------

/// ¿Se puede ofrecer el TPM? `Err` explica por qué no (para la persona).
pub fn tpm_disponible() -> Result<(), String> {
    if !crate::ayudante::hay("systemd-creds") {
        return Err("Este sistema no tiene systemd-creds (hace falta systemd 250 o más nuevo, p. ej. Ubuntu 24.04 o Debian 12)".into());
    }
    if !crate::ayudante::hay("cryptsetup") {
        return Err("Falta cryptsetup (paquete cryptsetup-bin): instálalo con «sudo apt install cryptsetup-bin»".into());
    }
    if !Path::new("/dev/tpmrm0").exists() && !Path::new("/dev/tpm0").exists() {
        return Err("Este equipo no tiene un chip TPM 2.0 (o está apagado en la BIOS)".into());
    }
    // has-tpm2 dice qué partes hay (+) y cuáles faltan (-). «firmware» solo existe con UEFI: con BIOS clásica el TPM
    // también sirve, así que basta con el controlador, el soporte de systemd y las bibliotecas.
    let o = std::process::Command::new("systemd-creds")
        .arg("has-tpm2")
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| "No se pudo comprobar el TPM".to_string())?;
    let txt = String::from_utf8_lossy(&o.stdout);
    let falta: Vec<&str> = ["driver", "system", "libraries"].into_iter().filter(|p| !txt.lines().any(|l| l.trim() == format!("+{p}"))).collect();
    if !falta.is_empty() {
        let libs: Vec<&str> = txt.lines().filter_map(|l| l.trim().strip_prefix("-lib")).map(|l| l.split(".so").next().unwrap_or(l)).collect();
        let que: Vec<String> = falta
            .iter()
            .map(|p| match *p {
                "driver" => "el controlador del TPM en el kernel".to_string(),
                "system" => "soporte de TPM en systemd".to_string(),
                _ => format!("bibliotecas de TPM ({}): instálalas con «sudo apt install tpm2-tools»", libs.iter().map(|l| format!("lib{l}")).collect::<Vec<_>>().join(", ")),
            })
            .collect();
        return Err(format!("El TPM 2.0 no está listo para usarse: falta {}", que.join(", ")));
    }
    Ok(())
}

fn sellar(llave: &[u8; 32]) -> Result<(), String> {
    let _ = std::fs::create_dir_all(DIR_CONF);
    let _ = std::fs::set_permissions(DIR_CONF, std::fs::Permissions::from_mode(0o700));
    let tmp = format!("{CRED}.tmp");
    let _ = std::fs::remove_file(&tmp);
    orden("systemd-creds", &["encrypt", "--with-key=tpm2", "--tpm2-pcrs=7", &format!("--name={NOMBRE_CRED}"), "-", &tmp], Some(&hex::encode(llave)))?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    std::fs::rename(&tmp, CRED).map_err(|e| e.to_string())
}

fn abrir_con_tpm() -> Result<String, String> {
    if !Path::new(CRED).exists() {
        return Err("No está la llave sellada con el TPM".into());
    }
    let s = orden("systemd-creds", &["decrypt", &format!("--name={NOMBRE_CRED}"), CRED, "-"], None)?;
    let s = s.trim().to_string();
    if s.len() != 64 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("El TPM devolvió algo que no es la llave".into());
    }
    Ok(s)
}

// ---------- montar ----------

/// El punto de montaje vacío es de root y sin permisos: si la bóveda no está montada, el núcleo no puede escribir ahí
/// (sus secretos no acaban sin cifrar en el disco de debajo).
fn preparar_punto() -> Result<(), String> {
    let p = punto();
    if !p.exists() {
        std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
    }
    if !montada() {
        if std::fs::read_dir(&p).map(|mut x| x.next().is_some()).unwrap_or(false) {
            return Err(format!("{} no está vacía: no se monta la bóveda encima", p.display()));
        }
        let _ = std::os::unix::fs::chown(&p, Some(0), Some(0));
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000));
    }
    Ok(())
}

fn montar(t: Tipo, llave_hex: Option<&str>) -> Result<(), String> {
    if montada() {
        return Ok(());
    }
    preparar_punto()?;
    let p = punto().to_string_lossy().to_string();
    match t {
        Tipo::Carpeta => return Ok(()),
        Tipo::Ext4 => {
            orden("mount", &["-t", "ext4", "-o", "loop,nodev,nosuid,noexec", IMAGEN, &p], None)?;
        }
        Tipo::Luks => {
            if !Path::new(&format!("/dev/mapper/{MAPA}")).exists() {
                orden("cryptsetup", &["open", "--type", "luks2", "--key-file", "-", IMAGEN, MAPA], llave_hex)?;
            }
            orden("mount", &["-t", "ext4", "-o", "nodev,nosuid,noexec", &format!("/dev/mapper/{MAPA}"), &p], None)?;
        }
    }
    crate::guardia::recargar_marcas();
    Ok(())
}

/// Al arrancar el ayudante, antes que nada: monta la bóveda. Con TPM, si no entrega la llave, queda bloqueada.
pub fn al_arrancar() -> String {
    match tipo() {
        Tipo::Carpeta => "secretos/ es una carpeta normal".into(),
        Tipo::Ext4 => match montar(Tipo::Ext4, None) {
            Ok(()) => "bóveda montada".into(),
            Err(m) => format!("no se pudo montar la bóveda: {m}"),
        },
        Tipo::Luks => {
            if montada() {
                return "bóveda ya abierta".into();
            }
            if con_pin() {
                est(|e| {
                    e.bloqueada = Some("Falta el PIN del TPM: escríbelo en la web para abrir los secretos".into());
                    e.pide_pin = true;
                });
                return "esperando el PIN del TPM".into();
            }
            match abrir_con_tpm().and_then(|k| montar(Tipo::Luks, Some(&k))) {
                Ok(()) => "bóveda abierta con el TPM".into(),
                Err(m) => {
                    let motivo = format!("El TPM no entregó la llave de la bóveda: {m}");
                    est(|e| e.bloqueada = Some(motivo.clone()));
                    crate::guardia::anotar("tpm_negado", true, "Al arrancar, el TPM no entregó la llave de los secretos: Crewdeck está bloqueado hasta que alguien escriba la clave de recuperación", json!({ "motivo": m }), None);
                    motivo
                }
            }
        }
    }
}

/// La bóveda es una sola imagen pequeña para todos: un agente que la llene dejaría sin escribir secretos al núcleo y a
/// los demás. Los bloques reservados de ext4 quedan para el usuario crewdeck (el núcleo), no para los agentes, y se
/// avisa al pasar del 80 %.
pub fn vigilar_espacio() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static RESERVA: AtomicU64 = AtomicU64::new(0);
    static AVISADO: AtomicBool = AtomicBool::new(false);
    if tipo() == Tipo::Carpeta || !montada() {
        return;
    }
    let p = punto();
    let Some(dev) = std::fs::read_to_string("/proc/self/mountinfo").ok().and_then(|m| {
        m.lines().find(|l| l.split_whitespace().nth(4) == Some(p.to_str().unwrap_or("-"))).and_then(|l| l.split(" - ").nth(1)?.split_whitespace().nth(1).map(String::from))
    }) else {
        return;
    };
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    dev.hash(&mut h);
    let marca = h.finish() | 1;
    if RESERVA.swap(marca, Ordering::Relaxed) != marca {
        let (uid, _) = uid_gid();
        let _ = orden("tune2fs", &["-m", "10", "-u", &uid.to_string(), &dev], None);
    }
    let (Some(t), Some(l)) = crate::archivos::espacio(&p) else { return };
    let usado = if t > 0 { 100 - l * 100 / t } else { 0 };
    if usado >= 80 {
        if !AVISADO.swap(true, Ordering::Relaxed) {
            crate::guardia::anotar("boveda_llena", true, &format!("La bóveda de secretos está al {usado} %: si se llena, no se podrán guardar contraseñas ni cuentas de agentes (¿un agente escribió algo grande en su cuenta?)"), json!({ "usado": usado }), Some("boveda_llena".into()));
        }
    } else if usado < 70 {
        AVISADO.store(false, Ordering::Relaxed);
    }
}

/// Con el blindado: si la bóveda se desmontó sin pasar por Crewdeck, es un aviso grave y se vuelve a montar.
pub fn vigilar_montaje() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static AVISADO: AtomicBool = AtomicBool::new(false);
    if tipo() == Tipo::Carpeta || est(|e| e.bloqueada.is_some() || e.ocupada) || montada() {
        AVISADO.store(false, Ordering::Relaxed);
        return;
    }
    if !AVISADO.swap(true, Ordering::Relaxed) {
        crate::guardia::anotar("boveda_desmontada", true, "Alguien desmontó la bóveda de secretos sin pasar por Crewdeck: se vuelve a montar", Value::Null, Some("desmontada".into()));
    }
    let r = match tipo() {
        Tipo::Luks if Path::new(&format!("/dev/mapper/{MAPA}")).exists() => montar(Tipo::Luks, None),
        Tipo::Luks if con_pin() => Err("con PIN".into()),
        Tipo::Luks => abrir_con_tpm().and_then(|k| montar(Tipo::Luks, Some(&k))),
        t => montar(t, None),
    };
    if r.is_ok() {
        AVISADO.store(false, Ordering::Relaxed);
    }
}

/// Archivos que dan acceso en crudo a la bóveda: la imagen y su dispositivo loop/dm. El guardia los protege.
pub fn archivos_crudos() -> Vec<PathBuf> {
    let mut v = vec![];
    if Path::new(IMAGEN).exists() {
        v.push(PathBuf::from(IMAGEN));
    }
    for x in std::fs::read_dir("/sys/block").into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        if n.starts_with("loop") {
            let b = std::fs::read_to_string(x.path().join("loop/backing_file")).unwrap_or_default();
            if b.trim() == IMAGEN {
                v.push(PathBuf::from(format!("/dev/{n}")));
            }
        }
        if n.starts_with("dm-") && std::fs::read_to_string(x.path().join("dm/name")).unwrap_or_default().trim() == MAPA {
            v.push(PathBuf::from(format!("/dev/{n}")));
            v.push(PathBuf::from(format!("/dev/mapper/{MAPA}")));
        }
    }
    v
}

/// Escribe ceros encima antes de borrar (lo que se pueda: en SSD o con el diario del sistema de archivos puede quedar
/// una copia; por eso la bóveda cifrada es lo que de verdad protege).
fn borrar_con_ceros(p: &Path) {
    use std::io::Write;
    let Ok(m) = std::fs::symlink_metadata(p) else { return };
    if m.is_dir() {
        for x in std::fs::read_dir(p).into_iter().flatten().flatten() {
            borrar_con_ceros(&x.path());
        }
        let _ = std::fs::remove_dir(p);
    } else {
        if m.is_file() {
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(p) {
                let cero = vec![0u8; 1 << 20];
                let mut falta = m.len();
                while falta > 0 {
                    let n = falta.min(cero.len() as u64) as usize;
                    if f.write_all(&cero[..n]).is_err() {
                        break;
                    }
                    falta -= n as u64;
                }
                let _ = f.sync_all();
            }
        }
        let _ = std::fs::remove_file(p);
    }
}

// ---------- Cuentas de los agentes (secretos/agentes/<id>) ----------

const DOCKER: &str = "unix:///var/run/docker.sock";

/// Prepara la cuenta del agente en la bóveda: `secretos/agentes/` (root, 0711: nadie la lista) y `<id>/` (del usuario
/// de los agentes, 0700), sin seguir enlaces. Si su contenedor ya la montaba por un ancla vieja (la bóveda se montó
/// después que Docker, se desbloqueó o se rehízo), se vuelve a anclar y se reinicia el contenedor.
pub fn cuenta_agente(id: i64) -> Result<Value, String> {
    if id <= 0 {
        return Err("Agente no válido".into());
    }
    if est(|e| e.bloqueada.is_some()) || (tipo() != Tipo::Carpeta && !montada()) {
        return Err("Los secretos están bloqueados: la cuenta del agente no se puede abrir hasta escribir la clave de recuperación".into());
    }
    let p = punto();
    if !p.is_dir() {
        let (uid, gid) = uid_gid();
        std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
        let _ = std::os::unix::fs::chown(&p, Some(uid), Some(gid));
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700));
    }
    let base = crate::portero::carpeta_sin_enlaces(&p, "agentes", 0, 0, 0o711)?;
    let u = crate::agentes::UID_AGENTE;
    let d = crate::portero::carpeta_sin_enlaces(&base, &id.to_string(), u, u, 0o700)?;
    let real = crate::portero::resolver(&d.to_string_lossy()).unwrap_or(d.clone());
    let reanclada = crate::portero::reanclar(&real)?;
    let c = crate::agentes::contenedor(id);
    let mut reiniciado = false;
    if orden("docker", &["-H", DOCKER, "inspect", "-f", "{{.State.Running}}", &c], None).is_ok_and(|x| x.trim() == "true") {
        // Docker arranca los contenedores en segundo plano y puede hacerlo antes o después de volver a anclar: se mira
        // qué ve el contenedor (dispositivo e inodo de su carpeta de cuenta) y, si no es su carpeta de la bóveda, se reinicia.
        let ve = orden("docker", &["-H", DOCKER, "exec", &c, "stat", "-c", "%d:%i", crate::agentes::CUENTA], None).ok().map(|x| x.trim().to_string());
        let real_m = std::fs::metadata(&real).map_err(|e| e.to_string())?;
        let esperado = { use std::os::unix::fs::MetadataExt; format!("{}:{}", real_m.dev(), real_m.ino()) };
        if reanclada || ve.as_deref() != Some(esperado.as_str()) {
            orden("docker", &["-H", DOCKER, "restart", "-t", "5", &c], None)?;
            reiniciado = true;
        }
    }
    Ok(json!({ "carpeta": d, "reanclada": reanclada, "reiniciado": reiniciado }))
}

/// Agente borrado: su cuenta, borrada con ceros, y su ancla fuera.
pub fn cuenta_agente_borrar(id: i64) -> Result<Value, String> {
    if id <= 0 {
        return Err("Agente no válido".into());
    }
    let d = punto().join("agentes").join(id.to_string());
    crate::portero::quitar_ancla(&crate::portero::resolver(&d.to_string_lossy()).unwrap_or(d.clone()));
    if std::fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir()) {
        borrar_con_ceros(&d);
    }
    Ok(json!({ "borrada": true }))
}

/// Antes de cambiar la bóveda de sitio (migrar): para los contenedores de los agentes que están en marcha y suelta las
/// anclas de sus cuentas, para que nadie escriba en la vieja mientras se copia y no la sujete montada después.
fn soltar_cuentas() -> Vec<String> {
    let enmarcha: Vec<String> = orden("docker", &["-H", DOCKER, "ps", "-q", "--filter", "label=crewdeck.agente=1"], None).unwrap_or_default().lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    for c in &enmarcha {
        let _ = orden("docker", &["-H", DOCKER, "stop", "-t", "10", c], None);
    }
    let real = crate::portero::resolver(&punto().to_string_lossy()).unwrap_or_else(punto);
    crate::portero::soltar_anclas_bajo(&real);
    enmarcha
}

/// Tras migrar: las anclas de las cuentas, a la bóveda nueva, y los agentes que estaban en marcha, otra vez en marcha.
fn retomar_cuentas(enmarcha: &[String]) {
    let real = crate::portero::resolver(&punto().to_string_lossy()).unwrap_or_else(punto);
    crate::portero::reanclar_bajo(&real);
    for c in enmarcha {
        let _ = orden("docker", &["-H", DOCKER, "start", c], None);
    }
}

fn uid_gid() -> (u32, u32) {
    (crate::ayudante::id_de("/etc/passwd", "crewdeck").unwrap_or(0), crate::ayudante::id_de("/etc/group", "crewdeck").unwrap_or(0))
}

/// Pasa secretos/ de lo que sea ahora (carpeta, ext4 o LUKS) a `destino`, copiando todo (con dueños y permisos). Los
/// agentes se paran mientras tanto (sus cuentas viven aquí) y vuelven al terminar, también si algo falla.
fn migrar(destino: Tipo, llave: Option<&[u8; 32]>) -> Result<(), String> {
    est(|e| e.ocupada = true);
    crate::guardia::soltar_boveda();
    let parados = soltar_cuentas();
    let r = migrar_sin_agentes(destino, llave);
    retomar_cuentas(&parados);
    est(|e| e.ocupada = false);
    r
}

fn migrar_sin_agentes(destino: Tipo, llave: Option<&[u8; 32]>) -> Result<(), String> {
    let origen = tipo();
    let p = punto();
    let datos = datos();
    let (uid, gid) = uid_gid();
    if origen != Tipo::Carpeta && !montada() {
        return Err("La bóveda no está abierta".into());
    }
    if !p.exists() {
        std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
        let _ = std::os::unix::fs::chown(&p, Some(uid), Some(gid));
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700));
    }
    let nuevo = format!("{IMAGEN}.nuevo");
    let carpeta_nueva = datos.join(".secretos-nuevo");
    let hex_llave = llave.map(hex::encode);
    // 1. Lo nuevo, al lado, y la copia.
    if destino == Tipo::Carpeta {
        let _ = std::fs::remove_dir_all(&carpeta_nueva);
        std::fs::create_dir(&carpeta_nueva).map_err(|e| e.to_string())?;
        let _ = std::os::unix::fs::chown(&carpeta_nueva, Some(uid), Some(gid));
        let _ = std::fs::set_permissions(&carpeta_nueva, std::fs::Permissions::from_mode(0o700));
        orden("cp", &["-a", &format!("{}/.", p.display()), &carpeta_nueva.to_string_lossy()], None)?;
    } else {
        std::fs::create_dir_all(DIR_IMAGEN).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(DIR_IMAGEN, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::remove_file(&nuevo);
        let _ = std::fs::create_dir_all(TEMPORAL);
        orden("truncate", &["-s", TAM, &nuevo], None)?;
        let _ = std::fs::set_permissions(&nuevo, std::fs::Permissions::from_mode(0o600));
        let deshacer = |m: String| -> String {
            let _ = orden("umount", &[TEMPORAL], None);
            if Path::new(&format!("/dev/mapper/{MAPA_NUEVA}")).exists() {
                let _ = orden("cryptsetup", &["close", MAPA_NUEVA], None);
            }
            let _ = std::fs::remove_file(&nuevo);
            m
        };
        let dueno = format!("root_owner={uid}:{gid}");
        let r = (|| -> Result<(), String> {
            if destino == Tipo::Luks {
                let k = hex_llave.as_deref().ok_or("Falta la llave")?;
                orden("cryptsetup", &["luksFormat", "--batch-mode", "--type", "luks2", "--pbkdf", "pbkdf2", "--pbkdf-force-iterations", "1000", "--label", "crewdeck-boveda", "--key-file", "-", &nuevo], Some(k))?;
                orden("cryptsetup", &["open", "--type", "luks2", "--key-file", "-", &nuevo, MAPA_NUEVA], Some(k))?;
                let dev = format!("/dev/mapper/{MAPA_NUEVA}");
                orden("mkfs.ext4", &["-q", "-F", "-L", "crewdeck-secretos", "-E", &dueno, &dev], None)?;
                orden("mount", &["-t", "ext4", "-o", "nodev,nosuid,noexec", &dev, TEMPORAL], None)?;
            } else {
                orden("mkfs.ext4", &["-q", "-F", "-L", "crewdeck-secretos", "-E", &dueno, &nuevo], None)?;
                orden("mount", &["-t", "ext4", "-o", "loop,nodev,nosuid,noexec", &nuevo, TEMPORAL], None)?;
            }
            let _ = std::fs::remove_dir(Path::new(TEMPORAL).join("lost+found"));
            let _ = std::fs::set_permissions(TEMPORAL, std::fs::Permissions::from_mode(0o700));
            orden("cp", &["-a", &format!("{}/.", p.display()), &format!("{TEMPORAL}/")], None)?;
            orden("sync", &[], None)?;
            orden("umount", &[TEMPORAL], None)?;
            if destino == Tipo::Luks {
                orden("cryptsetup", &["close", MAPA_NUEVA], None)?;
            }
            Ok(())
        })();
        r.map_err(deshacer)?;
    }
    // 2. Quitar lo de antes.
    let anterior = datos.join(".secretos-anterior");
    if montada() {
        orden("umount", &[&p.to_string_lossy()], None).map_err(|m| format!("No se pudo desmontar la bóveda vieja: {m}"))?;
        if origen == Tipo::Luks {
            let _ = orden("cryptsetup", &["close", MAPA], None);
        }
    } else if origen == Tipo::Carpeta && p.exists() {
        let _ = std::fs::remove_dir_all(&anterior);
        std::fs::rename(&p, &anterior).map_err(|e| e.to_string())?;
    }
    // 3. Poner lo nuevo.
    if destino == Tipo::Carpeta {
        if p.exists() {
            let _ = std::fs::remove_dir(&p);
        }
        std::fs::rename(&carpeta_nueva, &p).map_err(|e| e.to_string())?;
        if origen != Tipo::Carpeta {
            borrar_con_ceros(Path::new(IMAGEN));
        }
    } else {
        if origen != Tipo::Carpeta {
            borrar_con_ceros(Path::new(IMAGEN));
        }
        std::fs::rename(&nuevo, IMAGEN).map_err(|e| e.to_string())?;
        let mut c = conf();
        c["tipo"] = json!(destino.nombre());
        guardar_conf(&c);
        montar(destino, hex_llave.as_deref())?;
    }
    if anterior.exists() {
        borrar_con_ceros(&anterior);
    }
    let mut c = conf();
    c["tipo"] = json!(destino.nombre());
    c["cambiada"] = json!(crate::datos::ahora());
    guardar_conf(&c);
    crate::guardia::recargar_marcas();
    Ok(())
}

/// Para el modo blindado: secretos/ en su propio sistema de archivos (si ya lo está, ext4 o LUKS, no hace nada).
pub fn asegurar_imagen() -> Result<(), String> {
    match tipo() {
        Tipo::Carpeta => migrar(Tipo::Ext4, None),
        _ if est(|e| e.bloqueada.is_some()) => Err("La bóveda está bloqueada: primero escribe la clave de recuperación".into()),
        _ => Ok(()),
    }
}

// ---------- TPM: activar, regenerar, desactivar, desbloquear ----------

pub fn estado() -> Value {
    let c = conf();
    let t = tipo();
    let disp = tpm_disponible();
    json!({
        "tipo": t.nombre(),
        "montada": montada(),
        "tpm": t == Tipo::Luks,
        "bloqueada": est(|e| e.bloqueada.clone()),
        "tpm_disponible": disp.is_ok(),
        "tpm_motivo": disp.err(),
        "sellada": Path::new(CRED).exists(),
        "clave_desde": c["clave_desde"],
        "activado": c["tpm_desde"],
        "resellar_fallo": c["resellar_fallo"],
        "pin": c["pin"] == true,
        "pide_pin": est(|e| e.pide_pin),
        "arranque_seguro": arranque_seguro(),
        // Con qué comprueba el TPM que es el mismo equipo y el mismo arranque (DISENO §6.2).
        "politica": if c["pin"] == true { "PCR 7 + PIN" } else { "PCR 7" },
    })
}

fn id_nuevo() -> String {
    use rand::RngCore;
    let mut b = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

/// Paso 1 (activar o cambiar la clave): genera la llave (o la saca del TPM) y las 24 palabras, y elige 3 posiciones
/// para confirmar. Las palabras salen una sola vez; si no se confirma en 15 min, se olvidan.
pub fn preparar(modo: &str, por: &str) -> Result<Value, String> {
    use rand::seq::index::sample;
    let llave: [u8; 32] = match modo {
        "activar" => {
            tpm_disponible()?;
            if tipo() == Tipo::Luks {
                return Err("El TPM ya está activado".into());
            }
            if est(|e| e.bloqueada.is_some()) {
                return Err("La bóveda está bloqueada".into());
            }
            crate::recuperacion::entropia_nueva()
        }
        "regenerar" => {
            if tipo() != Tipo::Luks || !montada() {
                return Err("El TPM no está activado".into());
            }
            if con_pin() {
                return Err("Con el PIN del TPM puesto, quítalo antes para cambiar la clave de recuperación (después vuelve a ponerlo)".into());
            }
            // La llave de ahora (del TPM) solo sirve para autorizar la nueva: al confirmar se quita del volumen, así
            // que las palabras y el sobre de antes dejan de abrir nada.
            crate::recuperacion::entropia_nueva()
        }
        _ => return Err("Modo no válido".into()),
    };
    let vieja: Option<[u8; 32]> = if modo == "regenerar" {
        let h = abrir_con_tpm().map_err(|m| format!("Para cambiar la clave, el TPM tiene que entregar la llave: {m}"))?;
        let v = hex::decode(h).map_err(|_| "Llave no válida".to_string())?;
        Some(v.try_into().map_err(|_| "Llave no válida".to_string())?)
    } else {
        None
    };
    let entropia = crate::recuperacion::entropia_nueva();
    let palabras = crate::recuperacion::a_palabras(&entropia);
    let mut pos: Vec<usize> = sample(&mut rand::rngs::OsRng, 24, 3).into_vec();
    pos.sort();
    let id = id_nuevo();
    let p = Preparacion { id: id.clone(), modo: modo.into(), por: por.into(), llave, vieja, entropia, posiciones: [pos[0], pos[1], pos[2]], caduca: Instant::now() + Duration::from_secs(900), fallos: 0 };
    est(|e| e.preparacion = Some(p));
    Ok(json!({ "id": id, "modo": modo, "palabras": palabras, "confirmar": pos.iter().map(|x| x + 1).collect::<Vec<_>>() }))
}

/// Paso 2: las 3 palabras pedidas. Solo entonces se activa (o se cambia la clave).
pub fn confirmar(id: &str, respuestas: &Value) -> Result<Value, String> {
    let p = est(|e| -> Result<Preparacion, String> {
        let r = match e.preparacion.as_mut().filter(|p| p.id == id && p.caduca > Instant::now()) {
            None => return Err("Esa preparación caducó o no existe: empieza otra vez".into()),
            Some(p) => {
                let palabras = crate::recuperacion::a_palabras(&p.entropia);
                match p.posiciones.iter().copied().find(|&i| !crate::recuperacion::misma_palabra(respuestas[(i + 1).to_string()].as_str().unwrap_or(""), palabras[i])) {
                    None => Ok(()),
                    Some(i) => {
                        p.fallos += 1;
                        Err((i, p.fallos))
                    }
                }
            }
        };
        match r {
            Ok(()) => e.preparacion.take().ok_or_else(|| "Esa preparación caducó".to_string()),
            Err((_, f)) if f >= 5 => {
                e.preparacion = None;
                Err("Demasiados intentos: empieza otra vez (las palabras de antes ya no sirven)".into())
            }
            Err((i, _)) => Err(format!("La palabra {} no coincide: revisa lo que apuntaste", i + 1)),
        }
    })?;
    let sobre = crate::recuperacion::envolver(&p.llave, &p.entropia);
    match p.modo.as_str() {
        "activar" => {
            // Primero el TPM y el sobre: si algo falla aquí, nada ha cambiado.
            sellar(&p.llave)?;
            escribir_sobre(&sobre)?;
            if let Err(m) = migrar(Tipo::Luks, Some(&p.llave)) {
                let _ = std::fs::remove_file(CRED);
                let _ = std::fs::remove_file(SOBRE);
                return Err(format!("No se pudo crear la bóveda cifrada: {m}"));
            }
            let mut c = conf();
            c["tpm_desde"] = json!(crate::datos::ahora());
            c["clave_desde"] = json!(crate::datos::ahora());
            guardar_conf(&c);
            crate::guardia::anotar("tpm_activado", false, &format!("Se activó el TPM para los secretos (lo activó {})", p.por), Value::Null, None);
        }
        _ => {
            let vieja = p.vieja.ok_or("Falta la llave de ahora")?;
            rotar(&vieja, &p.llave, &sobre)?;
            let mut c = conf();
            c["clave_desde"] = json!(crate::datos::ahora());
            guardar_conf(&c);
            crate::guardia::anotar("clave_regenerada", true, &format!("Se cambió la clave de recuperación y la llave del TPM (la cambió {}); las anteriores ya no abren nada", p.por), Value::Null, None);
        }
    }
    Ok(estado())
}

/// Archivo con una llave (en /run: memoria, nunca en el disco), para cryptsetup y systemd-cryptenroll. Se borra al
/// soltarlo.
struct ArchivoLlave(PathBuf);

impl ArchivoLlave {
    fn nuevo(nombre: &str, llave: &[u8; 32]) -> Result<ArchivoLlave, String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let d = Path::new("/run/crewdeck-boveda-llaves");
        let _ = std::fs::create_dir_all(d);
        let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
        let p = d.join(nombre);
        let _ = std::fs::remove_file(&p);
        let mut h = hex::encode(llave);
        let r = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p).and_then(|mut f| f.write_all(h.as_bytes()));
        crate::recuperacion::borrar_texto(&mut h);
        r.map_err(|e| e.to_string())?;
        Ok(ArchivoLlave(p))
    }
    fn ruta(&self) -> &str {
        self.0.to_str().unwrap_or("")
    }
}

impl Drop for ArchivoLlave {
    fn drop(&mut self) {
        borrar_con_ceros(&self.0);
    }
}

/// Cambia la llave del volumen: añade la nueva, la sella con el TPM, guarda el sobre nuevo y quita la vieja. Si algo
/// falla antes de quitar la vieja, se deshace (la vieja sigue sirviendo).
fn rotar(vieja: &[u8; 32], nueva: &[u8; 32], sobre: &Value) -> Result<(), String> {
    let fv = ArchivoLlave::nuevo("vieja", vieja)?;
    let fn_ = ArchivoLlave::nuevo("nueva", nueva)?;
    orden("cryptsetup", &["luksAddKey", "--batch-mode", "--key-file", fv.ruta(), IMAGEN, fn_.ruta()], None)?;
    let deshacer = |m: String| {
        let _ = orden("cryptsetup", &["luksRemoveKey", "--batch-mode", IMAGEN, fn_.ruta()], None);
        let _ = sellar(vieja);
        m
    };
    sellar(nueva).map_err(deshacer)?;
    escribir_sobre(sobre).map_err(deshacer)?;
    orden("cryptsetup", &["luksRemoveKey", "--batch-mode", IMAGEN, fv.ruta()], None).map_err(|m| format!("La llave nueva ya funciona, pero no se pudo quitar la vieja: {m}"))?;
    Ok(())
}

// ---------- PIN del TPM ----------

fn con_pin() -> bool {
    conf()["pin"] == true
}

fn validar_pin(pin: &str) -> Result<(), String> {
    let n = pin.chars().count();
    if !(6..=64).contains(&n) || pin.contains(['\n', '\r', '\0']) {
        return Err("El PIN tiene que tener entre 6 y 64 caracteres".into());
    }
    Ok(())
}

/// systemd-cryptenroll con el PIN nuevo en NEWPIN (su único modo sin terminal; el proceso es hijo del ayudante, así que
/// nadie más puede leer su entorno con el blindado).
fn cryptenroll(args: &[&str], pin: Option<&str>) -> Result<(), String> {
    let mut c = std::process::Command::new("systemd-cryptenroll");
    c.args(args).env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").env("LANG", "C").stdin(std::process::Stdio::null());
    if let Some(p) = pin {
        c.env("NEWPIN", p);
    }
    let o = c.output().map_err(|_| "No está instalado: systemd-cryptenroll".to_string())?;
    if o.status.success() {
        Ok(())
    } else {
        let e = String::from_utf8_lossy(&o.stderr);
        Err(format!("systemd-cryptenroll falló: {}", e.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("sin detalle")))
    }
}

/// ¿Arranque seguro (Secure Boot) encendido? Sin él, el PCR 7 apenas protege: cualquiera que arranque otro sistema en
/// este equipo puede pedir la llave al TPM (por eso existe el PIN).
pub fn arranque_seguro() -> Option<bool> {
    let b = std::fs::read("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-e7e5d8d3c15d").ok()?;
    b.get(4).map(|x| *x == 1)
}

/// Pone un PIN al TPM: la llave queda en el volumen como una ficha TPM2+PIN (el TPM se bloquea tras varios intentos
/// fallidos) y se borra la llave sellada sin PIN. Al arrancar, Crewdeck espera el PIN.
pub fn poner_pin(pin: &str, por: &str) -> Result<Value, String> {
    validar_pin(pin)?;
    if tipo() != Tipo::Luks || !montada() {
        return Err("Primero activa el TPM para los secretos".into());
    }
    if con_pin() {
        return Err("El TPM ya tiene PIN".into());
    }
    if !crate::ayudante::hay("systemd-cryptenroll") {
        return Err("Este sistema no tiene systemd-cryptenroll (hace falta systemd 251 o más nuevo)".into());
    }
    let mut h = abrir_con_tpm()?;
    let v = hex::decode(&h).map_err(|_| "Llave no válida".to_string());
    crate::recuperacion::borrar_texto(&mut h);
    let mut llave: [u8; 32] = v?.try_into().map_err(|_| "Llave no válida".to_string())?;
    let f = ArchivoLlave::nuevo("pin", &llave);
    crate::recuperacion::borrar(&mut llave);
    let f = f?;
    cryptenroll(&[&format!("--unlock-key-file={}", f.ruta()), "--tpm2-device=auto", "--tpm2-pcrs=7", "--tpm2-with-pin=yes", "--wipe-slot=tpm2", IMAGEN], Some(pin))?;
    drop(f);
    borrar_con_ceros(Path::new(CRED));
    let mut c = conf();
    c["pin"] = json!(true);
    c["pin_desde"] = json!(crate::datos::ahora());
    guardar_conf(&c);
    crate::guardia::anotar("tpm_pin", false, &format!("Se puso un PIN al TPM de los secretos (lo puso {por}): al arrancar, Crewdeck esperará el PIN"), Value::Null, None);
    Ok(estado())
}

/// Quita el PIN: hace falta la clave de recuperación (la llave solo la tiene el sobre). Vuelve a sellarla con el TPM.
pub fn quitar_pin(palabras: &str, por: &str) -> Result<Value, String> {
    intento()?;
    if !con_pin() {
        return Err("El TPM no tiene PIN".into());
    }
    let mut llave = llave_de_palabras(palabras)?;
    let r = (|| {
        tpm_disponible()?;
        sellar(&llave)?;
        let f = ArchivoLlave::nuevo("pin", &llave)?;
        cryptenroll(&[&format!("--unlock-key-file={}", f.ruta()), "--wipe-slot=tpm2", IMAGEN], None)
    })();
    crate::recuperacion::borrar(&mut llave);
    r?;
    let mut c = conf();
    if let Some(m) = c.as_object_mut() {
        m.remove("pin");
        m.remove("pin_desde");
    }
    guardar_conf(&c);
    crate::guardia::anotar("tpm_pin", true, &format!("Se quitó el PIN del TPM de los secretos (lo quitó {por})"), Value::Null, None);
    Ok(estado())
}

/// Al arrancar con PIN: abre el volumen con la ficha TPM2+PIN (el PIN por la entrada estándar, nunca en el entorno ni
/// en la línea de órdenes).
pub fn abrir_con_pin(pin: &str) -> Result<Value, String> {
    intento()?;
    validar_pin(pin)?;
    if tipo() != Tipo::Luks || !con_pin() {
        return Err("Los secretos no tienen PIN".into());
    }
    if !montada() {
        if !Path::new(&format!("/dev/mapper/{MAPA}")).exists() {
            orden("cryptsetup", &["open", "--token-only", "--token-type", "systemd-tpm2", IMAGEN, MAPA], Some(pin))
                .map_err(|_| "El TPM no aceptó el PIN (o no es el mismo equipo). Tras varios fallos el TPM se bloquea un rato.".to_string())?;
        }
        montar(Tipo::Luks, None)?;
    }
    est(|e| {
        e.bloqueada = None;
        e.pide_pin = false;
        e.intentos.clear();
    });
    crate::guardia::anotar("desbloqueada", false, "Se abrieron los secretos con el PIN del TPM", Value::Null, None);
    Ok(estado())
}

/// Límite de intentos (PIN y palabras): 10 cada 15 min.
fn intento() -> Result<(), String> {
    let ahora = Instant::now();
    est(|e| {
        e.intentos.retain(|t| ahora.duration_since(*t) < Duration::from_secs(900));
        if e.intentos.len() >= 10 {
            return Err("Demasiados intentos. Espera 15 minutos.".to_string());
        }
        e.intentos.push(ahora);
        Ok(())
    })
}

fn llave_de_palabras(palabras: &str) -> Result<[u8; 32], String> {
    let entropia = crate::recuperacion::de_palabras(palabras)?;
    let sobre: Value = std::fs::read(SOBRE).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or("No está el sobre de la clave de recuperación (/etc/crewdeck/boveda/recuperacion.json)")?;
    crate::recuperacion::desenvolver(&sobre, &entropia)
}

fn escribir_sobre(v: &Value) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::create_dir_all(DIR_CONF);
    let _ = std::fs::set_permissions(DIR_CONF, std::fs::Permissions::from_mode(0o700));
    let tmp = format!("{SOBRE}.tmp");
    let _ = std::fs::remove_file(&tmp);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(&serde_json::to_vec_pretty(v).unwrap_or_default()).and_then(|_| f.sync_all()))
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, SOBRE).map_err(|e| e.to_string())
}

/// Quita el TPM: los secretos vuelven a una imagen ext4 (si el blindado sigue activo) o a una carpeta normal.
pub fn desactivar(por: &str) -> Result<Value, String> {
    if tipo() != Tipo::Luks {
        return Err("El TPM no está activado".into());
    }
    if !montada() {
        return Err("La bóveda está bloqueada: primero escribe la clave de recuperación".into());
    }
    let destino = if crate::guardia::activo() { Tipo::Ext4 } else { Tipo::Carpeta };
    migrar(destino, None)?;
    borrar_con_ceros(Path::new(CRED));
    borrar_con_ceros(Path::new(SOBRE));
    let mut c = conf();
    for k in ["tpm_desde", "clave_desde", "resellar_fallo", "pin", "pin_desde"] {
        if let Some(m) = c.as_object_mut() {
            m.remove(k);
        }
    }
    guardar_conf(&c);
    crate::guardia::anotar("tpm_desactivado", true, &format!("Se desactivó el TPM de los secretos (lo desactivó {por})"), Value::Null, None);
    Ok(estado())
}

/// Modo bloqueado: con las 24 palabras se abre la bóveda y se vuelve a sellar con el TPM de ahora (otra placa, BIOS…).
pub fn desbloquear(palabras: &str) -> Result<Value, String> {
    intento()?;
    if tipo() != Tipo::Luks {
        return Err("Los secretos no están cifrados con el TPM".into());
    }
    let mut llave = llave_de_palabras(palabras)?;
    let mut h = hex::encode(llave);
    let r = montar(Tipo::Luks, Some(&h));
    crate::recuperacion::borrar_texto(&mut h);
    if let Err(m) = r {
        crate::recuperacion::borrar(&mut llave);
        return Err(m);
    }
    est(|e| {
        e.bloqueada = None;
        e.pide_pin = false;
        e.intentos.clear();
    });
    let mut c = conf();
    if con_pin() {
        // Con PIN no se sella sin él: la ficha TPM2+PIN sigue en el volumen (si el TPM cambió, quita el PIN y ponlo).
        crate::guardia::anotar("desbloqueada", true, "Se abrieron los secretos con la clave de recuperación (el PIN del TPM sigue puesto)", Value::Null, None);
    } else {
        match tpm_disponible().and_then(|_| sellar(&llave)) {
            Ok(()) => {
                if let Some(m) = c.as_object_mut() {
                    m.remove("resellar_fallo");
                }
                crate::guardia::anotar("desbloqueada", true, "Se abrieron los secretos con la clave de recuperación y se volvieron a sellar con el TPM de este equipo", Value::Null, None);
            }
            Err(m) => {
                c["resellar_fallo"] = json!(m);
                crate::guardia::anotar("desbloqueada", true, &format!("Se abrieron los secretos con la clave de recuperación, pero no se pudieron volver a sellar con el TPM ({m}): al reiniciar volverá a pedir la clave"), Value::Null, None);
            }
        }
    }
    crate::recuperacion::borrar(&mut llave);
    guardar_conf(&c);
    Ok(estado())
}

/// Sin clave de recuperación: se descarta la bóveda cifrada (sus secretos se pierden) y secretos/ empieza vacía, para
/// restaurar un respaldo cifrado de Crewdeck. Los archivos, carpetas y contenedores no se tocan.
pub fn descartar(por: &str) -> Result<Value, String> {
    if tipo() != Tipo::Luks {
        return Err("Los secretos no están cifrados con el TPM".into());
    }
    if montada() {
        return Err("Los secretos están abiertos: no hace falta descartarlos".into());
    }
    if Path::new(&format!("/dev/mapper/{MAPA}")).exists() {
        let _ = orden("cryptsetup", &["close", MAPA], None);
    }
    borrar_con_ceros(Path::new(IMAGEN));
    borrar_con_ceros(Path::new(CRED));
    borrar_con_ceros(Path::new(SOBRE));
    let mut c = conf();
    c["tipo"] = json!("carpeta");
    for k in ["tpm_desde", "clave_desde", "resellar_fallo", "pin", "pin_desde"] {
        if let Some(m) = c.as_object_mut() {
            m.remove(k);
        }
    }
    guardar_conf(&c);
    let p = punto();
    let (uid, gid) = uid_gid();
    let _ = std::fs::remove_dir(&p);
    std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
    let _ = std::os::unix::fs::chown(&p, Some(uid), Some(gid));
    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700));
    est(|e| e.bloqueada = None);
    crate::guardia::anotar("boveda_descartada", true, &format!("Se descartaron los secretos cifrados sin la clave de recuperación (lo hizo {por}): hay que restaurar un respaldo o volver a escribirlos"), Value::Null, None);
    if crate::guardia::activo() {
        migrar(Tipo::Ext4, None)?;
    }
    Ok(estado())
}
