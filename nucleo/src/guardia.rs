//! Modo blindado (DISENO §6.1): con el equipo encendido, a root y sudo se les niega abrir los archivos de Crewdeck, y lo
//! que lo intente queda avisado. Lo hace el ayudante (root) con fanotify en modo «permiso»: el kernel le pregunta antes
//! de cada apertura de un archivo protegido y él responde sí o no según **quién** abre (el grupo de procesos de
//! crewdeck.service o del propio ayudante, y sus hijos), nunca según la ruta (que root podría cambiar con otro montaje).
//!
//! Qué se protege y cómo (marcas que siguen al **inodo** o al **sistema de archivos**, no a la ruta):
//! - `secretos/` vive en su propio sistema de archivos (la bóveda: una imagen ext4, o LUKS si el TPM está activo) y lleva
//!   una marca de sistema de archivos: vale por cualquier ruta, montaje «bind» o espacio de montajes. La imagen y su
//!   dispositivo (loop/dm) llevan marca propia: no se pueden leer en crudo ni volver a montar.
//! - Los archivos sueltos de la carpeta de datos (base de datos…), las subcarpetas con claves (git-hogar, respaldos…),
//!   `/etc/crewdeck` entero y el estado del guardia: marca en cada carpeta (sus hijos) y en cada archivo (enlaces duros).
//! - Lo que trabajan los agentes (memoria, adjuntos, repos, compose…) no lleva marca: lo ven sus contenedores.
//! - Las cuentas de los agentes viven en la bóveda (`secretos/agentes/<n>`): un proceso de un contenedor puede abrir lo
//!   de dentro solo si lo abre por un montaje cuya raíz en la bóveda es `/agentes/<n>` (su propia cuenta, que el portero
//!   solo deja montar en `crewdeck-agente-<n>`) y, si es un archivo, sin otros enlaces duros (`cuenta_de_agente`).
//!
//! No congela el servidor: el hilo que decide no hace E/S de disco (solo /proc, que está en memoria), tiene caché,
//! responde siempre, y si el ayudante muere el kernel deja pasar lo pendiente (cierra el descriptor de fanotify).
//! También vigila el diario (sudo, su, pkexec, root por SSH), los cambios del binario y de las unidades de Crewdeck y
//! los reinicios del equipo que no pidió Crewdeck. El núcleo recoge los avisos (`guardia_eventos`) y los manda.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONF: &str = "/etc/crewdeck/blindado.json";
const DIR: &str = "/var/lib/crewdeck-guardia";
const EVENTOS: &str = "/var/lib/crewdeck-guardia/eventos.jsonl";
const ESTADO: &str = "/var/lib/crewdeck-guardia/estado.json";
const RUN: &str = "/run/crewdeck-guardia";
/// Archivos de /etc/crewdeck sin secretos que leen otros (el contenedor de DLNA, la red…).
// red.json y red-pendiente.json pueden llevar la clave del wifi: ya no son públicos (segunda auditoría).
const PUBLICOS_ETC: [&str; 4] = ["minidlna.conf", "dlna", "montajes.json", "cortafuegos-pendiente"];
/// Subcarpetas de la carpeta de datos con claves o copias (además de secretos/, que va en la bóveda).
const SUBCARPETAS: [&str; 4] = ["git-hogar", "respaldos", "respaldo-git", "respaldos-trabajo"];
/// Lo que se vigila por si cambia (binario, unidades, drop-ins y la precarga de bibliotecas).
const VIGILADOS: [&str; 6] = [
    "/usr/local/bin/crewdeck",
    "/etc/systemd/system/crewdeck.service",
    "/etc/systemd/system/crewdeck-ayudante.service",
    "/etc/systemd/system/docker.service.d/crewdeck-anclas.conf",
    "/etc/ld.so.preload",
    "/etc/crewdeck/crewdeck.env",
];
/// Carpetas de drop-ins de las unidades de Crewdeck (y los que valen para todos los servicios) en todos los sitios donde
/// systemd los busca; además, la configuración efectiva de las unidades (ver `huellas`).
const VIGILADOS_DIR: [&str; 15] = [
    "/etc/systemd/system/crewdeck.service.d",
    "/etc/systemd/system/crewdeck-ayudante.service.d",
    "/run/systemd/system/crewdeck.service.d",
    "/run/systemd/system/crewdeck-ayudante.service.d",
    "/etc/systemd/system.control/crewdeck.service.d",
    "/etc/systemd/system.control/crewdeck-ayudante.service.d",
    "/run/systemd/system.control/crewdeck.service.d",
    "/run/systemd/system.control/crewdeck-ayudante.service.d",
    "/usr/lib/systemd/system/crewdeck.service.d",
    "/usr/local/lib/systemd/system/crewdeck.service.d",
    "/usr/lib/systemd/system/crewdeck-ayudante.service.d",
    "/etc/systemd/system/service.d",
    "/run/systemd/system/service.d",
    "/usr/lib/systemd/system/service.d",
    "/etc/systemd/system/docker.service.d",
];
/// Ajustes del kernel que, cambiados, abren la puerta a leer memoria (volcados, ptrace, el programa de módulos).
const VIGILADOS_KERNEL: [&str; 4] = ["/proc/sys/kernel/core_pattern", "/proc/sys/kernel/modprobe", "/proc/sys/kernel/yama/ptrace_scope", "/proc/sys/fs/suid_dumpable"];
const MAX_EVENTOS: usize = 300;
/// Tope de marcas para las copias y clones (cada marca sujeta un inodo en memoria). Lo crítico va aparte, sin tope.
const MAX_MARCAS: usize = 50_000;
const AGRUPAR: i64 = 600;

fn ahora() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// =====================================================================================================================
// Configuración y estado guardado
// =====================================================================================================================

pub fn conf() -> Value {
    std::fs::read(CONF).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

pub fn activo() -> bool {
    conf()["activo"] == true
}

fn escribir_root(ruta: &str, v: &Value, modo: u32) {
    if let Some(d) = Path::new(ruta).parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = format!("{ruta}.tmp");
    let _ = std::fs::remove_file(&tmp);
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(modo)
        .open(&tmp)
        .and_then(|mut f| f.write_all(&serde_json::to_vec_pretty(v).unwrap_or_default()).and_then(|_| f.sync_all()))
        .is_ok();
    if ok {
        let _ = std::fs::rename(&tmp, ruta);
    }
}

fn estado_guardado() -> Value {
    std::fs::read(ESTADO).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn preparar_dirs() {
    for (d, m) in [(DIR, 0o700), (RUN, 0o700)] {
        let _ = std::fs::create_dir_all(d);
        let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(m));
    }
}

pub fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string()
}

/// Lo llama el ayudante justo antes de reiniciar o apagar el equipo desde Crewdeck: ese reinicio no es «por fuera».
pub fn marcar_reinicio() {
    preparar_dirs();
    let mut e = estado_guardado();
    e["reinicio_esperado"] = json!(boot_id());
    escribir_root(ESTADO, &e, 0o600);
}

// =====================================================================================================================
// Historial de eventos (lo recoge el núcleo con `guardia_eventos`)
// =====================================================================================================================
//
// Cadena firmada: cada línea de eventos.jsonl es `{"n":N,"ev":{…},"h":"…"}`, donde `h` es un HMAC-SHA256 (con una llave
// al azar que solo lee root, en DIR y protegida por el guardia) de la `h` anterior y de la línea sin su `h`. La primera
// línea es la cabecera (serie, desde qué eslabón empieza y los últimos eslabones de antes de compactar), firmada igual.
// Editar, quitar o reordenar una línea rompe la cadena; recortar el final lo nota el núcleo, que guarda el último
// eslabón que vio y pregunta (`guardia_verificar`) si sigue en el historial.

/// Llave del HMAC del historial.
const LLAVE_HISTORIAL: &str = "/var/lib/crewdeck-guardia/llave-historial";
/// Eslabones de antes de compactar que se guardan en la cabecera (para que el núcleo pueda comprobar el suyo).
const RECIENTES: usize = 64;

#[derive(Default)]
struct Registro {
    evs: VecDeque<Value>,
    sig_id: u64,
    seq: u64,
    serie: String,
    grupos: HashMap<String, (u64, i64)>,
    cargado: bool,
    /// Último eslabón escrito.
    n: u64,
    h: String,
    recientes: VecDeque<(u64, String)>,
    llave: Vec<u8>,
}

static REG: std::sync::OnceLock<Mutex<Registro>> = std::sync::OnceLock::new();

fn firmar(llave: &[u8], ant: &str, cuerpo: &str) -> String {
    use hmac::Mac;
    let mut m = <hmac::Hmac<sha2::Sha256> as Mac>::new_from_slice(llave).expect("hmac");
    m.update(ant.as_bytes());
    m.update(b"\n");
    m.update(cuerpo.as_bytes());
    hex::encode(m.finalize().into_bytes())
}

fn llave_historial() -> Vec<u8> {
    if let Ok(b) = std::fs::read(LLAVE_HISTORIAL) {
        if b.len() == 32 {
            return b;
        }
    }
    use rand::RngCore;
    let mut b = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    preparar_dirs();
    let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(LLAVE_HISTORIAL).and_then(|mut f| f.write_all(&b));
    b.to_vec()
}

