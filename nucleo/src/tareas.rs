//! Encargo 51: tareas programadas (PLAN-FASE7 §51; DISENO §5.2 «Más»). Una tarea hace sola, a su hora (cron de 5
//! campos, hora local del servidor), una de tres cosas: una orden en un contenedor (aquí o en un equipo SSH), una orden
//! en un equipo SSH, o un mensaje a agentes en una sala en nombre de quien la creó. Cada vez queda en el historial
//! (salida recortada y con claves tapadas); si falla, abre un aviso `tarea:<id>:fallo` (Telegram) que se cierra en la
//! siguiente vez que salga bien. Crear o cambiar una tarea que ejecuta órdenes pide la contraseña.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

const MAX_SALIDA: usize = 64 * 1024;
const GUARDAR: i64 = 100;
const MAX_POR_HORA: u32 = 12;
const MAX_ORDEN: usize = 2000;
const MAX_MENSAJE: usize = 4000;
static EN_CURSO: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

fn ocupar(t: i64) -> bool {
    EN_CURSO.lock().unwrap_or_else(|x| x.into_inner()).get_or_insert_with(HashSet::new).insert(t)
}
fn soltar(t: i64) {
    if let Some(s) = EN_CURSO.lock().unwrap_or_else(|x| x.into_inner()).as_mut() {
        s.remove(&t);
    }
}
fn corriendo(t: i64) -> bool {
    EN_CURSO.lock().unwrap_or_else(|x| x.into_inner()).as_ref().is_some_and(|s| s.contains(&t))
}

// =====================================================================
// Cron
// =====================================================================

/// Un horario de cron ya leído: un bit por valor permitido de cada campo.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cron {
    min: u64,
    hora: u64,
    dia: u64,
    mes: u64,
    sem: u64,
    dia_todo: bool,
    sem_todo: bool,
}

/// Una hora local ya separada en campos.
#[derive(Debug, PartialEq)]
pub(crate) struct Local {
    min: u32,
    hora: u32,
    dia: u32,
    mes: u32,
    sem: u32,
}

fn campo(t: &str, lo: u32, hi: u32, nombre: &str) -> Result<(u64, bool), String> {
    let malo = || format!("El campo «{nombre}» no es válido: «{t}»");
    let num = |s: &str| -> Result<u32, String> {
        if s.is_empty() || s.len() > 2 || !s.chars().all(|c| c.is_ascii_digit()) {
            return Err(malo());
        }
        s.parse::<u32>().map_err(|_| malo())
    };
    if t.is_empty() {
        return Err(malo());
    }
    let mut bits = 0u64;
    for parte in t.split(',') {
        let (rango, paso) = match parte.split_once('/') {
            Some((r, p)) => (r, num(p)?),
            None => (parte, 1),
        };
        if paso == 0 {
            return Err(malo());
        }
        let (a, b) = if rango == "*" {
            (lo, hi)
        } else if let Some((a, b)) = rango.split_once('-') {
            (num(a)?, num(b)?)
        } else {
            let a = num(rango)?;
            (a, if parte.contains('/') { hi } else { a })
        };
        if a < lo || b > hi || a > b {
            return Err(format!("El campo «{nombre}» va de {lo} a {hi}: «{t}»"));
        }
        let mut x = a;
        while x <= b {
            bits |= 1 << x;
            x += paso;
        }
    }
    Ok((bits, t.starts_with('*')))
}

impl Cron {
    pub(crate) fn leer(s: &str) -> Result<Cron, String> {
        let p: Vec<&str> = s.split_whitespace().collect();
        if p.len() != 5 || s.len() > 120 {
            return Err("El horario lleva 5 campos: minuto, hora, día del mes, mes y día de la semana (por ejemplo «0 3 * * 1»)".into());
        }
        let (min, _) = campo(p[0], 0, 59, "minuto")?;
        let (hora, _) = campo(p[1], 0, 23, "hora")?;
        let (dia, dia_todo) = campo(p[2], 1, 31, "día del mes")?;
        let (mes, _) = campo(p[3], 1, 12, "mes")?;
        let (mut sem, sem_todo) = campo(p[4], 0, 7, "día de la semana")?;
        if sem & (1 << 7) != 0 {
            sem = (sem & !(1 << 7)) | 1;
        }
        if min.count_ones() > MAX_POR_HORA {
            return Err("Como mucho 12 veces por hora (cada 5 minutos)".into());
        }
        Ok(Cron { min, hora, dia, mes, sem, dia_todo, sem_todo })
    }
    fn toca_dia(&self, dia: u32, mes: u32, sem: u32) -> bool {
        if self.mes & (1 << mes) == 0 {
            return false;
        }
        let (d, w) = (self.dia & (1 << dia) != 0, self.sem & (1 << sem) != 0);
        // Como cron: con día del mes y de la semana restringidos, basta con uno.
        if !self.dia_todo && !self.sem_todo {
            d || w
        } else {
            d && w
        }
    }
    pub(crate) fn toca(&self, l: &Local) -> bool {
        self.min & (1 << l.min) != 0 && self.hora & (1 << l.hora) != 0 && self.toca_dia(l.dia, l.mes, l.sem)
    }
    /// Las próximas `n` veces (segundos UTC) después de `desde`, con el desfase local `off`. Busca hasta 4 años (29 de febrero).
    pub(crate) fn proximas(&self, desde: i64, off: i64, n: usize) -> Vec<i64> {
        let mut v = vec![];
        let mut t = (desde + off).div_euclid(60) * 60 + 60;
        let fin = t + 1500 * 86400;
        while t < fin && v.len() < n {
            let l = local(t);
            if !self.toca_dia(l.dia, l.mes, l.sem) {
                t = (t.div_euclid(86400) + 1) * 86400;
                continue;
            }
            if self.hora & (1 << l.hora) == 0 {
                t = (t.div_euclid(3600) + 1) * 3600;
                continue;
            }
            if self.min & (1 << l.min) != 0 {
                v.push(t - off);
            }
            t += 60;
        }
        v
    }
}

