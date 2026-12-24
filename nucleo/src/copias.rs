//! Encargo 53: copiar o migrar datos entre fuentes (discos, carpetas, nubes) con comprobación (PLAN-FASE7 §53).
//! Lo corre el núcleo con rclone, como el usuario de Crewdeck: las nubes van directo (`n<id>:ruta`), sin el montaje.
//! «Migrar» copia, comprueba y solo si todo cuadra borra el origen.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_A_LA_VEZ: usize = 2;
const MAX_DIFERENCIAS: usize = 50;
const MAX_REGISTRO: usize = 32 * 1024;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS copias (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            origen TEXT NOT NULL,
            destino TEXT NOT NULL,
            modo TEXT NOT NULL,
            estado TEXT NOT NULL,
            por TEXT NOT NULL DEFAULT '',
            creada INTEGER NOT NULL,
            fin INTEGER,
            bytes INTEGER NOT NULL DEFAULT 0,
            total_bytes INTEGER NOT NULL DEFAULT 0,
            archivos INTEGER NOT NULL DEFAULT 0,
            total_archivos INTEGER NOT NULL DEFAULT 0,
            velocidad REAL NOT NULL DEFAULT 0,
            errores INTEGER NOT NULL DEFAULT 0,
            diferencias TEXT NOT NULL DEFAULT '[]',
            error TEXT,
            registro TEXT NOT NULL DEFAULT ''
        );",
    )
}

/// Las que estaban en marcha cuando Crewdeck se paró ya no siguen.
pub fn al_arrancar(e: &Estado) {
    let _ = e.0.datos.c().execute(
        "UPDATE copias SET estado='fallo', error='Crewdeck se reinició mientras corría', fin=?1 WHERE estado IN ('en_curso','comprobando','borrando')",
        [crate::datos::ahora()],
    );
}

/// id → aviso para cancelar.
static EN_MARCHA: Mutex<Option<HashMap<i64, tokio::sync::watch::Sender<bool>>>> = Mutex::new(None);

fn en_marcha() -> std::sync::MutexGuard<'static, Option<HashMap<i64, tokio::sync::watch::Sender<bool>>>> {
    EN_MARCHA.lock().unwrap_or_else(|e| e.into_inner())
}

/// ¿Alguna copia en marcha usa esta nube?
pub fn en_uso(e: &Estado, nube: i64) -> bool {
    let ids: Vec<i64> = en_marcha().as_ref().map(|m| m.keys().copied().collect()).unwrap_or_default();
    let f = format!("nube:{nube}");
    ids.into_iter().any(|id| {
        e.0.datos
            .c()
            .query_row("SELECT origen, destino FROM copias WHERE id=?1", [id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .is_ok_and(|(o, d)| o.contains(&format!("\"{f}\"")) || d.contains(&format!("\"{f}\"")))
    })
}

// ---------- A dónde ----------

#[derive(Deserialize, Clone)]
pub struct Lado {
    #[serde(default)]
    fuente: String,
    #[serde(default)]
    ruta: String,
    /// Solo en el destino: una carpeta nueva (o existente) dentro de `ruta`.
    #[serde(default)]
    subcarpeta: String,
}

struct Resuelto {
    /// Lo que se le pasa a rclone.
    rclone: String,
    /// Ruta local real (si no es una nube), para ver solapes.
    local: Option<PathBuf>,
    texto: String,
}

fn nombre_simple(n: &str) -> bool {
    !n.is_empty() && n.len() <= 255 && n != "." && n != ".." && !n.chars().any(|c| c == '/' || c == ':' || c.is_control())
}

fn limpiar(r: &str) -> R<String> {
    let r = r.trim().trim_matches('/');
    if r.len() > 1000 || r.split('/').any(|x| x == ".." || x == ".") || r.chars().any(|c| c.is_control() || c == '\\') {
        return Err(error(StatusCode::BAD_REQUEST, "Ruta no válida"));
    }
    Ok(r.to_string())
}

fn resolver(e: &Estado, l: &Lado, destino: bool) -> R<Resuelto> {
    let ruta = limpiar(&l.ruta)?;
    let sub = l.subcarpeta.trim();
    if destino && !sub.is_empty() && !nombre_simple(sub) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre de la carpeta nueva no es válido"));
    }
    let unir = |a: &str, b: &str| if a.is_empty() || a.ends_with(':') { format!("{a}{b}") } else if b.is_empty() { a.to_string() } else { format!("{a}/{b}") };
    if let Some(id) = l.fuente.strip_prefix("nube:").and_then(|x| x.parse::<i64>().ok()) {
        let n = crate::nubes::nube(e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nube no existe"))?;
        let mut r = unir(&crate::nubes::remoto(&n), &ruta);
        let mut texto = format!("{} /{}", n.nombre, ruta);
        if destino && !sub.is_empty() {
            r = unir(&r, sub);
            texto = format!("{}/{sub}", texto.trim_end_matches('/'));
        }
        return Ok(Resuelto { rclone: r, local: None, texto });
    }
    if l.fuente == "personal" || l.fuente.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Elige un disco, una carpeta o una nube"));
    }
    let mut p = crate::archivos::ruta_real(e, &l.fuente, &ruta)?;
    if destino && !p.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "El destino tiene que ser una carpeta"));
    }
    if !destino && !p.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "El origen tiene que ser una carpeta"));
    }
    let nombre_fuente = l.fuente.clone();
    if destino && !sub.is_empty() {
        p.push(sub);
    }
    let texto = format!("{} {}", nombre_fuente, p.display());
    Ok(Resuelto { rclone: p.to_string_lossy().into_owned(), local: Some(p), texto })
}