/// `cuerpo` + su firma: el objeto JSON `cuerpo` (sin la llave de cierre) con `,"h":"…"}` al final.
fn con_firma(llave: &[u8], ant: &str, cuerpo: &str) -> (String, String) {
    let h = firmar(llave, ant, cuerpo);
    (format!("{cuerpo},\"h\":\"{h}\"}}"), h)
}

/// Separa una línea firmada en (cuerpo, firma).
fn partir(l: &str) -> Option<(&str, &str)> {
    let i = l.rfind(",\"h\":\"")?;
    let f = l[i + 6..].strip_suffix("\"}")?;
    (f.len() == 64 && f.bytes().all(|c| c.is_ascii_hexdigit())).then_some((&l[..i], f))
}

fn cabecera(g: &Registro, base_n: u64, base_h: &str) -> String {
    let rec: Vec<Value> = g.recientes.iter().map(|(n, h)| json!([n, h])).collect();
    let o = json!({ "serie": g.serie, "base_n": base_n, "base_h": base_h, "recientes": rec }).to_string();
    con_firma(&g.llave, base_h, &o[..o.len() - 1]).0
}

fn eslabon(g: &mut Registro, ev: &Value) -> String {
    let n = g.n + 1;
    let (l, h) = con_firma(&g.llave, &g.h, &format!("{{\"n\":{n},\"ev\":{ev}"));
    let viejo = std::mem::replace(&mut g.h, h);
    g.recientes.push_back((g.n, viejo));
    while g.recientes.len() > RECIENTES {
        g.recientes.pop_front();
    }
    g.n = n;
    l
}

/// Lo leído de eventos.jsonl al comprobar la cadena.
#[derive(Default, Debug)]
struct Cadena {
    serie: String,
    base_n: u64,
    base_h: String,
    recientes: Vec<(u64, String)>,
    eslabones: Vec<(u64, String)>,
    evs: Vec<Value>,
}

impl Cadena {
    fn cabeza(&self) -> (u64, String) {
        self.eslabones.last().cloned().unwrap_or_else(|| (self.base_n, self.base_h.clone()))
    }
    fn contiene(&self, n: u64, h: &str) -> bool {
        n == 0 || (n == self.base_n && h == self.base_h) || self.eslabones.iter().chain(self.recientes.iter()).any(|(a, b)| *a == n && b == h)
    }
}

#[derive(Debug, PartialEq)]
enum Rota {
    /// Historial de antes de la cadena (sin firmas): se firma desde ahora.
    SinFirma,
    Alterada(String),
}

fn comprobar(txt: &str, llave: &[u8]) -> Result<Cadena, Rota> {
    let mut c = Cadena::default();
    let completo = txt.ends_with('\n');
    let lineas: Vec<&str> = txt.lines().collect();
    let total = lineas.len();
    let mut ant = String::new();
    let mut primera = true;
    for (i, l) in lineas.into_iter().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let ultima_a_medias = i + 1 == total && !completo;
        let Some((cuerpo, h)) = partir(l) else {
            if ultima_a_medias {
                break; // se cortó al escribir (apagón): no es una alteración
            }
            return Err(if primera && serde_json::from_str::<Value>(l).is_ok_and(|v| v["serie"].is_string()) { Rota::SinFirma } else { Rota::Alterada(format!("la línea {} no tiene firma", i + 1)) });
        };
        let Ok(v) = serde_json::from_str::<Value>(&format!("{cuerpo}}}")) else {
            return Err(Rota::Alterada(format!("la línea {} no se entiende", i + 1)));
        };
        if primera {
            primera = false;
            c.serie = v["serie"].as_str().unwrap_or("").to_string();
            c.base_n = v["base_n"].as_u64().unwrap_or(0);
            c.base_h = v["base_h"].as_str().unwrap_or("").to_string();
            if c.serie.is_empty() || firmar(llave, &c.base_h, cuerpo) != h {
                return Err(Rota::Alterada("la cabecera no cuadra con su firma".into()));
            }
            c.recientes = v["recientes"].as_array().into_iter().flatten().filter_map(|x| Some((x[0].as_u64()?, x[1].as_str()?.to_string()))).collect();
            ant = c.base_h.clone();
            continue;
        }
        let n = v["n"].as_u64().unwrap_or(0);
        let esperado = c.eslabones.last().map_or(c.base_n, |x| x.0) + 1;
        if n != esperado {
            return Err(Rota::Alterada(format!("falta o sobra una línea (se esperaba la {esperado} y está la {n})")));
        }
        if firmar(llave, &ant, cuerpo) != h {
            return Err(Rota::Alterada(format!("la línea {n} se modificó (no cuadra con su firma)")));
        }
        ant = h.to_string();
        c.eslabones.push((n, ant.clone()));
        c.evs.push(v["ev"].clone());
    }
    if primera {
        return Err(Rota::SinFirma);
    }
    Ok(c)
}

/// Reescribe eventos.jsonl con lo que hay en memoria: cabecera (empieza en el último eslabón) y los eventos firmados.
fn reescribir(g: &mut Registro) {
    let (bn, bh) = (g.n, g.h.clone());
    let mut txt = format!("{}\n", cabecera(g, bn, &bh));
    let evs: Vec<Value> = g.evs.iter().cloned().collect();
    for e in &evs {
        txt.push_str(&eslabon(g, e));
        txt.push('\n');
    }
    preparar_dirs();
    let tmp = format!("{EVENTOS}.tmp");
    if std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).and_then(|mut f| f.write_all(txt.as_bytes())).is_ok() {
        let _ = std::fs::rename(&tmp, EVENTOS);
    }
}

fn registro() -> std::sync::MutexGuard<'static, Registro> {
    let mut g = REG.get_or_init(|| Mutex::new(Registro::default())).lock().unwrap_or_else(|e| e.into_inner());
    if !g.cargado {
        g.cargado = true;
        g.llave = llave_historial();
        let txt = std::fs::read_to_string(EVENTOS).unwrap_or_default();
        let mut por_id: BTreeMap<u64, Value> = BTreeMap::new();
        let mut aviso = None;
        let mut reescribir_ya = true;
        match comprobar(&txt, &g.llave) {
            Ok(c) => {
                g.serie = c.serie.clone();
                (g.n, g.h) = c.cabeza();
                // Los eslabones de antes de la cabeza (la cabeza no va en «recientes»).
                g.recientes = c.recientes.iter().cloned().chain(std::iter::once((c.base_n, c.base_h.clone()))).chain(c.eslabones.iter().cloned()).collect();
                g.recientes.pop_back();
                while g.recientes.len() > RECIENTES {
                    g.recientes.pop_front();
                }
                for v in c.evs {
                    if let Some(id) = v["id"].as_u64() {
                        por_id.insert(id, v);
                    }
                }
                reescribir_ya = false;
            }
            Err(r) => {
                // Lo que se pueda leer, como antes de la cadena (al cargar gana la última línea de cada id).
                for l in txt.lines() {
                    let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
                    if let Some(s) = v["serie"].as_str() {
                        g.serie = s.to_string();
                        continue;
                    }
                    let ev = if v["ev"].is_object() { v["ev"].clone() } else { v };
                    if let Some(id) = ev["id"].as_u64() {
                        por_id.insert(id, ev);
                    }
                }
                if let Rota::Alterada(m) = r {
                    // Se guarda el archivo tal cual (es la prueba) y se empieza otro con la misma serie.
                    let _ = std::fs::rename(EVENTOS, format!("{DIR}/eventos.alterado-{}.jsonl", ahora()));
                    aviso = Some(m);
                }
            }
        }
        g.sig_id = por_id.keys().max().map_or(1, |m| m + 1);
        g.seq = por_id.values().filter_map(|v| v["seq"].as_u64()).max().unwrap_or(0);
        let n = por_id.len();
        g.evs = por_id.into_values().skip(n.saturating_sub(MAX_EVENTOS)).collect();
        if g.serie.is_empty() {
            use rand::RngCore;
            let mut b = [0u8; 8];
            rand::rngs::OsRng.fill_bytes(&mut b);
            g.serie = hex::encode(b);
        }
        if reescribir_ya {
            reescribir(&mut g);
        }
        if let Some(m) = aviso {
            anotar_en(&mut g, "historial_alterado", true, &format!("Alguien modificó el historial del guardia (/var/lib/crewdeck-guardia/eventos.jsonl) mientras el ayudante estaba parado: {m}. El archivo alterado se guardó aparte y se empieza otro"), Value::Null, None);
        }
    }
    g
}

/// Anota un evento. Si `grupo` coincide con uno de los últimos 10 min, suma una vez más al mismo (no repite el aviso).
pub fn anotar(tipo: &str, grave: bool, texto: &str, detalle: Value, grupo: Option<String>) {
    let mut g = registro();
    anotar_en(&mut g, tipo, grave, texto, detalle, grupo);
}