/// Días desde 1970-01-01 → (año, mes, día) (algoritmo de Howard Hinnant).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// Segundos «locales» (UTC + desfase) → campos de cron.
pub(crate) fn local(t: i64) -> Local {
    let (dias, s) = (t.div_euclid(86400), t.rem_euclid(86400));
    let (_, mes, dia) = civil(dias);
    Local { min: (s / 60 % 60) as u32, hora: (s / 3600) as u32, dia, mes, sem: (dias + 4).rem_euclid(7) as u32 }
}

/// Desfase de la hora local del servidor respecto a UTC, en segundos (lo sabe SQLite, como en Respaldos).
pub(crate) fn desfase(e: &Estado) -> i64 {
    e.0.datos
        .c()
        .query_row("SELECT CAST(strftime('%s','now','localtime') AS INTEGER) - CAST(strftime('%s','now') AS INTEGER)", [], |r| r.get(0))
        .unwrap_or(0)
}

fn dias_semana(b: u64) -> String {
    const N: [&str; 7] = ["domingos", "lunes", "martes", "miércoles", "jueves", "viernes", "sábados"];
    match b {
        0b011_1110 => return "De lunes a viernes".into(),
        0b100_0001 => return "Los fines de semana".into(),
        0b111_1111 => return "Todos los días".into(),
        _ => {}
    }
    let l: Vec<&str> = [1u32, 2, 3, 4, 5, 6, 0].iter().filter(|d| b & (1 << **d) != 0).map(|d| N[*d as usize]).collect();
    match l.split_last() {
        Some((u, [])) => format!("Los {u}"),
        Some((u, r)) => format!("Los {} y {u}", r.join(", ")),
        None => "Ningún día".into(),
    }
}

/// El horario en palabras, para los casos de los atajos de la web; si no, el cron tal cual.
pub(crate) fn cuando(s: &str, c: &Cron) -> String {
    let p: Vec<&str> = s.split_whitespace().collect();
    if p.len() != 5 {
        return s.to_string();
    }
    let todo = |x: &str| x == "*";
    let unico = |x: &str| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit());
    let n = |x: &str| x.parse::<u32>().unwrap_or(0);
    let hm = format!("{:02}:{:02}", n(p[1]), n(p[0]));
    if todo(p[2]) && todo(p[3]) && todo(p[4]) {
        if let Some(k) = p[0].strip_prefix("*/") {
            if todo(p[1]) && unico(k) {
                return format!("Cada {} minutos", n(k));
            }
        }
        if unico(p[0]) && todo(p[1]) {
            return if n(p[0]) == 0 { "Cada hora en punto".into() } else { format!("Cada hora, en el minuto {}", n(p[0])) };
        }
        if unico(p[0]) && unico(p[1]) {
            return format!("Cada día a las {hm}");
        }
    }
    if unico(p[0]) && unico(p[1]) && todo(p[3]) {
        if todo(p[2]) && !todo(p[4]) {
            return format!("{} a las {hm}", dias_semana(c.sem));
        }
        if unico(p[2]) && todo(p[4]) {
            return format!("El día {} de cada mes a las {hm}", n(p[2]));
        }
    }
    format!("Con el horario «{}»", p.join(" "))
}

// =====================================================================
// Tablas
// =====================================================================

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS tareas (
           id INTEGER PRIMARY KEY AUTOINCREMENT, nombre TEXT NOT NULL UNIQUE COLLATE NOCASE, tipo TEXT NOT NULL, cron TEXT NOT NULL,
           equipo INTEGER, contenedor TEXT, orden TEXT, sala INTEGER, agentes TEXT NOT NULL DEFAULT '[]', mensaje TEXT,
           limite_min INTEGER NOT NULL DEFAULT 10, avisar INTEGER NOT NULL DEFAULT 1, activa INTEGER NOT NULL DEFAULT 1,
           creada INTEGER NOT NULL, por INTEGER NOT NULL, ultimo_minuto INTEGER);
         CREATE TABLE IF NOT EXISTS tareas_historial (
           id INTEGER PRIMARY KEY, tarea INTEGER NOT NULL REFERENCES tareas(id) ON DELETE CASCADE, inicio INTEGER NOT NULL,
           fin INTEGER, estado TEXT NOT NULL, codigo INTEGER, por TEXT NOT NULL, salida TEXT);
         CREATE INDEX IF NOT EXISTS tareas_historial_tarea ON tareas_historial(tarea, id);",
    )?;
    // Si Crewdeck se reinició a media tarea, esa vez no siguió.
    c.execute(
        "UPDATE tareas_historial SET estado='fallo', fin=?1, salida=COALESCE(salida,'')||'Crewdeck se reinició durante la tarea.' WHERE estado='en_curso'",
        [crate::datos::ahora()],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
struct Tarea {
    id: i64,
    nombre: String,
    tipo: String,
    cron: String,
    equipo: Option<i64>,
    contenedor: Option<String>,
    orden: Option<String>,
    sala: Option<i64>,
    agentes: Vec<i64>,
    mensaje: Option<String>,
    limite_min: i64,
    avisar: bool,
    activa: bool,
    creada: i64,
    por: i64,
    ultimo_minuto: Option<i64>,
}

const COLS: &str = "id,nombre,tipo,cron,equipo,contenedor,orden,sala,agentes,mensaje,limite_min,avisar,activa,creada,por,ultimo_minuto";

fn fila(r: &rusqlite::Row) -> rusqlite::Result<Tarea> {
    Ok(Tarea {
        id: r.get(0)?,
        nombre: r.get(1)?,
        tipo: r.get(2)?,
        cron: r.get(3)?,
        equipo: r.get(4)?,
        contenedor: r.get(5)?,
        orden: r.get(6)?,
        sala: r.get(7)?,
        agentes: serde_json::from_str(&r.get::<_, String>(8)?).unwrap_or_default(),
        mensaje: r.get(9)?,
        limite_min: r.get(10)?,
        avisar: r.get::<_, i64>(11)? == 1,
        activa: r.get::<_, i64>(12)? == 1,
        creada: r.get(13)?,
        por: r.get(14)?,
        ultimo_minuto: r.get(15)?,
    })
}

fn tareas(e: &Estado) -> Vec<Tarea> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare(&format!("SELECT {COLS} FROM tareas ORDER BY nombre")) else { return vec![] };
    let v = q.query_map([], fila).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    v
}