/// Nombre que se ve de una fuente («Fotos (disco)», nombre de la nube…).
fn nombre_de(e: &Estado, l: &Lado) -> String {
    let base = if let Some(id) = l.fuente.strip_prefix("nube:").and_then(|x| x.parse::<i64>().ok()) {
        crate::nubes::nube(e, id).map(|n| n.nombre).unwrap_or_else(|| "nube quitada".into())
    } else if let Some(n) = l.fuente.strip_prefix("disco:") {
        n.to_string()
    } else if let Some(id) = l.fuente.strip_prefix("carpeta:").and_then(|x| x.parse::<i64>().ok()) {
        e.0.datos.c().query_row("SELECT nombre FROM carpetas WHERE id=?1", [id], |r| r.get(0)).unwrap_or_else(|_| "carpeta".into())
    } else {
        l.fuente.clone()
    };
    let r = l.ruta.trim().trim_matches('/');
    let s = l.subcarpeta.trim();
    [base, r.to_string(), s.to_string()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("/")
}

// ---------- Lista ----------

/// La fila tal cual (con la base tomada: aquí no se consulta nada más). Los nombres se ponen luego con `con_nombres`.
fn ver_fila(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let o: Value = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or(json!({}));
    let d: Value = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(json!({}));
    Ok(json!({
        "id": r.get::<_, i64>(0)?, "origen": o, "destino": d,
        "modo": r.get::<_, String>(3)?, "estado": r.get::<_, String>(4)?, "por": r.get::<_, String>(5)?, "creada": r.get::<_, i64>(6)?, "fin": r.get::<_, Option<i64>>(7)?,
        "bytes": r.get::<_, i64>(8)?, "total_bytes": r.get::<_, i64>(9)?, "archivos": r.get::<_, i64>(10)?, "total_archivos": r.get::<_, i64>(11)?,
        "velocidad": r.get::<_, f64>(12)?, "errores": r.get::<_, i64>(13)?,
        "diferencias": serde_json::from_str::<Value>(&r.get::<_, String>(14)?).unwrap_or(json!([])), "error": r.get::<_, Option<String>>(15)?,
        "registro": r.get::<_, String>(16)?,
    }))
}
fn con_nombres(e: &Estado, mut v: Value) -> Value {
    let lado = |v: &Value| Lado { fuente: v["fuente"].as_str().unwrap_or("").into(), ruta: v["ruta"].as_str().unwrap_or("").into(), subcarpeta: v["subcarpeta"].as_str().unwrap_or("").into() };
    let (o, d) = (nombre_de(e, &lado(&v["origen"])), nombre_de(e, &lado(&v["destino"])));
    v["origen_texto"] = json!(o);
    v["destino_texto"] = json!(d);
    v
}
const COLS: &str = "id,origen,destino,modo,estado,por,creada,fin,bytes,total_bytes,archivos,total_archivos,velocidad,errores,diferencias,error,registro";

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let filas: Vec<Value> = {
        let c = e.0.datos.c();
        let mut q = c.prepare(&format!("SELECT {COLS} FROM copias ORDER BY id DESC LIMIT 50")).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?;
        let v = q.query_map([], ver_fila).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    // Sin el registro en la lista (va en el detalle).
    let filas: Vec<Value> = filas
        .into_iter()
        .map(|mut x| {
            if let Some(o) = x.as_object_mut() {
                o.remove("registro");
            }
            con_nombres(&e, x)
        })
        .collect();
    Ok(Json(json!({ "copias": filas, "max_a_la_vez": MAX_A_LA_VEZ })))
}

fn copia(e: &Estado, id: i64) -> Option<Value> {
    let v = e.0.datos.c().query_row(&format!("SELECT {COLS} FROM copias WHERE id=?1"), [id], ver_fila).optional().ok().flatten();
    v.map(|v| con_nombres(e, v))
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    copia(&e, id).map(Json).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa copia no existe"))
}

// ---------- Empezar ----------

#[derive(Deserialize)]
pub struct Pedido {
    origen: Lado,
    destino: Lado,
    #[serde(default)]
    modo: String,
}

pub async fn crear(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Pedido>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    if !["copiar", "migrar"].contains(&p.modo.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Elige copiar o migrar"));
    }
    if crate::nubes::version().await.is_none() {
        return Err(error(StatusCode::CONFLICT, crate::nubes::FALTA));
    }
    let o = resolver(&e, &p.origen, false)?;
    let d = resolver(&e, &p.destino, true)?;
    // Ni el destino dentro del origen ni al revés.
    let solapa = match (&o.local, &d.local) {
        (Some(a), Some(b)) => a.starts_with(b) || b.starts_with(a),
        (None, None) => {
            let (a, b) = (format!("{}/", o.rclone.trim_end_matches('/')), format!("{}/", d.rclone.trim_end_matches('/')));
            let a = a.replace(":/", ":");
            let b = b.replace(":/", ":");
            a.starts_with(&b) || b.starts_with(&a)
        }
        _ => false,
    };
    if solapa {
        return Err(error(StatusCode::BAD_REQUEST, "El destino no puede estar dentro del origen (ni al revés)"));
    }
    let id = {
        let mut m = en_marcha();
        let m = m.get_or_insert_with(HashMap::new);
        if m.len() >= MAX_A_LA_VEZ {
            return Err(error(StatusCode::CONFLICT, &format!("Ya hay {MAX_A_LA_VEZ} copias en marcha: espera a que termine una")));
        }
        let c = e.0.datos.c();
        let lado = |l: &Lado| json!({ "fuente": l.fuente, "ruta": l.ruta.trim().trim_matches('/'), "subcarpeta": l.subcarpeta.trim() }).to_string();
        c.execute(
            "INSERT INTO copias (origen,destino,modo,estado,por,creada) VALUES (?1,?2,?3,'en_curso',?4,?5)",
            params![lado(&p.origen), lado(&p.destino), p.modo, yo.usuario, crate::datos::ahora()],
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
        let id = c.last_insert_rowid();
        let (tx, rx) = tokio::sync::watch::channel(false);
        m.insert(id, tx);
        tokio::spawn(correr(e.clone(), id, o.rclone.clone(), d.rclone.clone(), p.modo.clone(), rx));
        id
    };
    crate::bitacora::anotar(&e, "sistema", &format!("{} empezó a {} {} → {}", yo.usuario, p.modo, o.texto, d.texto), json!({ "ruta": "archivos/copias", "copia": id }));
    Ok((StatusCode::CREATED, Json(copia(&e, id).unwrap_or(json!({ "id": id })))))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let tx = en_marcha().as_ref().and_then(|m| m.get(&id).cloned());
    if let Some(tx) = tx {
        let _ = tx.send(true);
        return Ok(Json(json!({ "cancelando": true })));
    }
    let n = e.0.datos.c().execute("DELETE FROM copias WHERE id=?1", [id]).unwrap_or(0);
    if n == 0 {
        return Err(error(StatusCode::NOT_FOUND, "Esa copia no existe"));
    }
    crate::monitoreo::cerrar_por_prefijo(&e, 0, &format!("copia:{id}:"));
    Ok(Json(json!({ "ok": true })))
}

// ---------- El trabajo ----------

/// Lo que dice una línea de `--use-json-log`: las cifras (si es de estadísticas) o el mensaje.
pub fn leer_linea(l: &str) -> (Option<Value>, Option<String>) {
    let Ok(v) = serde_json::from_str::<Value>(l) else { return (None, (!l.trim().is_empty()).then(|| l.trim().to_string())) };
    let st = v.get("stats").filter(|s| s.is_object()).map(|s| {
        json!({
            "bytes": s["bytes"].as_i64().unwrap_or(0), "total_bytes": s["totalBytes"].as_i64().unwrap_or(0),
            "archivos": s["transfers"].as_i64().unwrap_or(0), "total_archivos": s["totalTransfers"].as_i64().unwrap_or(0),
            "velocidad": s["speed"].as_f64().unwrap_or(0.0), "errores": s["errors"].as_i64().unwrap_or(0),
        })
    });
    if st.is_some() {
        return (st, None);
    }
    let msg = v["msg"].as_str().unwrap_or("").trim();
    let obj = v["object"].as_str().unwrap_or("");
    let nivel = v["level"].as_str().unwrap_or("");
    let txt = if obj.is_empty() { msg.to_string() } else { format!("{obj}: {msg}") };
    (None, (!txt.is_empty()).then(|| format!("{}{}", if nivel == "error" { "ERROR " } else { "" }, txt)))
}

/// Las diferencias de `rclone check --combined -`: todo lo que no es «= ».
pub fn diferencias(salida: &str) -> Vec<String> {
    salida
        .lines()
        .filter(|l| l.len() > 2 && !l.starts_with("= "))
        .map(|l| {
            let (s, r) = l.split_at(2);
            match s.trim() {
                "-" => format!("Falta en el destino: {r}"),
                "+" => format!("Solo en el destino: {r}"),
                "*" => format!("Distinto: {r}"),
                "!" => format!("No se pudo comprobar: {r}"),
                _ => l.to_string(),
            }
        })
        .collect()
}

fn anotar(e: &Estado, id: i64, sql: &str, p: &[&dyn rusqlite::ToSql]) {
    let mut v: Vec<&dyn rusqlite::ToSql> = vec![&id];
    v.extend_from_slice(p);
    let _ = e.0.datos.c().execute(sql, v.as_slice());
}

struct Salida {
    codigo: Option<i32>,
    stdout: String,
    ultimo_error: Option<String>,
}

/// Corre rclone mirando el aviso de cancelar. Va guardando el avance y el registro.
async fn rclone(e: &Estado, id: i64, args: &[String], cancelar: &mut tokio::sync::watch::Receiver<bool>, registro: &mut String) -> Result<Salida, ()> {
    use tokio::io::AsyncBufReadExt;
    let datos = e.0.config.datos.clone();
    let mut c = tokio::process::Command::new(crate::nubes::rclone());
    c.args(args).arg("--config").arg(crate::nubes::conf(&datos)).env("RCLONE_ASK_PASSWORD", "false");
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let Ok(mut h) = c.spawn() else {
        registro.push_str("ERROR No se pudo lanzar rclone\n");
        return Ok(Salida { codigo: None, stdout: String::new(), ultimo_error: Some("No se pudo lanzar rclone".into()) });
    };
    let mut out = h.stdout.take().expect("stdout");
    let lector = tokio::spawn(async move {
        // Se lee todo (si no, rclone se cortaría); de lo que cuadra («= …») no se guarda nada.
        let mut s = String::new();
        let mut l = tokio::io::BufReader::new(&mut out).lines();
        while let Ok(Some(x)) = l.next_line().await {
            if !x.starts_with("= ") && s.len() < 1024 * 1024 {
                s.push_str(&x);
                s.push('\n');
            }
        }
        s
    });
    let mut err = tokio::io::BufReader::new(h.stderr.take().expect("stderr")).lines();
    let mut ultimo_error = None;
    loop {
        tokio::select! {
            l = err.next_line() => match l {
                Ok(Some(l)) => {
                    let (st, msg) = leer_linea(&l);
                    if let Some(s) = st {
                        anotar(e, id, "UPDATE copias SET bytes=?2,total_bytes=?3,archivos=?4,total_archivos=?5,velocidad=?6,errores=?7 WHERE id=?1",
                            &[&s["bytes"].as_i64(), &s["total_bytes"].as_i64(), &s["archivos"].as_i64(), &s["total_archivos"].as_i64(), &s["velocidad"].as_f64(), &s["errores"].as_i64()]);
                    }
                    if let Some(m) = msg {
                        let m = crate::docker::tapar_claves(&m);
                        if m.starts_with("ERROR ") {
                            ultimo_error = Some(m[6..].chars().take(300).collect());
                        }
                        if registro.len() < MAX_REGISTRO {
                            registro.push_str(&m);
                            registro.push('\n');
                        }
                    }
                }
                _ => break,
            },
            _ = cancelar.changed() => {
                let _ = h.kill().await;
                return Err(());
            }
        }
    }
    let st = tokio::select! {
        s = h.wait() => s.ok(),
        _ = cancelar.changed() => { let _ = h.kill().await; return Err(()); }
    };
    let stdout = lector.await.unwrap_or_default();
    Ok(Salida { codigo: st.and_then(|s| s.code()), stdout, ultimo_error })
}

/// Archivo temporal con lo comprobado; se borra al terminar, pase lo que pase.
struct Lista(PathBuf);
impl Drop for Lista {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn correr(e: Estado, id: i64, o: String, d: String, modo: String, mut cancelar: tokio::sync::watch::Receiver<bool>) {
    let comunes = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut registro = String::new();
    let fin = |e: &Estado, estado: &str, error: Option<String>, dif: &[String], registro: &str| {
        let dif: Vec<&String> = dif.iter().take(MAX_DIFERENCIAS).collect();
        anotar(e, id, "UPDATE copias SET estado=?2, error=?3, diferencias=?4, registro=?5, fin=?6 WHERE id=?1",
            &[&estado, &error, &json!(dif).to_string(), &registro.chars().rev().take(MAX_REGISTRO).collect::<String>().chars().rev().collect::<String>(), &crate::datos::ahora()]);
    };
    let terminar = |e: &Estado| {
        if let Some(m) = en_marcha().as_mut() {
            m.remove(&id);
        }
        let _ = e;
    };

    // 1. Copiar.
    let mut a = comunes(&["copy", &o, &d, "--use-json-log", "--stats", "2s", "--stats-log-level", "NOTICE", "-v", "--low-level-retries", "3", "--retries", "2"]);
    a.push("--create-empty-src-dirs".into());
    let r = rclone(&e, id, &a, &mut cancelar, &mut registro).await;
    let Ok(s) = r else {
        fin(&e, "cancelada", None, &[], &registro);
        terminar(&e);
        return;
    };
    if s.codigo != Some(0) {
        let m = s.ultimo_error.unwrap_or_else(|| format!("rclone terminó con el código {}", s.codigo.unwrap_or(-1)));
        fin(&e, "fallo", Some(m.clone()), &[], &registro);
        avisar(&e, id, &format!("La copia {id} falló: {m}"));
        terminar(&e);
        return;
    }

    // 2. Comprobar.
    anotar(&e, id, "UPDATE copias SET estado='comprobando' WHERE id=?1", &[]);
    registro.push_str("— Comprobando —\n");
    // Lo que cuadra se apunta en un archivo: al migrar se borra eso y nada más.
    let lista = Lista(e.0.config.datos.join("cache").join(format!("copia-{id}.txt")));
    if let Some(p) = lista.0.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let _ = std::fs::remove_file(&lista.0);
    let mut a = comunes(&["check", &o, &d, "--one-way", "--combined", "-", "--use-json-log"]);
    if modo == "migrar" {
        a.extend(["--match".to_string(), lista.0.to_string_lossy().into_owned()]);
    }
    let Ok(s) = rclone(&e, id, &a, &mut cancelar, &mut registro).await else {
        fin(&e, "cancelada", None, &[], &registro);
        terminar(&e);
        return;
    };
    let dif = diferencias(&s.stdout);
    if !dif.is_empty() || s.codigo != Some(0) {
        let m = if dif.is_empty() { s.ultimo_error.unwrap_or_else(|| "La comprobación no terminó bien".into()) } else { format!("{} diferencias al comprobar", dif.len()) };
        fin(&e, "con_diferencias", Some(m.clone()), &dif, &registro);
        avisar(&e, id, &format!("La copia {id} terminó con diferencias: {m}{}", if modo == "migrar" { ". No se borró nada del origen" } else { "" }));
        terminar(&e);
        return;
    }

    // 3. Migrar: borrar el origen (solo con la comprobación bien).
    if modo == "migrar" {
        anotar(&e, id, "UPDATE copias SET estado='borrando' WHERE id=?1", &[]);
        registro.push_str("— Borrando el origen —\n");
        // Solo lo comprobado: un archivo que llegó al origen después se queda ahí. Sin la lista no se borra nada.
        if !lista.0.is_file() {
            let m = "Copiado y comprobado, pero falta la lista de lo comprobado: no se borró nada del origen".to_string();
            fin(&e, "fallo", Some(m.clone()), &[], &registro);
            avisar(&e, id, &m);
            terminar(&e);
            return;
        }
        let borrar = comunes(&["delete", &o, "--files-from-raw", &lista.0.to_string_lossy(), "--use-json-log", "-v"]);
        let vacias = comunes(&["rmdirs", &o, "--leave-root", "--use-json-log", "-v"]);
        let mut r = rclone(&e, id, &borrar, &mut cancelar, &mut registro).await;
        if r.as_ref().is_ok_and(|s| s.codigo == Some(0)) {
            r = rclone(&e, id, &vacias, &mut cancelar, &mut registro).await;
        }
        let Ok(s) = r else {
            fin(&e, "cancelada", Some("Se canceló mientras se borraba el origen: lo copiado está comprobado".into()), &[], &registro);
            terminar(&e);
            return;
        };
        if s.codigo != Some(0) {
            let m = format!("Copiado y comprobado, pero no se pudo borrar todo el origen: {}", s.ultimo_error.unwrap_or_default());
            fin(&e, "fallo", Some(m.clone()), &[], &registro);
            avisar(&e, id, &m);
            terminar(&e);
            return;
        }
    }
    fin(&e, "bien", None, &[], &registro);
    crate::monitoreo::cerrar_por_prefijo(&e, 0, &format!("copia:{id}:"));
    crate::bitacora::anotar(&e, "sistema", &format!("Terminó la copia {id} ({modo}) y la comprobación salió bien"), json!({ "ruta": "archivos/copias", "copia": id }));
    terminar(&e);
}

fn avisar(e: &Estado, id: i64, texto: &str) {
    crate::bitacora::anotar(e, "sistema", texto, json!({ "ruta": "archivos/copias", "copia": id }));
    crate::monitoreo::aviso_externo(e, 0, &crate::sistema::nombre_equipo(), &format!("copia:{id}:fallo"), true, texto, "");
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn registro_json() {
        let (s, m) = leer_linea(r#"{"level":"notice","msg":"\nTransferred: 1 KiB","stats":{"bytes":1024,"totalBytes":4096,"transfers":1,"totalTransfers":4,"speed":512.5,"errors":0},"time":"x"}"#);
        let s = s.expect("cifras");
        assert!(m.is_none());
        assert_eq!((s["bytes"].as_i64(), s["total_bytes"].as_i64(), s["archivos"].as_i64(), s["total_archivos"].as_i64()), (Some(1024), Some(4096), Some(1), Some(4)));
        let (s, m) = leer_linea(r#"{"level":"error","msg":"Failed to copy: permission denied","object":"a/b.txt","time":"x"}"#);
        assert!(s.is_none());
        assert_eq!(m.as_deref(), Some("ERROR a/b.txt: Failed to copy: permission denied"));
        assert_eq!(leer_linea("texto suelto").1.as_deref(), Some("texto suelto"));
        assert_eq!(leer_linea("  ").1, None);
    }

    #[test]
    fn comprobacion() {
        let d = diferencias("= a.txt\n- b.txt\n* c/d.jpg\n+ e\n! f\n= g\n");
        assert_eq!(d, vec!["Falta en el destino: b.txt", "Distinto: c/d.jpg", "Solo en el destino: e", "No se pudo comprobar: f"]);
        assert!(diferencias("= a\n= b\n").is_empty());
    }

    #[test]
    fn rutas() {
        assert!(limpiar("/Fotos/2026/").is_ok_and(|x| x == "Fotos/2026"));
        assert!(limpiar("a/../b").is_err() && limpiar("a\nb").is_err());
        assert!(nombre_simple("Fotos viejas") && !nombre_simple("a/b") && !nombre_simple("..") && !nombre_simple("a:b"));
    }
}