fn anotar_en(g: &mut Registro, tipo: &str, grave: bool, texto: &str, detalle: Value, grupo: Option<String>) {
    let t = ahora();
    let ev = if let Some((id, _)) = grupo.as_ref().and_then(|k| g.grupos.get(k).copied()).filter(|(_, h)| *h > t) {
        g.seq += 1;
        let seq = g.seq;
        let Some(ev) = g.evs.iter_mut().find(|e| e["id"] == id) else { return };
        ev["veces"] = json!(ev["veces"].as_u64().unwrap_or(1) + 1);
        ev["ultima"] = json!(t);
        ev["seq"] = json!(seq);
        // El texto y los datos son los del último intento (pid, orden…).
        ev["texto"] = json!(texto.chars().take(600).collect::<String>());
        ev["detalle"] = detalle;
        ev.clone()
    } else {
        let id = g.sig_id;
        g.sig_id += 1;
        g.seq += 1;
        let ev = json!({ "id": id, "seq": g.seq, "tipo": tipo, "grave": grave, "texto": texto.chars().take(600).collect::<String>(), "detalle": detalle, "momento": t, "ultima": t, "veces": 1 });
        g.evs.push_back(ev.clone());
        while g.evs.len() > MAX_EVENTOS {
            g.evs.pop_front();
        }
        if let Some(k) = grupo {
            g.grupos.insert(k, (id, t + AGRUPAR));
            g.grupos.retain(|_, (_, h)| *h > t);
        }
        eprintln!("Guardia: {texto}");
        ev
    };
    preparar_dirs();
    // Se añade al final (al cargar gana la última línea de cada id). Si crece mucho, se reescribe con lo último.
    let grande = std::fs::metadata(EVENTOS).map(|m| m.len() > 2 * 1024 * 1024).unwrap_or(false);
    if grande {
        reescribir(g);
    } else {
        let l = eslabon(g, &ev);
        let _ = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(EVENTOS).and_then(|mut f| writeln!(f, "{l}"));
    }
}

pub fn eventos_desde(seq: u64) -> Value {
    let g = registro();
    let l: Vec<Value> = g.evs.iter().filter(|e| e["seq"].as_u64().unwrap_or(0) > seq).cloned().collect();
    json!({ "serie": g.serie, "seq": g.seq, "eventos": l, "cadena": { "n": g.n, "h": g.h } })
}

/// Comprueba eventos.jsonl entero: que la cadena cuadre, que sea lo mismo que tiene el guardia en memoria y que siga
/// en ella el eslabón `n`/`h` (el último que vio el núcleo; si no está, alguien recortó el historial).
pub fn verificar(n: u64, h: &str) -> Value {
    let g = registro();
    let txt = std::fs::read_to_string(EVENTOS).unwrap_or_default();
    let cabeza = json!({ "n": g.n, "h": g.h });
    match comprobar(&txt, &g.llave) {
        Err(Rota::SinFirma) => json!({ "integra": false, "motivo": "el historial perdió las firmas (alguien lo reescribió)", "cabeza": cabeza, "serie": g.serie }),
        Err(Rota::Alterada(m)) => json!({ "integra": false, "motivo": m, "cabeza": cabeza, "serie": g.serie }),
        Ok(c) => {
            let (fn_, fh) = c.cabeza();
            if c.serie != g.serie || fn_ != g.n || fh != g.h {
                return json!({ "integra": false, "motivo": "el archivo no coincide con lo que tiene el guardia en memoria (alguien lo cambió)", "cabeza": cabeza, "serie": g.serie });
            }
            json!({ "integra": true, "contiene": n <= g.n && c.contiene(n, h), "cabeza": cabeza, "serie": g.serie, "eslabones": c.eslabones.len() })
        }
    }
}

// =====================================================================================================================
// fanotify (sin dependencias: llamadas al sistema directas, como el resto del ayudante)
// =====================================================================================================================

pub(crate) mod ffi {
    use std::ffi::c_void;
    #[repr(C)]
    pub struct PollFd {
        pub fd: i32,
        pub events: i16,
        pub revents: i16,
    }
    extern "C" {
        pub fn fanotify_init(flags: u32, event_f_flags: u32) -> i32;
        pub fn fanotify_mark(fd: i32, flags: u32, mask: u64, dirfd: i32, path: *const std::ffi::c_char) -> i32;
        pub fn read(fd: i32, buf: *mut c_void, n: usize) -> isize;
        pub fn write(fd: i32, buf: *const c_void, n: usize) -> isize;
        pub fn close(fd: i32) -> i32;
        pub fn poll(fds: *mut PollFd, n: u64, timeout: i32) -> i32;
        pub fn prctl(op: i32, a2: u64, a3: u64, a4: u64, a5: u64) -> i32;
    }
}

const FAN_CLOEXEC: u32 = 0x1;
const FAN_NONBLOCK: u32 = 0x2;
const FAN_CLASS_CONTENT: u32 = 0x4;
const FAN_UNLIMITED_QUEUE: u32 = 0x10;
const FAN_UNLIMITED_MARKS: u32 = 0x20;
const FAN_MARK_ADD: u32 = 0x1;
const FAN_MARK_FILESYSTEM: u32 = 0x100;
const FAN_OPEN_PERM: u64 = 0x0001_0000;
const FAN_ACCESS_PERM: u64 = 0x0002_0000;
const FAN_OPEN_EXEC_PERM: u64 = 0x0004_0000;
const FAN_EVENT_ON_CHILD: u64 = 0x0800_0000;
const FAN_ONDIR: u64 = 0x4000_0000;
const FAN_ALLOW: u32 = 0x1;
const FAN_DENY: u32 = 0x2;
const O_CLOEXEC: u32 = 0o2000000;
#[cfg(target_arch = "x86_64")]
const O_LARGEFILE: u32 = 0o100000;
#[cfg(not(target_arch = "x86_64"))]
const O_LARGEFILE: u32 = 0o400000;
const PERMISO: u64 = FAN_OPEN_PERM | FAN_OPEN_EXEC_PERM;

#[repr(C)]
struct Meta {
    event_len: u32,
    vers: u8,
    reserved: u8,
    metadata_len: u16,
    mask: u64,
    fd: i32,
    pid: i32,
}

#[repr(C)]
struct Respuesta {
    fd: i32,
    response: u32,
}

/// Que nadie (ni root) pueda volcar la memoria de este proceso (core dumps, /proc/<pid>/mem del mismo usuario).
pub fn no_volcable() {
    // PR_SET_DUMPABLE = 4
    unsafe {
        ffi::prctl(4, 0, 0, 0, 0);
    }
}

/// mlockall: la memoria de este proceso nunca va a la swap (MCL_CURRENT | MCL_FUTURE | MCL_ONFAULT: lo nuevo se bloquea
/// al usarse, sin reservar de golpe las pilas de los hilos).
pub fn bloquear_memoria() {
    extern "C" {
        fn mlockall(f: i32) -> i32;
    }
    unsafe {
        mlockall(7);
    }
}

struct Guardia {
    fd: i32,
    parar: Arc<AtomicBool>,
    hilos: Vec<std::thread::JoinHandle<()>>,
}

static GUARDIA: Mutex<Option<Guardia>> = Mutex::new(None);
static MARCAS: AtomicUsize = AtomicUsize::new(0);
static MARCAS_PUESTAS: AtomicUsize = AtomicUsize::new(0);
static DECISIONES: AtomicUsize = AtomicUsize::new(0);
static DENEGADAS: AtomicUsize = AtomicUsize::new(0);
static VIVO: AtomicBool = AtomicBool::new(false);
static FS_MARCA: AtomicBool = AtomicBool::new(false);
/// Dispositivo de la bóveda montada (st_dev), para reconocer las aperturas de las cuentas de los agentes. 0 = sin montar.
static BOVEDA_DEV: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn marcar(fd: i32, flags: u32, mascara: u64, ruta: &Path) -> bool {
    let Ok(c) = std::ffi::CString::new(ruta.as_os_str().as_encoded_bytes()) else { return false };
    let ok = unsafe { ffi::fanotify_mark(fd, flags, mascara, -100, c.as_ptr()) } == 0;
    if ok {
        MARCAS.fetch_add(1, Ordering::Relaxed);
    }
    ok
}

/// Carpeta (sus hijos) y cada archivo de dentro, bajando por las subcarpetas. No sigue enlaces. `n` cuenta las marcas
/// y `tope` corta (None: sin tope). Devuelve false si se quedó algo sin marcar por el tope.
fn marcar_arbol(fd: i32, raiz: &Path, n: &mut usize, tope: Option<usize>) -> bool {
    let Ok(m) = std::fs::symlink_metadata(raiz) else { return true };
    if m.file_type().is_symlink() {
        return true;
    }
    if tope.is_some_and(|t| *n >= t) {
        return false;
    }
    let mut completo = true;
    if m.is_dir() {
        marcar(fd, FAN_MARK_ADD, PERMISO | FAN_EVENT_ON_CHILD, raiz);
        *n += 1;
        for x in std::fs::read_dir(raiz).into_iter().flatten().flatten() {
            completo &= marcar_arbol(fd, &x.path(), n, tope);
        }
    } else if m.is_file() {
        marcar(fd, FAN_MARK_ADD, PERMISO, raiz);
        *n += 1;
    }
    completo
}