fn tarea(e: &Estado, id: i64) -> Option<Tarea> {
    e.0.datos.c().query_row(&format!("SELECT {COLS} FROM tareas WHERE id=?1"), [id], fila).optional().ok().flatten()
}

fn nombre_de(e: &Estado, tabla: &str, col: &str, id: i64) -> Option<String> {
    e.0.datos.c().query_row(&format!("SELECT {col} FROM {tabla} WHERE id=?1"), [id], |r| r.get(0)).optional().ok().flatten()
}

fn vista(e: &Estado, t: &Tarea, ahora: i64, off: i64) -> Value {
    let cron = Cron::leer(&t.cron).ok();
    let ultima = e
        .0
        .datos
        .c()
        .query_row("SELECT id,estado,inicio,fin,codigo FROM tareas_historial WHERE tarea=?1 AND estado!='saltada' ORDER BY id DESC LIMIT 1", [t.id], |r| {
            Ok(json!({ "id": r.get::<_, i64>(0)?, "estado": r.get::<_, String>(1)?, "inicio": r.get::<_, i64>(2)?, "fin": r.get::<_, Option<i64>>(3)?, "codigo": r.get::<_, Option<i64>>(4)? }))
        })
        .optional()
        .ok()
        .flatten();
    json!({
        "id": t.id, "nombre": t.nombre, "tipo": t.tipo, "cron": t.cron,
        "cuando": cron.as_ref().map(|c| cuando(&t.cron, c)).unwrap_or_else(|| t.cron.clone()),
        "proximas": match (&cron, t.activa) { (Some(c), true) => c.proximas(ahora, off, 3), _ => vec![] },
        "equipo": t.equipo.map(|id| json!({ "id": id, "nombre": nombre_de(e, "equipos", "nombre", id) })),
        "contenedor": t.contenedor, "orden": t.orden,
        "sala": t.sala.map(|id| json!({ "id": id, "nombre": nombre_de(e, "salas", "nombre", id) })),
        "agentes": t.agentes.iter().map(|a| json!({ "id": a, "nombre": nombre_de(e, "agentes", "nombre", *a) })).collect::<Vec<_>>(),
        "mensaje": t.mensaje, "limite_min": t.limite_min, "avisar": t.avisar, "activa": t.activa, "creada": t.creada,
        "por": nombre_de(e, "usuarios", "usuario", t.por), "en_curso": corriendo(t.id), "ultima": ultima,
    })
}

// =====================================================================
// Validación
// =====================================================================

#[derive(Deserialize)]
pub struct Pedido {
    nombre: String,
    tipo: String,
    cron: String,
    #[serde(default)]
    equipo: Option<i64>,
    #[serde(default)]
    contenedor: Option<String>,
    #[serde(default)]
    orden: Option<String>,
    #[serde(default)]
    sala: Option<i64>,
    #[serde(default)]
    agentes: Vec<i64>,
    #[serde(default)]
    mensaje: Option<String>,
    #[serde(default = "diez")]
    limite_min: i64,
    #[serde(default = "si")]
    avisar: bool,
    #[serde(default = "si")]
    activa: bool,
    #[serde(default)]
    contrasena: String,
}
fn diez() -> i64 {
    10
}
fn si() -> bool {
    true
}

/// Lo que se guarda, ya limpio: solo los campos de su tipo.
#[derive(Debug, PartialEq)]
struct Limpia {
    nombre: String,
    tipo: String,
    cron: String,
    equipo: Option<i64>,
    contenedor: Option<String>,
    orden: Option<String>,
    sala: Option<i64>,
    agentes: Vec<i64>,
    mensaje: Option<String>,
}

fn orden_valida(o: Option<&str>) -> Result<String, String> {
    let o = o.unwrap_or("").trim();
    if o.is_empty() || o.len() > MAX_ORDEN || o.contains('\0') {
        return Err(format!("Escribe la orden (hasta {MAX_ORDEN} caracteres)"));
    }
    Ok(o.to_string())
}

fn equipo_ssh(e: &Estado, id: i64) -> Result<(), String> {
    if e.0.datos.c().query_row("SELECT 1 FROM equipos WHERE id=?1", [id], |_| Ok(())).is_err() {
        return Err("Ese equipo no existe".into());
    }
    if crate::equipo_agente::es_agente(e, id) {
        return Err("Ese equipo usa el agente de equipo y no admite órdenes: elige uno vinculado por SSH".into());
    }
    Ok(())
}

fn validar(e: &Estado, p: &Pedido) -> Result<Limpia, String> {
    let nombre = p.nombre.trim().to_string();
    if nombre.is_empty() || nombre.chars().count() > 60 {
        return Err("El nombre va de 1 a 60 caracteres".into());
    }
    let cron = p.cron.split_whitespace().collect::<Vec<_>>().join(" ");
    let c = Cron::leer(&cron)?;
    if c.proximas(crate::datos::ahora(), 0, 1).is_empty() {
        return Err("Ese horario no toca nunca (¿un 31 de febrero?)".into());
    }
    if !(1..=120).contains(&p.limite_min) {
        return Err("El límite de tiempo va de 1 a 120 minutos".into());
    }
    let mut l = Limpia { nombre, tipo: p.tipo.clone(), cron, equipo: None, contenedor: None, orden: None, sala: None, agentes: vec![], mensaje: None };
    match p.tipo.as_str() {
        "contenedor" => {
            let n = p.contenedor.as_deref().unwrap_or("").trim();
            if !crate::docker_equipos::nombre_valido(n) {
                return Err("Elige el contenedor".into());
            }
            match p.equipo {
                Some(id) => equipo_ssh(e, id)?,
                None if crate::plataforma::es_android() => return Err("En el teléfono no hay Docker: elige un equipo vinculado por SSH".into()),
                None => {}
            }
            l.equipo = p.equipo;
            l.contenedor = Some(n.to_string());
            l.orden = Some(orden_valida(p.orden.as_deref())?);
        }
        "equipo" => {
            let id = p.equipo.ok_or("Elige el equipo")?;
            equipo_ssh(e, id)?;
            l.equipo = Some(id);
            l.orden = Some(orden_valida(p.orden.as_deref())?);
        }
        "agente" => {
            let sala = p.sala.ok_or("Elige la sala")?;
            if e.0.datos.c().query_row("SELECT 1 FROM salas WHERE id=?1", [sala], |_| Ok(())).is_err() {
                return Err("Esa sala no existe".into());
            }
            let hay = crate::chat::agentes_sala(e, sala).map_err(|x| x.1)?;
            if hay.is_empty() {
                return Err("Esa sala no tiene agentes".into());
            }
            let mut agentes: Vec<i64> = vec![];
            for a in &p.agentes {
                if !hay.iter().any(|x| x.0 == *a) {
                    return Err("Ese agente no está en la sala".into());
                }
                if !agentes.contains(a) {
                    agentes.push(*a);
                }
            }
            let m = p.mensaje.as_deref().unwrap_or("").trim();
            if m.is_empty() || m.chars().count() > MAX_MENSAJE {
                return Err(format!("Escribe el mensaje (hasta {MAX_MENSAJE} caracteres)"));
            }
            l.sala = Some(sala);
            l.agentes = agentes;
            l.mensaje = Some(m.to_string());
        }
        _ => return Err("El tipo es «contenedor», «equipo» o «agente»".into()),
    }
    Ok(l)
}

fn pedir_contrasena(e: &Estado, dir: &SocketAddr, yo: i64, contrasena: &str) -> R<()> {
    if contrasena.is_empty() {
        return Err(error(StatusCode::PRECONDITION_REQUIRED, "Escribe tu contraseña: esta tarea ejecuta órdenes por su cuenta"));
    }
    crate::api::exigir_contrasena(e, dir.ip(), yo, contrasena)
}

fn bd(x: rusqlite::Error) -> crate::api::Error {
    match x {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => error(StatusCode::CONFLICT, "Ya hay una tarea con ese nombre"),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base de datos"),
    }
}

fn cerrar_aviso(e: &Estado, id: i64) {
    crate::monitoreo::cerrar_por_prefijo(e, 0, &format!("tarea:{id}:"));
}

// =====================================================================
// Tareas del sistema (fuera de Crewdeck): solo se muestran
// =====================================================================

/// Una línea de crontab → (horario, usuario, orden). `con_usuario`: /etc/crontab y /etc/cron.d llevan el usuario.
fn linea_cron(l: &str, con_usuario: bool, dueno: &str) -> Option<(String, String, String)> {
    let l = l.trim();
    if l.is_empty() || l.starts_with('#') {
        return None;
    }
    let primera = l.split_whitespace().next()?;
    // Variables (`PATH=…`, `MAILTO=…`), no tareas.
    if !primera.starts_with('@') && primera.contains('=') {
        return None;
    }
    let campos_hora = if primera.starts_with('@') { 1 } else { 5 };
    let mut resto = l;
    let mut hora = vec![];
    for _ in 0..campos_hora {
        let t = resto.trim_start();
        let fin = t.find(char::is_whitespace)?;
        hora.push(&t[..fin]);
        resto = &t[fin..];
    }
    let mut usuario = dueno.to_string();
    if con_usuario {
        let t = resto.trim_start();
        let fin = t.find(char::is_whitespace)?;
        usuario = t[..fin].to_string();
        resto = &t[fin..];
    }
    let orden: String = crate::docker::tapar_claves(resto.trim()).chars().take(300).collect();
    (!orden.is_empty()).then(|| (hora.join(" "), usuario, orden))
}

/// Raíz (ayudante): crontab del sistema, /etc/cron.d y el crontab de cada usuario. Las órdenes van con las claves tapadas.
pub(crate) fn cron_sistema_root() -> Result<Value, String> {
    let mut v = vec![];
    let mut leer = |ruta: &std::path::Path, con_usuario: bool, dueno: &str, origen: &str| {
        let Ok(md) = std::fs::symlink_metadata(ruta) else { return };
        if !md.is_file() || md.len() > 256 * 1024 {
            return;
        }
        for l in std::fs::read_to_string(ruta).unwrap_or_default().lines() {
            if let Some((hora, usuario, orden)) = linea_cron(l, con_usuario, dueno) {
                // Auditoría 2027-01-01: root lee los crontab de todos los usuarios y la web los enseña a los
                // administradores de Crewdeck (que no tienen por qué ser root): contraseñas y tokens, tapados.
                let orden = crate::peticiones::ocultar_secretos(&orden).0;
                v.push(json!({ "horario": hora, "usuario": usuario, "orden": orden, "origen": origen }));
            }
        }
    };
    leer(std::path::Path::new("/etc/crontab"), true, "", "/etc/crontab");
    for (dir, con_usuario) in [("/etc/cron.d", true), ("/var/spool/cron/crontabs", false)] {
        let mut l: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|x| x.path()).collect();
        l.sort();
        for p in l.into_iter().take(200) {
            let n = p.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            if n.starts_with('.') {
                continue;
            }
            let origen = if con_usuario { p.to_string_lossy().to_string() } else { format!("crontab de {n}") };
            leer(&p, con_usuario, &n, &origen);
        }
    }
    Ok(json!(v))
}