static INCOMPLETO: AtomicBool = AtomicBool::new(false);

/// Pone (o vuelve a poner: es idempotente) todas las marcas. Lo nuevo dentro de una carpeta marcada ya está cubierto
/// por la marca de la carpeta; esto añade la del propio archivo (enlaces duros) y las de carpetas nuevas. Primero lo
/// crítico, sin tope (la bóveda, /etc/crewdeck, el estado del guardia y los archivos sueltos de datos); después las
/// copias y clones, con tope: si no caben, se avisa (nunca se queda sin marcar lo crítico).
fn poner_marcas(fd: i32) {
    let datos = crate::boveda::datos();
    let mut n = 0usize;
    // La bóveda: marca de sistema de archivos (cualquier ruta, cualquier montaje).
    let punto = crate::boveda::punto();
    // Con FAN_ONDIR también se niega listar sus carpetas (los nombres de los archivos dicen qué hay guardado).
    let fs = crate::boveda::montada() && marcar(fd, FAN_MARK_ADD | FAN_MARK_FILESYSTEM, PERMISO | FAN_ONDIR, &punto);
    FS_MARCA.store(fs, Ordering::Relaxed);
    if fs {
        sujetar_boveda(&punto);
    }
    {
        use std::os::unix::fs::MetadataExt;
        let dev = if crate::boveda::montada() { std::fs::metadata(&punto).map(|m| m.dev()).unwrap_or(0) } else { 0 };
        BOVEDA_DEV.store(dev, Ordering::Relaxed);
    }
    let mut completo = true;
    if !fs && punto.is_dir() {
        // Kernel sin marcas de sistema de archivos, o secretos/ todavía como carpeta normal: marca carpeta a carpeta.
        completo &= marcar_arbol(fd, &punto, &mut n, None);
    }
    // La imagen y sus dispositivos (lectura en crudo o volver a montarla en otra ruta).
    for r in crate::boveda::archivos_crudos() {
        marcar(fd, FAN_MARK_ADD, PERMISO, &r);
    }
    marcar_arbol(fd, Path::new("/etc/crewdeck"), &mut n, None);
    marcar_arbol(fd, Path::new(DIR), &mut n, None);
    marcar_arbol(fd, Path::new(RUN), &mut n, None);
    // Archivos sueltos de la carpeta de datos (base de datos…).
    marcar(fd, FAN_MARK_ADD, PERMISO | FAN_EVENT_ON_CHILD, &datos);
    for x in std::fs::read_dir(&datos).into_iter().flatten().flatten() {
        if x.file_type().is_ok_and(|t| t.is_file()) {
            marcar(fd, FAN_MARK_ADD, PERMISO, &x.path());
            n += 1;
        }
    }
    // Las subcarpetas con claves o copias: la carpeta de arriba siempre (sus hijos directos quedan cubiertos), lo de
    // dentro hasta el tope.
    let tope = n + MAX_MARCAS;
    for s in SUBCARPETAS {
        let d = datos.join(s);
        if d.is_dir() {
            marcar(fd, FAN_MARK_ADD, PERMISO | FAN_EVENT_ON_CHILD, &d);
        }
    }
    for s in SUBCARPETAS {
        completo &= marcar_arbol(fd, &datos.join(s), &mut n, Some(tope));
    }
    MARCAS_PUESTAS.store(n, Ordering::Relaxed);
    let antes = INCOMPLETO.swap(!completo, Ordering::Relaxed);
    if !completo && !antes {
        anotar(
            "marcas_incompletas",
            true,
            &format!("El guardia no pudo marcar todo: hay más de {MAX_MARCAS} archivos en las copias y clones de la carpeta de datos (respaldos, respaldo-git…). Lo esencial (secretos, base de datos, /etc/crewdeck) sí está protegido; lo de más abajo de esas copias, no del todo"),
            Value::Null,
            Some("marcas".into()),
        );
    }
}

/// Datos que el hilo de decisión necesita, leídos una vez.
struct Contexto {
    mi_pid: i32,
    cache: HashMap<(i32, u64), bool>,
}

use crate::quien::{exe_de, stat_de, uid_de};

/// Quién inició la sesión (sobrevive a sudo y su): /proc/<pid>/loginuid; None si no hay (servicios del sistema).
fn loginuid_de(pid: i32) -> Option<u32> {
    std::fs::read_to_string(format!("/proc/{pid}/loginuid")).ok()?.trim().parse().ok().filter(|u| *u != u32::MAX)
}

impl Contexto {
    /// ¿El proceso es Crewdeck o hijo de Crewdeck? Ver quien.rs: raíces verificadas con systemd, nunca nombres.
    fn permitido(&mut self, pid: i32) -> bool {
        if pid == self.mi_pid {
            return true;
        }
        let Some((_, inicio)) = stat_de(pid) else { return false };
        if let Some(v) = self.cache.get(&(pid, inicio)) {
            return *v;
        }
        let ok = crate::quien::de_crewdeck(pid, self.mi_pid);
        if self.cache.len() > 8192 {
            self.cache.clear();
        }
        self.cache.insert((pid, inicio), ok);
        ok
    }
}

/// Lo que se le negó a alguien, para el hilo que anota (el de decisión no escribe en disco ni lee la memoria de nadie).
struct Negado {
    pid: i32,
    uid: Option<u32>,
    exe: String,
    ruta: String,
    orden: String,
}

fn publico(ruta: &str) -> bool {
    ruta.strip_prefix("/etc/crewdeck/").is_some_and(|n| PUBLICOS_ETC.contains(&n))
}

/// Si la raíz de un montaje (dentro de la bóveda) es la cuenta de un agente, `/agentes/<n>` o algo de dentro: n.
fn raiz_de_cuenta(r: &str) -> Option<i64> {
    let x = r.strip_prefix("/agentes/")?;
    let n = x.split('/').next().unwrap_or("");
    (!n.is_empty() && n.len() < 12 && n.bytes().all(|b| b.is_ascii_digit()) && !x.split('/').any(|p| p == ".." || p == ".")).then(|| n.parse().ok()).flatten()
}

/// Raíz (en su sistema de archivos) del montaje `mnt` visto por `pid` (cuarto campo de /proc/<pid>/mountinfo).
fn raiz_montaje(pid: i32, mnt: &str) -> Option<String> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/mountinfo")).ok()?;
    s.lines().find_map(|l| {
        let mut c = l.split(' ');
        (c.next()? == mnt).then(|| c.nth(2).map(|r| r.replace("\\040", " ")))?
    })
}

/// Un agente abre su propia cuenta (DISENO §5.2): el archivo es de la bóveda, lo abre por un montaje cuya raíz es
/// `/agentes/<n>` (o de dentro), si es un archivo no tiene otros enlaces duros, y el proceso es de verdad del contenedor
/// `crewdeck-agente-<n>` que creó el núcleo (quien.rs: su proceso inicial o un `docker exec` del núcleo; ni un cgroup con
/// ese nombre, ni nsenter, ni un contenedor o un exec de root valen).
fn cuenta_de_agente(fd: i32, pid: i32) -> bool {
    use std::os::fd::FromRawFd;
    use std::os::unix::fs::MetadataExt;
    let dev = BOVEDA_DEV.load(Ordering::Relaxed);
    if dev == 0 {
        return false;
    }
    let f = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) });
    let Ok(m) = f.metadata() else { return false };
    if m.dev() != dev || !(m.is_dir() || (m.is_file() && m.nlink() == 1)) {
        return false;
    }
    let Some(mnt) = std::fs::read_to_string(format!("/proc/self/fdinfo/{fd}")).ok().and_then(|s| s.lines().find_map(|l| l.strip_prefix("mnt_id:").map(|x| x.trim().to_string()))) else { return false };
    let Some(n) = raiz_montaje(pid, &mnt).and_then(|r| raiz_de_cuenta(&r)) else { return false };
    crate::quien::de_agente(pid, n)
}

fn decidir(cx: &mut Contexto, fd: i32, pid: i32, tx: &std::sync::mpsc::Sender<Negado>) -> bool {
    DECISIONES.fetch_add(1, Ordering::Relaxed);
    if cx.permitido(pid) || cuenta_de_agente(fd, pid) {
        return true;
    }
    let ruta = std::fs::read_link(format!("/proc/self/fd/{fd}")).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    // systemd (pid 1) lee la configuración del núcleo (EnvironmentFile) al arrancarlo: no lleva secretos (puerto y
    // carpeta de datos) y lo que se le añada (LD_PRELOAD…) lo detecta el vigía en el entorno del núcleo.
    if publico(&ruta) || (pid == 1 && ruta == "/etc/crewdeck/crewdeck.env") {
        return true;
    }
    DENEGADAS.fetch_add(1, Ordering::Relaxed);
    // La orden (cmdline) toca la memoria del proceso, que podría estar en un FUSE que no contesta: se lee en otro hilo
    // con un tiempo corto (el proceso sigue esperando la respuesta, así que aún existe). Si no llega, la intenta el
    // anotador.
    let orden = orden_de_en(pid, Duration::from_millis(150));
    let _ = tx.send(Negado { pid, uid: uid_de(pid), exe: exe_de(pid), ruta, orden });
    false
}

fn orden_de(pid: i32) -> String {
    orden_de_en(pid, Duration::from_millis(500))
}

/// La orden de un proceso, leída en un hilo aparte con tiempo límite (un FUSE colgado solo deja colgado ese hilo).
fn orden_de_en(pid: i32, espera: Duration) -> String {
    static COLGADOS: AtomicUsize = AtomicUsize::new(0);
    if COLGADOS.load(Ordering::Relaxed) >= 8 {
        return "(no se pudo leer)".into();
    }
    let (tx, rx) = std::sync::mpsc::channel();
    COLGADOS.fetch_add(1, Ordering::Relaxed);
    std::thread::spawn(move || {
        let o: String = std::fs::read(format!("/proc/{pid}/cmdline")).map(|b| String::from_utf8_lossy(&b).replace('\0', " ").trim().chars().take(300).collect()).unwrap_or_default();
        COLGADOS.fetch_sub(1, Ordering::Relaxed);
        let _ = tx.send(o);
    });
    rx.recv_timeout(espera).unwrap_or_default()
}

/// Desde cuándo (ms) está decidiendo cada hilo del guardia (0 = libre). Si todos llevan más de 3 s con una decisión
/// (algo los colgó), el repaso pone otro hilo a decidir: lo protegido no se queda esperando para siempre.
static OCUPADOS: Mutex<Vec<Arc<std::sync::atomic::AtomicU64>>> = Mutex::new(Vec::new());
const MAX_HILOS: usize = 4;

fn ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn lanzar_bucle(fd: i32, parar: Arc<AtomicBool>, tx: std::sync::mpsc::Sender<Negado>) -> std::io::Result<std::thread::JoinHandle<()>> {
    let oc = Arc::new(std::sync::atomic::AtomicU64::new(0));
    OCUPADOS.lock().unwrap_or_else(|e| e.into_inner()).push(oc.clone());
    std::thread::Builder::new().name("guardia".into()).spawn(move || bucle(fd, parar, tx, oc))
}

/// ¿Están todos los hilos de decisión atascados (más de 3 s con la misma)?
fn atascado() -> bool {
    let l = OCUPADOS.lock().unwrap_or_else(|e| e.into_inner());
    let t = ms();
    !l.is_empty() && l.iter().all(|o| {
        let d = o.load(Ordering::Relaxed);
        d != 0 && t.saturating_sub(d) > 3000
    })
}

fn bucle(fd: i32, parar: Arc<AtomicBool>, tx: std::sync::mpsc::Sender<Negado>, ocupado: Arc<std::sync::atomic::AtomicU64>) {
    let mut cx = Contexto { mi_pid: std::process::id() as i32, cache: HashMap::new() };
    let mut buf = vec![0u8; 64 * 1024];
    VIVO.store(true, Ordering::Relaxed);
    while !parar.load(Ordering::Relaxed) {
        let mut p = ffi::PollFd { fd, events: 1, revents: 0 };
        let r = unsafe { ffi::poll(&mut p, 1, 300) };
        if r <= 0 {
            continue;
        }
        let n = unsafe { ffi::read(fd, buf.as_mut_ptr() as *mut std::ffi::c_void, buf.len()) };
        if n <= 0 {
            continue;
        }
        let n = n as usize;
        let mut off = 0usize;
        let tam = std::mem::size_of::<Meta>();
        while off + tam <= n {
            let m: Meta = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const Meta) };
            if m.event_len < tam as u32 || m.vers != 3 {
                break;
            }
            if m.fd >= 0 {
                if m.mask & (PERMISO | FAN_ACCESS_PERM) != 0 {
                    ocupado.store(ms(), Ordering::Relaxed);
                    let ok = decidir(&mut cx, m.fd, m.pid, &tx);
                    ocupado.store(0, Ordering::Relaxed);
                    let res = Respuesta { fd: m.fd, response: if ok { FAN_ALLOW } else { FAN_DENY } };
                    unsafe {
                        ffi::write(fd, &res as *const Respuesta as *const std::ffi::c_void, std::mem::size_of::<Respuesta>());
                    }
                }
                unsafe {
                    ffi::close(m.fd);
                }
            }
            off += m.event_len as usize;
        }
    }
    VIVO.store(false, Ordering::Relaxed);
}

fn nombre_usuario(uid: u32) -> String {
    std::fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|s| s.lines().find_map(|l| {
            let c: Vec<&str> = l.split(':').collect();
            (c.get(2).and_then(|x| x.parse::<u32>().ok()) == Some(uid)).then(|| c[0].to_string())
        }))
        .unwrap_or_else(|| format!("uid {uid}"))
}

fn anotador(rx: std::sync::mpsc::Receiver<Negado>) {
    for x in rx {
        let usuario = x.uid.map(nombre_usuario).unwrap_or_else(|| "desconocido".into());
        let prog = if x.exe.is_empty() { "un programa".to_string() } else { x.exe.clone() };
        // Con sudo el proceso es de root, pero la sesión dice quién entró de verdad.
        let sesion = loginuid_de(x.pid).map(nombre_usuario);
        let orden = if x.orden.is_empty() { orden_de(x.pid) } else { x.orden.clone() };
        let quien = match &sesion {
            Some(s) if *s != usuario => format!("{s} (como {usuario}, con sudo o su)"),
            _ => usuario.clone(),
        };
        let texto = format!("Se impidió abrir {}: {quien} con {prog} (pid {})", x.ruta, x.pid);
        let det = json!({ "ruta": x.ruta, "usuario": usuario, "uid": x.uid, "sesion": sesion, "programa": x.exe, "orden": orden, "pid": x.pid });
        anotar("acceso_denegado", true, &texto, det, Some(format!("acc:{:?}:{}:{}", x.uid, x.exe, x.ruta)));
    }
}

fn arrancar_guardia() -> Result<(), String> {
    let mut g = GUARDIA.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_some() {
        return Ok(());
    }
    preparar_dirs();
    crate::quien::cargar();
    let fd = unsafe { ffi::fanotify_init(FAN_CLASS_CONTENT | FAN_CLOEXEC | FAN_NONBLOCK | FAN_UNLIMITED_QUEUE | FAN_UNLIMITED_MARKS, O_CLOEXEC | O_LARGEFILE) };
    if fd < 0 {
        return Err("El kernel no deja usar fanotify con permisos (hace falta Linux 5.1 o más nuevo y CAP_SYS_ADMIN)".into());
    }
    MARCAS.store(0, Ordering::Relaxed);
    poner_marcas(fd);
    let parar = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel::<Negado>();
    let mut hilos = vec![];
    OCUPADOS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    hilos.push(lanzar_bucle(fd, parar.clone(), tx.clone()).map_err(|e| e.to_string())?);
    std::thread::spawn(move || anotador(rx));
    // Repaso cada 30 s: archivos y carpetas nuevas reciben su propia marca. Cada medio segundo: ¿algún hilo colgado?
    let p = parar.clone();
    hilos.push(std::thread::spawn(move || {
        let mut n = 0u32;
        let mut extra = vec![];
        while !p.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            n += 1;
            if atascado() && OCUPADOS.lock().unwrap_or_else(|e| e.into_inner()).len() < MAX_HILOS {
                if let Ok(h) = lanzar_bucle(fd, p.clone(), tx.clone()) {
                    extra.push(h);
                    anotar("guardia_atascado", true, "Un hilo del guardia se quedó colgado decidiendo (¿alguien abrió un archivo protegido desde un FUSE que no contesta?): se pone otro a decidir", Value::Null, Some("atascado".into()));
                }
            }
            if n % 60 == 0 && !p.load(Ordering::Relaxed) {
                poner_marcas(fd);
            }
        }
        for h in extra {
            let _ = h.join();
        }
    }));
    *g = Some(Guardia { fd, parar, hilos });
    Ok(())
}

fn parar_guardia() {
    let g = GUARDIA.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(g) = g {
        g.parar.store(true, Ordering::Relaxed);
        for h in g.hilos {
            let _ = h.join();
        }
        // Al cerrar, el kernel quita las marcas y deja pasar lo que estuviera esperando.
        unsafe {
            ffi::close(g.fd);
        }
    }
}

/// Un descriptor abierto (O_PATH) en la bóveda montada: mientras exista, aunque root la desmonte (`umount -l`), el
/// kernel no destruye su sistema de archivos, así que si la vuelve a montar en otra ruta es el mismo, con su marca.
static SUJETA: Mutex<Option<(u64, std::fs::File)>> = Mutex::new(None);