/// Las tareas programadas que no son de Crewdeck (cron y timers de systemd), para verlas junto a las suyas.
pub async fn sistema(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (cron, completo) = match crate::ayudante::pedir("cron_sistema", json!({}), Duration::from_secs(10)).await {
        Ok(v) => (v, true),
        Err(_) => (json!([]), false),
    };
    let mut timers = vec![];
    if let Ok(o) = tokio::process::Command::new("systemctl").args(["list-timers", "--all", "--output=json", "--no-pager"]).stdin(Stdio::null()).output().await {
        let us = |x: &Value| x.as_u64().filter(|n| *n > 0).map(|n| n / 1_000_000);
        for t in serde_json::from_slice::<Vec<Value>>(&o.stdout).unwrap_or_default() {
            timers.push(json!({ "unidad": t["unit"], "activa": t["activates"], "proxima": us(&t["next"]), "ultima": us(&t["last"]) }));
        }
    }
    Ok(Json(json!({ "cron": cron, "timers": timers, "cron_completo": completo })))
}

// =====================================================================
// Rutas
// =====================================================================

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (ahora, off) = (crate::datos::ahora(), desfase(&e));
    let v: Vec<Value> = tareas(&e).iter().map(|t| vista(&e, t, ahora, off)).collect();
    Ok(Json(json!({ "tareas": v, "docker_local": !crate::plataforma::es_android() })))
}

pub async fn crear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Pedido>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let l = validar(&e, &p).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    if l.tipo != "agente" {
        pedir_contrasena(&e, &dir, yo.id, &p.contrasena)?;
    }
    let id = {
        let c = e.0.datos.c();
        c.execute(
            "INSERT INTO tareas (nombre,tipo,cron,equipo,contenedor,orden,sala,agentes,mensaje,limite_min,avisar,activa,creada,por) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![l.nombre, l.tipo, l.cron, l.equipo, l.contenedor, l.orden, l.sala, json!(l.agentes).to_string(), l.mensaje, p.limite_min, p.avisar as i64, p.activa as i64, crate::datos::ahora(), yo.id],
        )
        .map_err(bd)?;
        c.last_insert_rowid()
    };
    crate::bitacora::anotar(&e, "tarea", &format!("{} creó la tarea programada «{}» ({})", yo.usuario, l.nombre, l.cron), json!({ "ruta": "tareas" }));
    let t = tarea(&e, id).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer la tarea"))?;
    Ok((StatusCode::CREATED, Json(vista(&e, &t, crate::datos::ahora(), desfase(&e)))))
}