fn sujetar_boveda(punto: &Path) {
    use std::os::unix::fs::MetadataExt;
    let Ok(dev) = std::fs::metadata(punto).map(|m| m.dev()) else { return };
    let mut g = SUJETA.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_some_and(|(d, _)| *d == dev) {
        return;
    }
    // O_PATH | O_DIRECTORY: no abre nada (ni pasa por fanotify), solo sujeta.
    if let Ok(f) = std::fs::OpenOptions::new().read(true).custom_flags(0o10000000 | 0o200000).open(punto) {
        *g = Some((dev, f));
    }
}

/// Antes de desmontar la bóveda a propósito (migrar, desactivar el TPM…).
pub fn soltar_boveda() {
    SUJETA.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// Tras montar o cambiar la bóveda (otro sistema de archivos): vuelve a poner las marcas.
pub fn recargar_marcas() {
    let g = GUARDIA.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(g) = g.as_ref() {
        poner_marcas(g.fd);
    }
}

/// Unidades que lanza el ayudante con systemd-run (respaldos con restic, nubes con rclone, instalaciones): pueden leer
/// sus claves de secretos/. Solo esa ejecución (quien.rs): otra unidad con el mismo nombre lanzada por root, no.
pub fn registrar_unidad(nombre: &str) {
    crate::quien::lanzar_unidad(nombre);
}

// =====================================================================================================================
// Diario (sudo, su, pkexec y root por SSH)
// =====================================================================================================================

static DIARIO_PARAR: AtomicBool = AtomicBool::new(false);
static DIARIO_EN_MARCHA: AtomicBool = AtomicBool::new(false);

pub(crate) fn leer_linea_diario(v: &Value) -> Option<(String, String, String)> {
    let id = v["SYSLOG_IDENTIFIER"].as_str().unwrap_or("");
    let m = v["MESSAGE"].as_str().unwrap_or("").trim();
    match id {
        "sudo" if m.contains("COMMAND=") => {
            let quien = m.split(" : ").next().unwrap_or("").trim();
            let como = m.split("USER=").nth(1).and_then(|x| x.split(" ;").next()).unwrap_or("root").trim();
            let orden = m.split("COMMAND=").nth(1).unwrap_or("").trim();
            Some(("sudo".into(), format!("{quien} usó sudo (como {como}): {}", orden.chars().take(200).collect::<String>()), format!("sudo:{quien}:{orden}")))
        }
        "su" if m.contains("session opened for user") => {
            let para = m.split("for user ").nth(1).and_then(|x| x.split('(').next()).unwrap_or("").trim();
            let por = m.split(" by ").nth(1).and_then(|x| x.split('(').next()).unwrap_or("").trim();
            Some(("su".into(), format!("{} entró como {para} con su", if por.is_empty() { "alguien" } else { por }), format!("su:{por}:{para}")))
        }
        "pkexec" if m.contains("Executing command") => {
            let quien = m.split(':').next().unwrap_or("").trim();
            let orden = m.split("COMMAND=").nth(1).map(|x| x.trim_end_matches(']')).unwrap_or("").trim();
            Some(("pkexec".into(), format!("{quien} usó pkexec: {}", orden.chars().take(200).collect::<String>()), format!("pkexec:{quien}:{orden}")))
        }
        // run0 (systemd 256+): no pasa por sudo; systemd anota la unidad que crea con la orden.
        "systemd" if m.starts_with("Starting run-") && m.contains(" - [run0] ") => {
            let orden = m.split(" - [run0] ").nth(1).unwrap_or("").trim_end_matches("...").trim_end_matches('…').trim();
            Some(("run0".into(), format!("Alguien usó run0 (como root): {}", orden.chars().take(200).collect::<String>()), format!("run0:{orden}")))
        }
        // polkit: un usuario se autorizó para hacer algo de administrador (run0, systemd-run, machinectl shell…).
        "polkitd" if m.contains("successfully authenticated as unix-user:") => {
            let quien = m.split("authenticated as unix-user:").nth(1).and_then(|x| x.split_whitespace().next()).unwrap_or("");
            let accion = m.split("for action ").nth(1).and_then(|x| x.split_whitespace().next()).unwrap_or("");
            let orden = m.split('[').nth(1).and_then(|x| x.split(']').next()).unwrap_or("");
            Some(("polkit".into(), format!("{quien} se autorizó con polkit para {accion}{}", if orden.is_empty() { String::new() } else { format!(" ({orden})") }), format!("polkit:{quien}:{accion}")))
        }
        "login" if m.starts_with("ROOT LOGIN") || (m.contains("session opened for user root") && m.starts_with("pam_unix(login")) => {
            let tty = m.split(" on ").nth(1).unwrap_or("la consola").trim_matches(|c| c == '\'' || c == ' ');
            Some(("consola_root".into(), format!("Alguien entró como root en {tty}"), "consola:root".into()))
        }
        "sshd" | "sshd-session" if m.starts_with("Accepted ") && m.contains(" for root from ") => {
            let metodo = m.split_whitespace().nth(1).unwrap_or("");
            let ip = m.split(" from ").nth(1).and_then(|x| x.split_whitespace().next()).unwrap_or("");
            Some(("ssh_root".into(), format!("Sesión de root por SSH desde {ip} ({metodo})"), format!("ssh:{ip}")))
        }
        _ => None,
    }
}

fn arrancar_diario() {
    if DIARIO_EN_MARCHA.swap(true, Ordering::SeqCst) {
        return;
    }
    DIARIO_PARAR.store(false, Ordering::SeqCst);
    std::thread::spawn(|| {
        while !DIARIO_PARAR.load(Ordering::SeqCst) {
            let hijo = std::process::Command::new("journalctl")
                .args(["-f", "-n", "0", "-o", "json", "SYSLOG_IDENTIFIER=sudo", "SYSLOG_IDENTIFIER=su", "SYSLOG_IDENTIFIER=pkexec", "SYSLOG_IDENTIFIER=sshd", "SYSLOG_IDENTIFIER=sshd-session", "SYSLOG_IDENTIFIER=polkitd", "SYSLOG_IDENTIFIER=login", "SYSLOG_IDENTIFIER=systemd"])
                .env_clear()
                .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn();
            let Ok(mut h) = hijo else {
                std::thread::sleep(Duration::from_secs(30));
                continue;
            };
            if let Some(out) = h.stdout.take() {
                for l in BufReader::new(out).lines() {
                    let Ok(l) = l else { break };
                    if DIARIO_PARAR.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Some((tipo, texto, grupo)) = serde_json::from_str::<Value>(&l).ok().as_ref().and_then(leer_linea_diario) {
                        anotar(&tipo, true, &texto, Value::Null, Some(grupo));
                    }
                }
            }
            let _ = h.kill();
            let _ = h.wait();
            std::thread::sleep(Duration::from_secs(3));
        }
        DIARIO_EN_MARCHA.store(false, Ordering::SeqCst);
    });
}

// =====================================================================================================================
// Binario y unidades de Crewdeck; reinicios del equipo
// =====================================================================================================================

static CACHE_HUELLAS: Mutex<Option<HashMap<String, (String, String)>>> = Mutex::new(None);

/// Huella de un archivo: sha256, pero solo se recalcula si cambió su firma rápida (inodo, tamaño, fechas).
fn huella_archivo(r: &Path) -> String {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::metadata(r) else { return "ausente".into() };
    let firma = format!("{}:{}:{}:{}:{}", m.dev(), m.ino(), m.len(), m.mtime_nsec() + m.mtime() * 1_000_000_000, m.ctime_nsec() + m.ctime() * 1_000_000_000);
    let k = r.to_string_lossy().to_string();
    let mut g = CACHE_HUELLAS.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.get_or_insert_with(HashMap::new);
    if let Some((f, h)) = c.get(&k) {
        if *f == firma {
            return h.clone();
        }
    }
    let h = std::fs::read(r).map(|b| hex::encode(Sha256::digest(&b))).unwrap_or_else(|_| "ausente".into());
    c.insert(k, (firma, h.clone()));
    h
}

fn huellas() -> BTreeMap<String, String> {
    use sha2::{Digest, Sha256};
    let mut m = BTreeMap::new();
    let mut rutas: Vec<PathBuf> = VIGILADOS.iter().map(PathBuf::from).collect();
    for d in VIGILADOS_DIR {
        for x in std::fs::read_dir(d).into_iter().flatten().flatten() {
            rutas.push(x.path());
        }
    }
    for r in rutas {
        m.insert(r.to_string_lossy().to_string(), huella_archivo(&r));
    }
    for k in VIGILADOS_KERNEL {
        m.insert(k.to_string(), std::fs::read_to_string(k).map(|v| v.trim().to_string()).unwrap_or_else(|_| "ausente".into()));
    }
    // Lo que systemd usa de verdad para las unidades (drop-ins de cualquier sitio, `systemctl set-property`, entorno…).
    let o = std::process::Command::new("systemctl")
        .args(["show", "-p", "DropInPaths", "-p", "ExecStart", "-p", "ExecStartPre", "-p", "ExecStartPost", "-p", "User", "-p", "Environment", "-p", "EnvironmentFiles", "-p", "FragmentPath", "crewdeck.service", "crewdeck-ayudante.service"])
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("SYSTEMD_PAGER", "")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    if let Some(o) = o.ok().filter(|o| o.status.success()) {
        // Sin los campos que cambian en cada arranque (pid, fechas) de ExecStart.
        let txt: String = String::from_utf8_lossy(&o.stdout).lines().map(|l| l.split(" ; start_time").next().unwrap_or(l).split(" ; pid=").next().unwrap_or(l).to_string()).collect::<Vec<_>>().join("\n");
        m.insert("systemd: crewdeck.service y crewdeck-ayudante.service".into(), hex::encode(Sha256::digest(txt.as_bytes())));
    }
    m
}

fn revisar_huellas() {
    let mut e = estado_guardado();
    let nuevas = huellas();
    // Versión 2: más carpetas de drop-ins, la configuración efectiva y los ajustes del kernel. Con una versión anterior
    // guardada, lo nuevo se toma como referencia sin avisar.
    let misma_version = e["huellas_v"] == 2;
    if let Some(antes) = e["huellas"].as_object().filter(|_| misma_version) {
        for (r, h) in &nuevas {
            let vieja = antes.get(r).and_then(|v| v.as_str()).unwrap_or("ausente");
            if vieja != h {
                let que = if h == "ausente" { "Se borró" } else if vieja == "ausente" { "Apareció" } else { "Cambió" };
                let extra = if r == "/usr/local/bin/crewdeck" { " (si acabas de actualizar Crewdeck, es normal)" } else { "" };
                anotar("integridad", true, &format!("{que} {r}{extra}"), json!({ "ruta": r }), None);
            }
        }
        for r in antes.keys().filter(|r| !nuevas.contains_key(*r)) {
            anotar("integridad", true, &format!("Se borró {r}"), json!({ "ruta": r }), None);
        }
    }
    if e["huellas"] != json!(nuevas) || !misma_version {
        e["huellas"] = json!(nuevas);
        e["huellas_v"] = json!(2);
        escribir_root(ESTADO, &e, 0o600);
    }
}

/// Al arrancar el ayudante con el blindado activo: ¿se reinició el equipo sin Crewdeck?, ¿se cortó el guardia?
fn revisar_arranque() {
    let mut e = estado_guardado();
    let boot = boot_id();
    let antes = e["boot_id"].as_str().unwrap_or("").to_string();
    if !antes.is_empty() && antes != boot {
        if e["reinicio_esperado"].as_str() == Some(antes.as_str()) {
            anotar("reinicio_crewdeck", false, "El equipo se reinició desde Crewdeck", Value::Null, None);
        } else {
            anotar("reinicio", true, "El equipo se reinició o se apagó sin pasar por Crewdeck (alguien lo reinició por fuera, se fue la luz o se colgó)", Value::Null, None);
        }
    } else if antes == boot && e["en_marcha"] == true {
        anotar("guardia_reiniciado", true, "El guardia de Crewdeck se detuvo y volvió a arrancar sin reiniciar el equipo (alguien lo paró o lo mató; si acabas de actualizar Crewdeck, es normal)", Value::Null, None);
    }
    e["boot_id"] = json!(boot);
    e["en_marcha"] = json!(true);
    if let Some(m) = e.as_object_mut() {
        m.remove("reinicio_esperado");
    }
    escribir_root(ESTADO, &e, 0o600);
}

static VIGIA: AtomicBool = AtomicBool::new(false);

fn arrancar_vigia() {
    if VIGIA.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        let mut n = 0u64;
        loop {
        std::thread::sleep(Duration::from_secs(5));
        n += 1;
        if activo() {
            // Cada 5 s: el binario, las unidades y los ajustes del kernel (solo se vuelve a leer lo que cambió); quién es
            // el núcleo y cómo terminó si se reinició.
            revisar_huellas();
            crate::quien::revisar_fondo();
            crate::quien::sembrar_contenedores();
            crate::crudo::revisar();
            crate::boveda::vigilar_montaje();
            if n % 120 == 0 {
                crate::quien::limpiar_contenedores();
            }
            // El guardia murió (no debería): se vuelve a poner.
            if GUARDIA.lock().unwrap_or_else(|e| e.into_inner()).is_some() && !VIVO.load(Ordering::Relaxed) {
                anotar("guardia_caido", true, "El hilo del guardia se paró: se vuelve a arrancar", Value::Null, None);
                parar_guardia();
                let _ = arrancar_guardia();
            }
        }
        }
    });
}