pub async fn cambiar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Pedido>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let v = tarea(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa tarea no existe"))?;
    let l = validar(&e, &p).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let ordenes = l.tipo != v.tipo || l.orden != v.orden || l.equipo != v.equipo || l.contenedor != v.contenedor;
    if l.tipo != "agente" && ordenes {
        pedir_contrasena(&e, &dir, yo.id, &p.contrasena)?;
    }
    // Quien la guarda pasa a ser su dueño: los mensajes a agentes van a su nombre.
    e.0.datos
        .c()
        .execute(
            "UPDATE tareas SET nombre=?2,tipo=?3,cron=?4,equipo=?5,contenedor=?6,orden=?7,sala=?8,agentes=?9,mensaje=?10,limite_min=?11,avisar=?12,activa=?13,por=?14 WHERE id=?1",
            params![id, l.nombre, l.tipo, l.cron, l.equipo, l.contenedor, l.orden, l.sala, json!(l.agentes).to_string(), l.mensaje, p.limite_min, p.avisar as i64, p.activa as i64, yo.id],
        )
        .map_err(bd)?;
    if !p.activa || !p.avisar {
        cerrar_aviso(&e, id);
    }
    let que = if v.activa != p.activa { if p.activa { "encendió" } else { "apagó" } } else { "cambió" };
    crate::bitacora::anotar(&e, "tarea", &format!("{} {que} la tarea programada «{}»", yo.usuario, l.nombre), json!({ "ruta": "tareas" }));
    let t = tarea(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa tarea no existe"))?;
    Ok(Json(vista(&e, &t, crate::datos::ahora(), desfase(&e))))
}

#[derive(Deserialize)]
pub struct Activa {
    activa: bool,
}

/// Encender o apagar sin tocar lo demás (no pide contraseña).
pub async fn activar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Activa>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let t = tarea(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa tarea no existe"))?;
    let _ = e.0.datos.c().execute("UPDATE tareas SET activa=?2 WHERE id=?1", params![id, p.activa as i64]);
    if !p.activa {
        cerrar_aviso(&e, id);
    }
    if t.activa != p.activa {
        crate::bitacora::anotar(&e, "tarea", &format!("{} {} la tarea programada «{}»", yo.usuario, if p.activa { "encendió" } else { "apagó" }, t.nombre), json!({ "ruta": "tareas" }));
    }
    let t = tarea(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa tarea no existe"))?;
    Ok(Json(vista(&e, &t, crate::datos::ahora(), desfase(&e))))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let t = tarea(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa tarea no existe"))?;
    let _ = e.0.datos.c().execute("DELETE FROM tareas WHERE id=?1", [id]);
    cerrar_aviso(&e, id);
    crate::bitacora::anotar(&e, "tarea", &format!("{} quitó la tarea programada «{}»", yo.usuario, t.nombre), json!({ "ruta": "tareas" }));
    Ok(Json(json!({ "ok": true })))
}

pub async fn ahora(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let t = tarea(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa tarea no existe"))?;
    let nombre = t.nombre.clone();
    let hid = lanzar(&e, t, &yo.usuario).ok_or_else(|| error(StatusCode::CONFLICT, "Esa tarea ya está corriendo"))?;
    crate::bitacora::anotar(&e, "tarea", &format!("{} ejecutó a mano la tarea programada «{nombre}»", yo.usuario), json!({ "ruta": "tareas", "historial": hid }));
    Ok(Json(json!({ "historial": hid })))
}

#[derive(Deserialize)]
pub struct PedidoCron {
    cron: String,
}

pub async fn vista_cron(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedidoCron>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let s = p.cron.split_whitespace().collect::<Vec<_>>().join(" ");
    let c = Cron::leer(&s).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let proximas = c.proximas(crate::datos::ahora(), desfase(&e), 3);
    if proximas.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Ese horario no toca nunca (¿un 31 de febrero?)"));
    }
    Ok(Json(json!({ "cron": s, "cuando": cuando(&s, &c), "proximas": proximas })))
}

#[derive(Deserialize)]
pub struct FiltroHistorial {
    tarea: Option<i64>,
    limite: Option<i64>,
}

pub async fn historial(State(e): State<Estado>, h: HeaderMap, Query(q): Query<FiltroHistorial>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let limite = q.limite.unwrap_or(50).clamp(1, 500);
    let c = e.0.datos.c();
    let mut s = c
        .prepare("SELECT h.id,h.tarea,t.nombre,h.inicio,h.fin,h.estado,h.codigo,h.por FROM tareas_historial h LEFT JOIN tareas t ON t.id=h.tarea WHERE (?1 IS NULL OR h.tarea=?1) ORDER BY h.id DESC LIMIT ?2")
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base de datos"))?;
    let v: Vec<Value> = s
        .query_map(params![q.tarea, limite], |r| {
            Ok(json!({ "id": r.get::<_, i64>(0)?, "tarea": r.get::<_, i64>(1)?, "nombre": r.get::<_, Option<String>>(2)?, "inicio": r.get::<_, i64>(3)?,
                "fin": r.get::<_, Option<i64>>(4)?, "estado": r.get::<_, String>(5)?, "codigo": r.get::<_, Option<i64>>(6)?, "por": r.get::<_, String>(7)? }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    Ok(Json(json!({ "historial": v })))
}

pub async fn ver_historial(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    e.0.datos
        .c()
        .query_row(
            "SELECT h.id,h.tarea,t.nombre,h.inicio,h.fin,h.estado,h.codigo,h.por,h.salida,t.tipo FROM tareas_historial h LEFT JOIN tareas t ON t.id=h.tarea WHERE h.id=?1",
            [id],
            |r| {
                Ok(json!({ "id": r.get::<_, i64>(0)?, "tarea": r.get::<_, i64>(1)?, "nombre": r.get::<_, Option<String>>(2)?, "inicio": r.get::<_, i64>(3)?,
                    "fin": r.get::<_, Option<i64>>(4)?, "estado": r.get::<_, String>(5)?, "codigo": r.get::<_, Option<i64>>(6)?, "por": r.get::<_, String>(7)?,
                    "salida": r.get::<_, Option<String>>(8)?.unwrap_or_default(), "tipo": r.get::<_, Option<String>>(9)? }))
            },
        )
        .optional()
        .ok()
        .flatten()
        .map(Json)
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa vez ya no está en el historial"))
}

// =====================================================================
// Ejecución
// =====================================================================

/// Comillas simples para el shell remoto.
fn cs(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Envoltura que corre la orden (`$2`) con `timeout` allí donde se ejecuta, si lo hay: al cortarse por tiempo, Crewdeck
/// deja de esperar y además el proceso no se queda vivo dentro del contenedor o del equipo. Se le dan 2 s más que a
/// Crewdeck para que el motivo del corte sea el nuestro. Primero TERM a todo el grupo y, 5 s después, KILL (con `-s KILL`
/// solo moriría el primer proceso y sus hijos seguirían). La orden y los segundos van como argumentos, nunca interpolados.
const ENVOLTURA: &str = r#"if command -v timeout >/dev/null 2>&1; then exec timeout -k 5 "$1" sh -c "$2"; else exec sh -c "$2"; fi"#;

/// La misma envoltura para un shell remoto (SSH): `sh -c '<envoltura>' sh <segundos> '<orden>'`.
fn envuelta(orden: &str, seg: u64) -> String {
    format!("sh -c {} sh {} {}", cs(ENVOLTURA), seg + 2, cs(orden))
}

/// Tapa claves y se queda con los últimos 64 KB.
fn recortar(s: &str) -> String {
    let t = s.lines().map(crate::docker::tapar_claves).collect::<Vec<_>>().join("\n");
    if t.len() <= MAX_SALIDA {
        return t;
    }
    let mut i = t.len() - MAX_SALIDA;
    while !t.is_char_boundary(i) {
        i += 1;
    }
    format!("… (se recortó el principio)\n{}", &t[i..])
}

async fn en_contenedor_local(c: &str, orden: &str, seg: u64) -> (i32, String) {
    let mut cmd = tokio::process::Command::new("docker");
    let limite = (seg + 2).to_string();
    cmd.args(["exec", c, "sh", "-c", ENVOLTURA, "sh", &limite, orden]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let h = match cmd.spawn() {
        Ok(h) => h,
        Err(_) => return (-1, "No hay Docker en este servidor".into()),
    };
    match tokio::time::timeout(Duration::from_secs(seg), h.wait_with_output()).await {
        Err(_) => (-1, format!("La tarea tardó más de {} min y se cortó", seg / 60)),
        Ok(Err(x)) => (-1, x.to_string()),
        Ok(Ok(o)) => {
            let mut t = String::from_utf8_lossy(&o.stdout).to_string();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                if !t.is_empty() && !t.ends_with('\n') {
                    t.push('\n');
                }
                t.push_str(&err);
            }
            (o.status.code().unwrap_or(-1), t)
        }
    }
}

fn a_agentes(e: &Estado, t: &Tarea) -> (i32, String) {
    let (Some(sala), Some(m)) = (t.sala, t.mensaje.as_deref()) else { return (-1, "A la tarea le falta la sala o el mensaje".into()) };
    let Some(u) = e.0.datos.usuario(t.por) else {
        return (-1, "Quien creó la tarea ya no existe: edítala y guárdala para que los mensajes vayan a tu nombre".into());
    };
    if u.rol != "administrador" {
        return (-1, format!("{} ya no es administrador: edítala y guárdala para que los mensajes vayan a tu nombre", u.usuario));
    }
    match crate::chat::escribir_como(e, sala, &u, m, t.agentes.clone(), &[]) {
        Ok(_) => (0, format!("Mensaje publicado en la sala, a nombre de {}.", u.usuario)),
        Err(x) => (-1, x.1),
    }
}

async fn ejecutar(e: &Estado, t: &Tarea) -> (i32, String) {
    let seg = (t.limite_min.clamp(1, 120) * 60) as u64;
    let orden = t.orden.as_deref().unwrap_or("");
    match t.tipo.as_str() {
        "agente" => a_agentes(e, t),
        "equipo" => match t.equipo {
            Some(id) => crate::equipos::ejecutar(e, id, &envuelta(orden, seg), seg).await,
            None => (-1, "A la tarea le falta el equipo".into()),
        },
        "contenedor" => {
            let c = t.contenedor.as_deref().unwrap_or("");
            if !crate::docker_equipos::nombre_valido(c) {
                return (-1, "Nombre de contenedor no válido".into());
            }
            match t.equipo {
                Some(id) => crate::equipos::ejecutar(e, id, &format!("docker exec {c} {}", envuelta(orden, seg)), seg).await,
                None => en_contenedor_local(c, orden, seg).await,
            }
        }
        _ => (-1, "Tipo de tarea desconocido".into()),
    }
}

fn podar(e: &Estado, tarea: i64) {
    let _ = e.0.datos.c().execute(
        "DELETE FROM tareas_historial WHERE tarea=?1 AND id NOT IN (SELECT id FROM tareas_historial WHERE tarea=?1 ORDER BY id DESC LIMIT ?2)",
        params![tarea, GUARDAR],
    );
}

fn terminar(e: &Estado, t: &Tarea, hid: i64, codigo: i32, salida: &str) {
    let ok = codigo == 0;
    let salida = recortar(salida);
    let _ = e.0.datos.c().execute(
        "UPDATE tareas_historial SET fin=?2, estado=?3, codigo=?4, salida=?5 WHERE id=?1",
        params![hid, crate::datos::ahora(), if ok { "bien" } else { "fallo" }, codigo, salida],
    );
    podar(e, t.id);
    // Lo último que dijo, para el aviso.
    let resumen: String = salida.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("sin salida").trim().chars().take(200).collect();
    let tipo = format!("tarea:{}:fallo", t.id);
    let al_cerrar = format!("la tarea «{}» volvió a salir bien", t.nombre);
    // Puede haber cambiado mientras corría (apagada, sin avisos o quitada).
    let avisar = tarea(e, t.id).is_some_and(|x| x.avisar && x.activa);
    if ok {
        crate::monitoreo::aviso_externo(e, 0, &crate::sistema::nombre_equipo(), &tipo, false, "", &al_cerrar);
    } else {
        let texto = format!("La tarea «{}» falló (código {codigo}): {resumen}", t.nombre);
        crate::bitacora::anotar(e, "tarea", &texto, json!({ "ruta": "tareas", "historial": hid }));
        if avisar {
            crate::monitoreo::aviso_externo(e, 0, &crate::sistema::nombre_equipo(), &tipo, true, &texto, &al_cerrar);
        }
    }
}

/// Lanza una vez la tarea y devuelve el id de esa vez. `None` si ya estaba corriendo (si es del horario, se anota como saltada).
fn lanzar(e: &Estado, t: Tarea, por: &str) -> Option<i64> {
    let ahora = crate::datos::ahora();
    if !ocupar(t.id) {
        if por == "horario" {
            let _ = e.0.datos.c().execute(
                "INSERT INTO tareas_historial (tarea,inicio,fin,estado,por,salida) VALUES (?1,?2,?2,'saltada',?3,'La vez anterior seguía corriendo.')",
                params![t.id, ahora, por],
            );
            podar(e, t.id);
        }
        return None;
    }
    let hid = {
        let c = e.0.datos.c();
        match c.execute("INSERT INTO tareas_historial (tarea,inicio,estado,por) VALUES (?1,?2,'en_curso',?3)", params![t.id, ahora, por]) {
            Ok(_) => c.last_insert_rowid(),
            Err(_) => {
                drop(c);
                soltar(t.id);
                return None;
            }
        }
    };
    let e2 = e.clone();
    tokio::spawn(async move {
        let (codigo, salida) = ejecutar(&e2, &t).await;
        terminar(&e2, &t, hid, codigo, &salida);
        soltar(t.id);
    });
    Some(hid)
}

/// Lanza las tareas activas a las que les toca el minuto `ahora` (una sola vez por minuto).
fn revisar(e: &Estado, ahora: i64) {
    let minuto = ahora.div_euclid(60);
    let l = local(minuto * 60 + desfase(e));
    for t in tareas(e) {
        if !t.activa || t.ultimo_minuto == Some(minuto) {
            continue;
        }
        let Ok(c) = Cron::leer(&t.cron) else { continue };
        if !c.toca(&l) {
            continue;
        }
        let _ = e.0.datos.c().execute("UPDATE tareas SET ultimo_minuto=?2 WHERE id=?1", params![t.id, minuto]);
        lanzar(e, t, "horario");
    }
}

/// Cada minuto, en el segundo 1.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        loop {
            let s = crate::datos::ahora().rem_euclid(60);
            tokio::time::sleep(Duration::from_secs((61 - s) as u64)).await;
            revisar(&e, crate::datos::ahora());
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn campos_del_cron() {
        let c = Cron::leer("*/15 8-18/2 * * 1-5").unwrap();
        assert_eq!(c.min, (1 << 0) | (1 << 15) | (1 << 30) | (1 << 45));
        assert_eq!(c.hora, (1 << 8) | (1 << 10) | (1 << 12) | (1 << 14) | (1 << 16) | (1 << 18));
        assert_eq!(c.sem, 0b011_1110);
        assert!(c.dia_todo && !c.sem_todo);
        assert_eq!(Cron::leer("0 3 * * 7").unwrap().sem, 1, "7 es domingo");
        assert_eq!(Cron::leer("0 3 * * 0,7").unwrap().sem, 1);
        assert_eq!(Cron::leer("5,10 *  *   * *").unwrap().min, (1 << 5) | (1 << 10));
        assert_eq!(Cron::leer("30/10 * * * *").unwrap().min, (1 << 30) | (1 << 40) | (1 << 50));
        for malo in ["", "* * * *", "* * * * * *", "60 * * * *", "0 24 * * *", "0 0 0 * *", "0 0 * 13 *", "0 0 * * 8", "a * * * *", "*/0 * * * *", "5-1 * * * *", "-1 * * * *", "+5 * * * *", "0 0 1,,2 * *", "100 * * * *"] {
            assert!(Cron::leer(malo).is_err(), "{malo}");
        }
        assert!(Cron::leer("* * * * *").is_err(), "más de 12 por hora");
        assert!(Cron::leer("*/4 * * * *").is_err());
        assert!(Cron::leer("*/5 * * * *").is_ok());
    }

    #[test]
    fn fechas() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(20_808), (2026, 12, 21));
        // 2026-12-21 (lunes) 13:07 UTC
        let t = 20_808 * 86400 + 13 * 3600 + 7 * 60;
        assert_eq!(local(t), Local { min: 7, hora: 13, dia: 21, mes: 12, sem: 1 });
        assert_eq!(local(t - 7 * 3600).hora, 6, "UTC-7");
    }

    #[test]
    fn proximas_veces() {
        let lunes_13 = 20_808 * 86400 + 13 * 3600 + 7 * 60;
        let off = -7 * 3600;
        // Cada día a las 03:00 hora local → 10:00 UTC del día siguiente.
        let v = Cron::leer("0 3 * * *").unwrap().proximas(lunes_13, off, 3);
        assert_eq!(v, vec![20_809 * 86400 + 10 * 3600, 20_810 * 86400 + 10 * 3600, 20_811 * 86400 + 10 * 3600]);
        // De lunes a viernes a las 08:30 locales, desde el viernes 25 a mediodía: el lunes 28.
        let viernes = 20_812 * 86400 + 19 * 3600;
        assert_eq!(Cron::leer("30 8 * * 1-5").unwrap().proximas(viernes, off, 1), vec![20_815 * 86400 + 15 * 3600 + 30 * 60]);
        // Día del mes o de la semana: el 1 o los domingos.
        let v = Cron::leer("0 0 1 * 0").unwrap().proximas(lunes_13, 0, 3);
        assert_eq!(v, vec![20_814 * 86400, 20_819 * 86400, 20_821 * 86400], "domingo 27, viernes 1 de enero y domingo 3");
        // 29 de febrero: la próxima es en 2028.
        let v = Cron::leer("0 12 29 2 *").unwrap().proximas(lunes_13, 0, 1);
        assert_eq!(civil(v[0].div_euclid(86400)), (2028, 2, 29));
        assert!(Cron::leer("0 0 31 2 *").unwrap().proximas(lunes_13, 0, 1).is_empty());
        // Cada 15 minutos, la siguiente es en el siguiente cuarto.
        assert_eq!(Cron::leer("*/15 * * * *").unwrap().proximas(lunes_13, 0, 2), vec![lunes_13 + 8 * 60, lunes_13 + 23 * 60]);
    }

    #[test]
    fn en_palabras() {
        let w = |s: &str| cuando(s, &Cron::leer(s).unwrap());
        assert_eq!(w("0 3 * * *"), "Cada día a las 03:00");
        assert_eq!(w("30 8 * * 1-5"), "De lunes a viernes a las 08:30");
        assert_eq!(w("0 22 * * 1,3,5"), "Los lunes, miércoles y viernes a las 22:00");
        assert_eq!(w("0 9 * * 0"), "Los domingos a las 09:00");
        assert_eq!(w("0 9 * * 6,0"), "Los fines de semana a las 09:00");
        assert_eq!(w("15 4 1 * *"), "El día 1 de cada mes a las 04:15");
        assert_eq!(w("0 * * * *"), "Cada hora en punto");
        assert_eq!(w("20 * * * *"), "Cada hora, en el minuto 20");
        assert_eq!(w("*/10 * * * *"), "Cada 10 minutos");
        assert_eq!(w("0 8-18/2 * * *"), "Con el horario «0 8-18/2 * * *»");
    }

    #[test]
    fn salida_y_comillas() {
        assert_eq!(cs("echo 'hola'; ls"), r"'echo '\''hola'\''; ls'");
        let e = envuelta("echo 'x' $HOME", 60);
        assert!(e.starts_with("sh -c 'if command -v timeout") && e.ends_with(r" sh 62 'echo '\''x'\'' $HOME'"), "{e}");
        let largo = "ñ".repeat(MAX_SALIDA);
        let r = recortar(&largo);
        assert!(r.starts_with("… (se recortó el principio)") && r.len() <= MAX_SALIDA + 40);
        assert!(!recortar("password=secreto123").contains("secreto123"));
    }
}

#[cfg(test)]
mod pruebas_cron_sistema {
    use super::linea_cron;
    #[test]
    fn lineas() {
        assert_eq!(linea_cron("30 3 * * * sh $HOME/x.sh >> log 2>&1 # forgejo", false, "trabajo"), Some(("30 3 * * *".into(), "trabajo".into(), "sh $HOME/x.sh >> log 2>&1 # forgejo".into())));
        assert_eq!(linea_cron("17 *\t* * *\troot    cd / && run-parts --report /etc/cron.hourly", true, ""), Some(("17 * * * *".into(), "root".into(), "cd / && run-parts --report /etc/cron.hourly".into())));
        assert_eq!(linea_cron("@reboot /usr/bin/algo", false, "ana").map(|x| x.0), Some("@reboot".into()));
        assert_eq!(linea_cron("MAILTO=\"\"", false, "ana"), None);
        assert_eq!(linea_cron("# comentario", false, "ana"), None);
        assert!(!linea_cron("0 1 * * * curl -H 'token: abc123' x", false, "ana").unwrap().2.contains("abc123"));
    }
}