pub fn ptrace_scope() -> Option<u8> {
    std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope").ok()?.trim().parse().ok()
}

/// `kernel.yama.ptrace_scope=3`: nadie (ni root) puede leer la memoria de otro proceso hasta reiniciar.
fn ptrace_3() -> Result<(), String> {
    if ptrace_scope() == Some(3) {
        return Ok(());
    }
    std::fs::write("/proc/sys/kernel/yama/ptrace_scope", "3").map_err(|e| format!("No se pudo poner kernel.yama.ptrace_scope=3: {e}"))
}

// =====================================================================================================================
// Encender y apagar
// =====================================================================================================================

static ARRANQUE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
static INICIO: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

fn arranque() -> String {
    ARRANQUE
        .get_or_init(|| {
            use rand::RngCore;
            let mut b = [0u8; 8];
            rand::rngs::OsRng.fill_bytes(&mut b);
            hex::encode(b)
        })
        .clone()
}

fn encender() -> Result<(), String> {
    no_volcable();
    arrancar_guardia()?;
    // Lectura en crudo de los discos (debugfs, dd, mknod…) y de la memoria del kernel: LSM de BPF.
    if let Err(m) = crate::crudo::encender() {
        anotar("crudo_error", true, &format!("No se puede impedir la lectura en crudo del disco: {m}. Lo demás del modo blindado sí funciona"), Value::Null, Some("crudo_error".into()));
    }
    arrancar_diario();
    arrancar_vigia();
    if let Err(m) = ptrace_3() {
        anotar("ptrace", true, &m, Value::Null, None);
    }
    Ok(())
}

/// Al arrancar el ayudante (después de montar la bóveda).
pub fn al_arrancar() {
    let _ = arranque();
    let _ = INICIO.set(ahora());
    if !activo() {
        return;
    }
    revisar_arranque();
    if let Err(m) = encender() {
        anotar("guardia_error", true, &format!("No se pudo poner el guardia: {m}"), Value::Null, None);
    }
    revisar_huellas();
}

/// `instalar.sh --blindado`: deja esta marca; el ayudante activa el blindado en cuanto conoce al primer administrador.
pub const PENDIENTE: &str = "/etc/crewdeck/blindado-pendiente";

/// Mira la marca del instalador (cada pocos segundos, desde el ayudante).
pub fn activar_si_pendiente() {
    if !Path::new(PENDIENTE).exists() || activo() || !crate::portero::conoce_admins() {
        return;
    }
    match activar("el instalador (--blindado)") {
        Ok(_) => {
            let _ = std::fs::remove_file(PENDIENTE);
        }
        Err(m) => {
            let _ = std::fs::remove_file(PENDIENTE);
            anotar("blindado_error", true, &format!("No se pudo activar el modo blindado que pidió el instalador: {m}. Actívalo en Ajustes → Seguridad"), Value::Null, None);
        }
    }
}

pub fn activar(por: &str) -> Result<Value, String> {
    // secretos/ pasa a su propio sistema de archivos (si no lo estaba ya): es lo que hace la marca robusta.
    crate::boveda::asegurar_imagen()?;
    let mut c = conf();
    c["activo"] = json!(true);
    c["desde"] = json!(ahora());
    c["por"] = json!(por);
    escribir_root(CONF, &c, 0o600);
    let mut e = estado_guardado();
    e["boot_id"] = json!(boot_id());
    e["en_marcha"] = json!(true);
    escribir_root(ESTADO, &e, 0o600);
    encender()?;
    revisar_huellas();
    anotar("blindado", false, &format!("Se activó el modo blindado (lo activó {por})"), Value::Null, None);
    Ok(estado())
}

pub fn desactivar(por: &str, origen: &str) -> Result<Value, String> {
    let mut c = conf();
    c["activo"] = json!(false);
    c["hasta"] = json!(ahora());
    escribir_root(CONF, &c, 0o600);
    parar_guardia();
    crate::crudo::apagar();
    soltar_boveda();
    DIARIO_PARAR.store(true, Ordering::SeqCst);
    let mut e = estado_guardado();
    e["en_marcha"] = json!(false);
    escribir_root(ESTADO, &e, 0o600);
    let donde = if origen == "terminal" { "desde la terminal, con la salida de emergencia" } else { "desde la web" };
    anotar("blindado_apagado", true, &format!("Se desactivó el modo blindado ({donde}, con la contraseña de {por})"), json!({ "origen": origen }), None);
    Ok(estado())
}

pub fn estado() -> Value {
    let c = conf();
    json!({
        "activo": c["activo"] == true,
        "desde": c["desde"],
        "por": c["por"],
        "guardia": GUARDIA.lock().unwrap_or_else(|e| e.into_inner()).is_some() && VIVO.load(Ordering::Relaxed),
        "diario": DIARIO_EN_MARCHA.load(Ordering::Relaxed),
        "marca_boveda": FS_MARCA.load(Ordering::Relaxed),
        "crudo": crate::crudo::estado(),
        "marcas": MARCAS_PUESTAS.load(Ordering::Relaxed),
        "marcas_incompletas": INCOMPLETO.load(Ordering::Relaxed),
        "decisiones": DECISIONES.load(Ordering::Relaxed),
        "denegadas": DENEGADAS.load(Ordering::Relaxed),
        "ptrace_scope": ptrace_scope(),
        "arranque": arranque(),
        "inicio": INICIO.get(),
        "pid": std::process::id(),
        "boot_id": boot_id(),
    })
}

/// Para la salida de emergencia cuando el ayudante no está en marcha: apaga en el archivo y deja el evento.
pub fn desactivar_sin_ayudante(por: &str) {
    let mut c = conf();
    c["activo"] = json!(false);
    c["hasta"] = json!(ahora());
    escribir_root(CONF, &c, 0o600);
    anotar("blindado_apagado", true, &format!("Se desactivó el modo blindado desde la terminal con el ayudante parado (contraseña de {por})"), json!({ "origen": "terminal" }), None);
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn cadena_del_historial() {
        let mut g = Registro { llave: vec![7u8; 32], serie: "abc".into(), ..Default::default() };
        let mut txt = format!("{}\n", cabecera(&g, 0, ""));
        for i in 1..=4 {
            txt.push_str(&eslabon(&mut g, &json!({ "id": i, "seq": i, "texto": format!("evento {i}") })));
            txt.push('\n');
        }
        let c = comprobar(&txt, &g.llave).unwrap();
        assert_eq!(c.evs.len(), 4);
        assert_eq!(c.cabeza(), (g.n, g.h.clone()));
        let (n2, h2) = c.eslabones[1].clone();
        assert!(c.contiene(n2, &h2) && c.contiene(0, ""));
        // Otra llave: nada cuadra.
        assert!(matches!(comprobar(&txt, &[1u8; 32]), Err(Rota::Alterada(_))));
        // Cambiar un texto, quitar una línea del medio o cambiar el orden: rota.
        assert!(matches!(comprobar(&txt.replace("evento 2", "evento X"), &g.llave), Err(Rota::Alterada(_))));
        let l: Vec<&str> = txt.lines().collect();
        let sin = format!("{}\n{}\n{}\n{}\n", l[0], l[1], l[3], l[4]);
        assert!(matches!(comprobar(&sin, &g.llave), Err(Rota::Alterada(_))));
        // Recortar el final cuadra, pero ya no contiene el último eslabón que vio el núcleo.
        let recortado = format!("{}\n{}\n{}\n", l[0], l[1], l[2]);
        let c = comprobar(&recortado, &g.llave).unwrap();
        assert!(!c.contiene(g.n, &g.h));
        // Línea a medias al final (apagón): se ignora.
        assert!(comprobar(&format!("{txt}{{\"n\":5,\"ev\""), &g.llave).is_ok());
        // Historial de antes (sin firmas).
        assert_eq!(comprobar("{\"serie\":\"abc\"}\n{\"id\":1}\n", &g.llave).unwrap_err(), Rota::SinFirma);
        assert_eq!(comprobar("", &g.llave).unwrap_err(), Rota::SinFirma);
        // Cabecera falsa que «empieza» en el último eslabón (para borrar todo lo anterior): sin la llave no cuadra.
        let o = json!({ "serie": "abc", "base_n": g.n, "base_h": g.h, "recientes": [] }).to_string();
        let falsa = format!("{},\"h\":\"{}\"}}\n", &o[..o.len() - 1], "0".repeat(64));
        assert!(matches!(comprobar(&falsa, &g.llave), Err(Rota::Alterada(_))));
        // Compactar: la cabecera nueva empieza en la cabeza y recuerda los eslabones de antes.
        let (bn, bh) = (g.n, g.h.clone());
        let mut nuevo = format!("{}\n", cabecera(&g, bn, &bh));
        nuevo.push_str(&eslabon(&mut g, &json!({ "id": 4, "seq": 5 })));
        nuevo.push('\n');
        let c = comprobar(&nuevo, &g.llave).unwrap();
        assert!(c.contiene(bn, &bh) && c.contiene(n2, &h2) && c.contiene(g.n, &g.h));
        assert_eq!(c.eslabones[0].0, bn + 1);
    }

    #[test]
    fn diario() {
        let s = json!({ "SYSLOG_IDENTIFIER": "sudo", "MESSAGE": "prueba : PWD=/home/prueba ; USER=root ; COMMAND=/usr/bin/cat /var/lib/crewdeck/secretos/ssh" });
        let (t, x, g) = leer_linea_diario(&s).unwrap();
        assert_eq!(t, "sudo");
        assert!(x.contains("prueba usó sudo (como root): /usr/bin/cat /var/lib/crewdeck/secretos/ssh"), "{x}");
        assert!(g.starts_with("sudo:prueba:"));
        assert!(leer_linea_diario(&json!({ "SYSLOG_IDENTIFIER": "sudo", "MESSAGE": "pam_unix(sudo:session): session opened for user root(uid=0) by prueba(uid=1000)" })).is_none());
        let su = json!({ "SYSLOG_IDENTIFIER": "su", "MESSAGE": "pam_unix(su-l:session): session opened for user root(uid=0) by prueba(uid=1000)" });
        assert!(leer_linea_diario(&su).unwrap().1.contains("prueba entró como root con su"));
        let ssh = json!({ "SYSLOG_IDENTIFIER": "sshd-session", "MESSAGE": "Accepted publickey for root from 192.168.122.1 port 50000 ssh2: ED25519 SHA256:x" });
        assert!(leer_linea_diario(&ssh).unwrap().1.contains("Sesión de root por SSH desde 192.168.122.1 (publickey)"));
        assert!(leer_linea_diario(&json!({ "SYSLOG_IDENTIFIER": "sshd", "MESSAGE": "Accepted publickey for prueba from 1.2.3.4 port 1 ssh2" })).is_none());
        let r0 = json!({ "SYSLOG_IDENTIFIER": "systemd", "MESSAGE": "Starting run-p4904-i6312.service - [run0] /usr/bin/bash..." });
        assert_eq!(leer_linea_diario(&r0).unwrap().1, "Alguien usó run0 (como root): /usr/bin/bash");
        assert!(leer_linea_diario(&json!({ "SYSLOG_IDENTIFIER": "systemd", "MESSAGE": "Starting crewdeck-respaldo-1.service - Crewdeck: trabajo de respaldo..." })).is_none());
        let pol = json!({ "SYSLOG_IDENTIFIER": "polkitd", "MESSAGE": "Operator of unix-process:2945:1234 successfully authenticated as unix-user:prueba to gain TEMPORARY authorization for action org.freedesktop.systemd1.manage-units for unix-process:2945:1234 [run0 bash] (owned by unix-user:prueba)" });
        assert_eq!(leer_linea_diario(&pol).unwrap().1, "prueba se autorizó con polkit para org.freedesktop.systemd1.manage-units (run0 bash)");
        let lg = json!({ "SYSLOG_IDENTIFIER": "login", "MESSAGE": "ROOT LOGIN  on '/dev/tty1'" });
        assert_eq!(leer_linea_diario(&lg).unwrap().0, "consola_root");
        let pk = json!({ "SYSLOG_IDENTIFIER": "pkexec", "MESSAGE": "prueba: Executing command [USER=root] [TTY=/dev/pts/0] [CWD=/home/prueba] [COMMAND=/usr/bin/id]" });
        assert!(leer_linea_diario(&pk).unwrap().1.contains("prueba usó pkexec: /usr/bin/id"));
    }

    #[test]
    fn estructuras() {
        assert_eq!(std::mem::size_of::<Meta>(), 24);
        assert_eq!(std::mem::size_of::<Respuesta>(), 8);
        assert!(publico("/etc/crewdeck/minidlna.conf") && !publico("/etc/crewdeck/portero.json") && !publico("/etc/crewdeck/vpn/minidlna.conf"));
    }

    #[test]
    fn cuentas_de_agentes() {
        // El nombre del cgroup ya no cuenta (quien.rs): solo de qué agente es la carpeta montada.
        assert_eq!(super::raiz_de_cuenta("/agentes/3"), Some(3));
        assert_eq!(super::raiz_de_cuenta("/agentes/12/claude"), Some(12));
        assert!(super::raiz_de_cuenta("/agentes").is_none());
        assert!(super::raiz_de_cuenta("/agentes/").is_none());
        assert!(super::raiz_de_cuenta("/agentes/x").is_none());
        assert!(super::raiz_de_cuenta("/agentes/3/../..").is_none());
        assert!(super::raiz_de_cuenta("/").is_none());
        assert!(super::raiz_de_cuenta("/telegram").is_none());
    }

    #[test]
    fn stat_con_parentesis() {
        // El propio proceso: su padre existe y su inicio es un número.
        let (pp, ini) = stat_de(std::process::id() as i32).unwrap();
        assert!(pp > 0 && ini > 0);
    }
}
