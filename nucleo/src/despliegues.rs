//! Despliegues (Plan de la fase 5, X5; diseño §5.8). Una **receta** por proyecto: qué repositorio y rama, a qué
//! equipo y carpeta, cómo se arranca (`docker compose up -d --build` u otra orden) y qué se conserva en el destino
//! (`.env`, carpetas de datos: nunca se leen ni se pisan). Desplegar copia el commit con rsync por SSH, lo arranca,
//! crea la etiqueta `vN` en Git y lo apunta. **Volver atrás** despliega de nuevo el commit de la versión anterior.
//!
//! - **Producción**: respaldo previo (si la receta tiene uno) y, para los agentes, aprobación siempre, escribiendo el
//!   nombre del equipo. **Horario de mantenimiento**: fuera de él, un administrador debe confirmar con el nombre de la
//!   receta y un agente siempre pide aprobación.
//! - Un despliegue a la vez por receta. La salida se guarda (recortada) y queda en la bitácora.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

const MAX_SALIDA: usize = 64 * 1024;
const ESPERA_ORDEN: u64 = 30 * 60;
static EN_CURSO: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

fn ocupar(receta: i64) -> bool {
    EN_CURSO.lock().unwrap_or_else(|x| x.into_inner()).get_or_insert_with(HashSet::new).insert(receta)
}
fn soltar(receta: i64) {
    if let Some(s) = EN_CURSO.lock().unwrap_or_else(|x| x.into_inner()).as_mut() {
        s.remove(&receta);
    }
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS despliegue_recetas (
           id INTEGER PRIMARY KEY AUTOINCREMENT, nombre TEXT NOT NULL UNIQUE COLLATE NOCASE,
           repo INTEGER NOT NULL REFERENCES repos(id) ON DELETE CASCADE, rama TEXT NOT NULL DEFAULT 'main',
           equipo INTEGER NOT NULL REFERENCES equipos(id) ON DELETE CASCADE, carpeta TEXT NOT NULL,
           metodo TEXT NOT NULL DEFAULT 'compose', orden TEXT, conservar TEXT NOT NULL DEFAULT '[]',
           produccion INTEGER NOT NULL DEFAULT 0, respaldo INTEGER, creada INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS despliegues (
           id INTEGER PRIMARY KEY, receta INTEGER NOT NULL REFERENCES despliegue_recetas(id) ON DELETE CASCADE,
           version INTEGER, vuelta_a INTEGER, rama TEXT, commit_id TEXT, estado TEXT NOT NULL, por TEXT NOT NULL,
           de_agente INTEGER NOT NULL DEFAULT 0, motivo TEXT, etiqueta_subida INTEGER, inicio INTEGER NOT NULL, fin INTEGER, salida TEXT);
         CREATE INDEX IF NOT EXISTS despliegues_receta ON despliegues(receta, id);",
    )?;
    // Si Crewdeck se reinició a medias, esos despliegues no siguen.
    c.execute("UPDATE despliegues SET estado='fallo', fin=?1, salida=COALESCE(salida,'')||'\nCrewdeck se reinició durante el despliegue.' WHERE estado IN ('en_curso','esperando')", [crate::datos::ahora()])?;
    Ok(())
}

// ---------- Validación ----------

fn carpeta_valida(c: &str) -> bool {
    c.starts_with('/') && c.len() > 1 && c.len() <= 300 && !c.split('/').any(|p| p == ".." || p == ".") && c.chars().all(|x| x.is_ascii_alphanumeric() || "/_.-".contains(x)) && !["/", "/etc", "/usr", "/bin", "/var", "/root", "/home", "/boot", "/srv"].contains(&c.trim_end_matches('/'))
}

fn ruta_relativa_valida(r: &str) -> bool {
    !r.is_empty() && r.len() <= 200 && !r.starts_with('/') && !r.split('/').any(|p| p == "..") && r.chars().all(|x| x.is_ascii_alphanumeric() || "/_.-*".contains(x))
}

/// Comillas simples para el shell remoto.
fn cs(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[derive(Deserialize)]
pub struct Pedido {
    nombre: String,
    repo: i64,
    #[serde(default = "rama_main")]
    rama: String,
    equipo: i64,
    carpeta: String,
    #[serde(default = "compose")]
    metodo: String,
    #[serde(default)]
    orden: Option<String>,
    #[serde(default)]
    conservar: Vec<String>,
    #[serde(default)]
    produccion: bool,
    #[serde(default)]
    respaldo: Option<i64>,
}
fn rama_main() -> String {
    "main".into()
}
fn compose() -> String {
    "compose".into()
}

fn validar(e: &Estado, p: &Pedido) -> Result<(), String> {
    let n = p.nombre.trim();
    if n.is_empty() || n.chars().count() > 60 {
        return Err("El nombre va de 1 a 60 caracteres".into());
    }
    if !crate::git::rama_valida(&p.rama) {
        return Err("Rama no válida".into());
    }
    if !carpeta_valida(&p.carpeta) {
        return Err("La carpeta es una ruta absoluta propia del proyecto (p. ej. /opt/miapp), sin espacios ni «..»".into());
    }
    match p.metodo.as_str() {
        "compose" => {}
        "orden" => {
            let o = p.orden.as_deref().unwrap_or("").trim();
            if o.is_empty() || o.len() > 2000 || o.contains('\0') {
                return Err("Escribe la orden que arranca el proyecto (hasta 2000 caracteres)".into());
            }
        }
        _ => return Err("El método es «compose» o «orden»".into()),
    }
    if p.conservar.len() > 30 || p.conservar.iter().any(|c| !ruta_relativa_valida(c)) {
        return Err("Lo que se conserva son rutas relativas a la carpeta (p. ej. .env o datos/), hasta 30".into());
    }
    let c = e.0.datos.c();
    c.query_row("SELECT 1 FROM repos WHERE id=?1", [p.repo], |_| Ok(())).map_err(|_| "Ese repositorio no existe".to_string())?;
    c.query_row("SELECT 1 FROM equipos WHERE id=?1", [p.equipo], |_| Ok(())).map_err(|_| "Ese equipo no existe".to_string())?;
    if let Some(r) = p.respaldo {
        c.query_row("SELECT 1 FROM respaldos_recetas WHERE id=?1", [r], |_| Ok(())).map_err(|_| "Esa receta de respaldo no existe".to_string())?;
    }
    drop(c);
    if crate::equipo_agente::es_agente(e, p.equipo) {
        return Err("Ese equipo usa el agente de equipo: los despliegues van por SSH (vincúlalo por SSH)".into());
    }
    Ok(())
}

// ---------- Lectura ----------

#[derive(Clone)]
struct Receta {
    id: i64,
    nombre: String,
    repo: i64,
    repo_nombre: String,
    rama: String,
    equipo: i64,
    equipo_nombre: String,
    carpeta: String,
    metodo: String,
    orden: Option<String>,
    conservar: Vec<String>,
    produccion: bool,
    respaldo: Option<i64>,
}

const SELECT: &str = "SELECT r.id,r.nombre,r.repo,p.nombre,r.rama,r.equipo,q.nombre,r.carpeta,r.metodo,r.orden,r.conservar,r.produccion,r.respaldo
    FROM despliegue_recetas r JOIN repos p ON p.id=r.repo JOIN equipos q ON q.id=r.equipo";

fn fila(r: &rusqlite::Row) -> rusqlite::Result<Receta> {
    Ok(Receta {
        id: r.get(0)?,
        nombre: r.get(1)?,
        repo: r.get(2)?,
        repo_nombre: r.get(3)?,
        rama: r.get(4)?,
        equipo: r.get(5)?,
        equipo_nombre: r.get(6)?,
        carpeta: r.get(7)?,
        metodo: r.get(8)?,
        orden: r.get(9)?,
        conservar: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
        produccion: r.get::<_, i64>(11)? != 0,
        respaldo: r.get(12)?,
    })
}

fn receta(e: &Estado, id: i64) -> Option<Receta> {
    e.0.datos.c().query_row(&format!("{SELECT} WHERE r.id=?1"), [id], fila).optional().ok().flatten()
}

fn recetas(e: &Estado) -> Vec<Receta> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare(&format!("{SELECT} ORDER BY r.nombre")) else { return vec![] };
    let v = q.query_map([], fila).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    v
}

fn despliegue(c: &rusqlite::Connection, id: i64, con_salida: bool) -> Option<Value> {
    c.query_row(
        "SELECT id,receta,version,vuelta_a,rama,commit_id,estado,por,de_agente,motivo,etiqueta_subida,inicio,fin,salida FROM despliegues WHERE id=?1",
        [id],
        |r| {
            let salida: Option<String> = r.get(13)?;
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "receta": r.get::<_, i64>(1)?, "version": r.get::<_, Option<i64>>(2)?, "vuelta_a": r.get::<_, Option<i64>>(3)?,
                "rama": r.get::<_, Option<String>>(4)?, "commit": r.get::<_, Option<String>>(5)?, "estado": r.get::<_, String>(6)?, "por": r.get::<_, String>(7)?,
                "de_agente": r.get::<_, i64>(8)? != 0, "motivo": r.get::<_, Option<String>>(9)?, "etiqueta_subida": r.get::<_, Option<i64>>(10)?.map(|x| x != 0),
                "inicio": r.get::<_, i64>(11)?, "fin": r.get::<_, Option<i64>>(12)?,
                "salida": if con_salida { json!(salida) } else { Value::Null },
            }))
        },
    )
    .optional()
    .ok()
    .flatten()
}

fn ultimos(e: &Estado, receta: i64, n: i64) -> Vec<Value> {
    let c = e.0.datos.c();
    let ids: Vec<i64> = c
        .prepare("SELECT id FROM despliegues WHERE receta=?1 ORDER BY id DESC LIMIT ?2")
        .and_then(|mut q| q.query_map(params![receta, n], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()))
        .unwrap_or_default();
    ids.into_iter().filter_map(|id| despliegue(&c, id, false)).collect()
}

/// Versión en marcha (el último despliegue bien) y la anterior distinta a la que se puede volver.
fn actual_y_anterior(e: &Estado, receta: i64) -> (Option<(i64, String)>, Option<(i64, String)>) {
    let c = e.0.datos.c();
    let v: Vec<(i64, String)> = c
        .prepare("SELECT version,commit_id FROM despliegues WHERE receta=?1 AND estado='hecho' AND version IS NOT NULL ORDER BY id DESC LIMIT 50")
        .and_then(|mut q| q.query_map([receta], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.filter_map(Result::ok).collect()))
        .unwrap_or_default();
    let actual = v.first().cloned();
    let anterior = actual.as_ref().and_then(|a| v.iter().find(|x| x.0 < a.0).cloned());
    (actual, anterior)
}

fn vista(e: &Estado, r: &Receta) -> Value {
    let (actual, anterior) = actual_y_anterior(e, r.id);
    json!({
        "id": r.id, "nombre": r.nombre, "repo": { "id": r.repo, "nombre": r.repo_nombre }, "rama": r.rama,
        "equipo": { "id": r.equipo, "nombre": r.equipo_nombre }, "carpeta": r.carpeta, "metodo": r.metodo, "orden": r.orden,
        "conservar": r.conservar, "produccion": r.produccion, "respaldo": r.respaldo,
        "actual": actual.map(|a| json!({ "version": a.0, "commit": a.1 })),
        "anterior": anterior.map(|a| json!({ "version": a.0, "commit": a.1 })),
        "en_curso": EN_CURSO.lock().unwrap_or_else(|x| x.into_inner()).as_ref().is_some_and(|s| s.contains(&r.id)),
        "ultimos": ultimos(e, r.id, 5),
    })
}

// ---------- Horario de mantenimiento ----------

#[derive(Deserialize, serde::Serialize, Clone)]
pub struct Horario {
    activo: bool,
    /// 0 = domingo … 6 = sábado
    dias: Vec<u8>,
    desde: String,
    hasta: String,
}

fn horario(e: &Estado) -> Horario {
    e.0.datos.ajuste("mantenimiento").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Horario { activo: false, dias: vec![], desde: "02:00".into(), hasta: "05:00".into() })
}

fn minutos(h: &str) -> Option<u32> {
    let (a, b) = h.split_once(':')?;
    let (a, b): (u32, u32) = (a.parse().ok()?, b.parse().ok()?);
    (a < 24 && b < 60).then_some(a * 60 + b)
}

/// ¿Estamos dentro del horario? (sin horario definido, siempre se está dentro). Hora local del servidor.
fn en_horario_a(h: &Horario, dia: u8, min: u32) -> bool {
    if !h.activo {
        return true;
    }
    let (Some(d), Some(a)) = (minutos(&h.desde), minutos(&h.hasta)) else { return true };
    if d <= a {
        h.dias.contains(&dia) && min >= d && min < a
    } else {
        // Cruza la medianoche: la parte de después cuenta para el día en que empezó.
        (h.dias.contains(&dia) && min >= d) || (h.dias.contains(&((dia + 6) % 7)) && min < a)
    }
}

fn en_horario(e: &Estado) -> bool {
    let (dia, min) = ahora_local();
    en_horario_a(&horario(e), dia, min)
}

fn ahora_local() -> (u8, u32) {
    let o = std::process::Command::new("date").arg("+%w %H %M").output().ok();
    let s = o.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let p: Vec<u32> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
    (p.first().copied().unwrap_or(0) as u8, p.get(1).copied().unwrap_or(0) * 60 + p.get(2).copied().unwrap_or(0))
}

pub async fn ver_horario(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(json!({ "horario": horario(&e), "ahora_dentro": en_horario(&e) })))
}

pub async fn poner_horario(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Horario>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if minutos(&p.desde).is_none() || minutos(&p.hasta).is_none() || p.desde == p.hasta || p.dias.iter().any(|d| *d > 6) || (p.activo && p.dias.is_empty()) {
        return Err(error(StatusCode::BAD_REQUEST, "Horas en formato HH:MM, distintas, y al menos un día (0 = domingo … 6 = sábado)"));
    }
    let mut p = p;
    p.dias.sort();
    p.dias.dedup();
    let _ = e.0.datos.poner_ajuste("mantenimiento", &serde_json::to_string(&p).unwrap_or_default());
    crate::bitacora::anotar(&e, "sistema", &format!("{} cambió el horario de mantenimiento", yo.usuario), json!({ "ruta": "despliegues" }));
    Ok(Json(json!({ "horario": p, "ahora_dentro": en_horario(&e) })))
}

// ---------- API de recetas ----------

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let v: Vec<Value> = recetas(&e).iter().map(|r| vista(&e, r)).collect();
    Ok(Json(json!({ "recetas": v, "horario": horario(&e), "ahora_dentro": en_horario(&e) })))
}

fn guardar(e: &Estado, id: Option<i64>, p: &Pedido) -> R<i64> {
    validar(e, p).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let c = e.0.datos.c();
    let orden = (p.metodo == "orden").then(|| p.orden.as_deref().unwrap_or("").trim().to_string());
    let conservar = json!(p.conservar).to_string();
    let r = match id {
        None => c
            .execute(
                "INSERT INTO despliegue_recetas (nombre,repo,rama,equipo,carpeta,metodo,orden,conservar,produccion,respaldo,creada) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![p.nombre.trim(), p.repo, p.rama, p.equipo, p.carpeta.trim_end_matches('/'), p.metodo, orden, conservar, p.produccion as i64, p.respaldo, crate::datos::ahora()],
            )
            .map(|_| c.last_insert_rowid()),
        Some(id) => c
            .execute(
                "UPDATE despliegue_recetas SET nombre=?2,repo=?3,rama=?4,equipo=?5,carpeta=?6,metodo=?7,orden=?8,conservar=?9,produccion=?10,respaldo=?11 WHERE id=?1",
                params![id, p.nombre.trim(), p.repo, p.rama, p.equipo, p.carpeta.trim_end_matches('/'), p.metodo, orden, conservar, p.produccion as i64, p.respaldo],
            )
            .map(|n| if n == 0 { -1 } else { id }),
    };
    match r {
        Ok(-1) => Err(error(StatusCode::NOT_FOUND, "Esa receta no existe")),
        Ok(x) => Ok(x),
        Err(x) if x.to_string().contains("UNIQUE") => Err(error(StatusCode::CONFLICT, "Ya hay una receta con ese nombre")),
        Err(_) => Err(error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar la receta")),
    }
}

pub async fn crear(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Pedido>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let id = guardar(&e, None, &p)?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} creó la receta de despliegue «{}»", yo.usuario, p.nombre.trim()), json!({ "ruta": "despliegues" }));
    Ok((StatusCode::CREATED, Json(receta(&e, id).map(|r| vista(&e, &r)).unwrap_or(json!({ "id": id })))))
}

pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Pedido>) -> R<Json<Value>> {
    admin(&e, &h)?;
    guardar(&e, Some(id), &p)?;
    Ok(Json(receta(&e, id).map(|r| vista(&e, &r)).unwrap_or(json!({ "id": id }))))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let r = receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    if !ocupar(id) {
        return Err(error(StatusCode::CONFLICT, "Hay un despliegue en marcha"));
    }
    let _ = e.0.datos.c().execute("DELETE FROM despliegue_recetas WHERE id=?1", [id]);
    soltar(id);
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó la receta de despliegue «{}» (lo desplegado sigue en {})", yo.usuario, r.nombre, r.equipo_nombre), json!({ "ruta": "despliegues" }));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Historial {
    #[serde(default)]
    receta: Option<i64>,
    #[serde(default)]
    limite: Option<i64>,
}

pub async fn historial(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Historial>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let lim = q.limite.unwrap_or(50).clamp(1, 200);
    let c = e.0.datos.c();
    let ids: Vec<i64> = match q.receta {
        Some(r) => c.prepare("SELECT id FROM despliegues WHERE receta=?1 ORDER BY id DESC LIMIT ?2").and_then(|mut s| s.query_map(params![r, lim], |x| x.get(0)).map(|f| f.filter_map(Result::ok).collect())),
        None => c.prepare("SELECT id FROM despliegues ORDER BY id DESC LIMIT ?1").and_then(|mut s| s.query_map([lim], |x| x.get(0)).map(|f| f.filter_map(Result::ok).collect())),
    }
    .unwrap_or_default();
    Ok(Json(json!({ "despliegues": ids.into_iter().filter_map(|id| despliegue(&c, id, false)).collect::<Vec<_>>() })))
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    despliegue(&e.0.datos.c(), id, true).map(Json).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese despliegue no existe"))
}

#[derive(Deserialize, Default)]
pub struct Lanzar {
    #[serde(default)]
    confirmar: String,
    #[serde(default)]
    motivo: String,
}

/// `POST /api/despliegues/recetas/{id}/desplegar` → 202 `{id}` (sigue en segundo plano; ver `GET /api/despliegues/{id}`).
pub async fn desplegar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, cuerpo: axum::body::Bytes) -> R<(StatusCode, Json<Value>)> {
    lanzar_admin(e, h, id, leer_lanzar(&cuerpo)?, false).await
}

/// `POST /api/despliegues/recetas/{id}/volver` → vuelve a la versión anterior.
pub async fn volver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, cuerpo: axum::body::Bytes) -> R<(StatusCode, Json<Value>)> {
    lanzar_admin(e, h, id, leer_lanzar(&cuerpo)?, true).await
}

/// El cuerpo es opcional (`{confirmar?, motivo?}`).
fn leer_lanzar(b: &[u8]) -> R<Lanzar> {
    if b.iter().all(|c| c.is_ascii_whitespace()) {
        return Ok(Lanzar::default());
    }
    serde_json::from_slice(b).map_err(|_| error(StatusCode::BAD_REQUEST, "Cuerpo no válido: {confirmar?, motivo?}"))
}

async fn lanzar_admin(e: Estado, h: HeaderMap, id: i64, p: Lanzar, atras: bool) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let r = receta(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa receta no existe"))?;
    if r.produccion && !en_horario(&e) && !p.confirmar.trim().eq_ignore_ascii_case(&r.nombre) {
        return Err(error(StatusCode::PRECONDITION_REQUIRED, &format!("Es producción y estás fuera del horario de mantenimiento: para seguir, escribe el nombre de la receta ({})", r.nombre)));
    }
    let objetivo = objetivo(&e, &r, atras).await?;
    let did = empezar(&e, &r, &objetivo, &yo.usuario, false, &p.motivo)?;
    let e2 = e.clone();
    tokio::spawn(async move { correr(e2, r, objetivo, did, yo.usuario).await });
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": did }))))
}

/// Qué se despliega: (commit, versión vieja si es volver atrás).
struct Objetivo {
    commit: String,
    vuelta_a: Option<i64>,
}

async fn objetivo(e: &Estado, r: &Receta, atras: bool) -> R<Objetivo> {
    let datos = &e.0.config.datos;
    if atras {
        let (_, anterior) = actual_y_anterior(e, r.id);
        let (v, c) = anterior.ok_or_else(|| error(StatusCode::CONFLICT, "No hay una versión anterior a la que volver"))?;
        return Ok(Objetivo { commit: c, vuelta_a: Some(v) });
    }
    // Lo último del remoto, si lo hay (sin token también vale para repositorios públicos).
    let _ = crate::git::traer(datos, r.repo, &r.repo_nombre).await;
    let commit = crate::git::commit_de(datos, &r.repo_nombre, &format!("refs/heads/{}", r.rama)).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    Ok(Objetivo { commit, vuelta_a: None })
}

fn empezar(e: &Estado, r: &Receta, o: &Objetivo, por: &str, de_agente: bool, motivo: &str) -> R<i64> {
    if !ocupar(r.id) {
        return Err(error(StatusCode::CONFLICT, "Ya hay un despliegue de esta receta en marcha"));
    }
    let c = e.0.datos.c();
    let motivo = motivo.trim().chars().take(300).collect::<String>();
    let ok = c.execute(
        "INSERT INTO despliegues (receta,vuelta_a,rama,commit_id,estado,por,de_agente,motivo,inicio) VALUES (?1,?2,?3,?4,'en_curso',?5,?6,?7,?8)",
        params![r.id, o.vuelta_a, r.rama, o.commit, por, de_agente as i64, (!motivo.is_empty()).then_some(motivo), crate::datos::ahora()],
    );
    if ok.is_err() {
        soltar(r.id);
        return Err(error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo apuntar el despliegue"));
    }
    Ok(c.last_insert_rowid())
}

fn anotar_salida(e: &Estado, did: i64, linea: &str) {
    let _ = e.0.datos.c().execute(
        "UPDATE despliegues SET salida=substr(COALESCE(salida,'')||?2, -?3) WHERE id=?1",
        params![did, format!("{}\n", linea.trim_end()), MAX_SALIDA as i64],
    );
}

async fn ssh_equipo(e: &Estado, equipo: i64) -> Result<(Vec<String>, String), String> {
    let (host, puerto, usuario): (String, i64, String) = e.0.datos.c().query_row("SELECT host,puerto,usuario FROM equipos WHERE id=?1", [equipo], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?))).map_err(|_| "El equipo ya no existe".to_string())?;
    Ok((crate::equipos::opciones(&e.0.config.datos, puerto as u16, false), format!("{usuario}@{host}")))
}

/// Todo el despliegue (en segundo plano). Devuelve el estado final.
async fn correr(e: Estado, r: Receta, o: Objetivo, did: i64, por: String) -> Value {
    let res = pasos(&e, &r, &o, did, &por).await;
    let (estado, version) = match &res {
        Ok(v) => ("hecho", Some(*v)),
        Err(m) => {
            anotar_salida(&e, did, &format!("ERROR: {m}"));
            ("fallo", None)
        }
    };
    let _ = e.0.datos.c().execute("UPDATE despliegues SET estado=?2, fin=?3 WHERE id=?1", params![did, estado, crate::datos::ahora()]);
    soltar(r.id);
    let que = match (&o.vuelta_a, version) {
        (Some(v), _) => format!("volvió «{}» a v{v}", r.nombre),
        (None, Some(v)) => format!("desplegó «{}» v{v}", r.nombre),
        (None, None) => format!("intentó desplegar «{}»", r.nombre),
    };
    let texto = format!("{por} {que} en {}{}{}", r.equipo_nombre, if r.produccion { " (producción)" } else { "" }, match &res {
        Ok(_) => String::new(),
        Err(m) => format!(": falló — {}", m.chars().take(200).collect::<String>()),
    });
    crate::bitacora::anotar(&e, "sistema", &texto, json!({ "ruta": "despliegues", "despliegue": did }));
    if r.produccion || res.is_err() {
        crate::telegram::avisar_admins(&e, &texto);
    }
    despliegue(&e.0.datos.c(), did, false).unwrap_or(json!({ "id": did, "estado": estado }))
}

async fn pasos(e: &Estado, r: &Receta, o: &Objetivo, did: i64, por: &str) -> Result<i64, String> {
    let datos = e.0.config.datos.clone();
    let corto = &o.commit[..o.commit.len().min(10)];
    anotar_salida(e, did, &format!("Receta «{}»: {} {} ({corto}) → {}:{}", r.nombre, r.repo_nombre, r.rama, r.equipo_nombre, r.carpeta));
    // 1. Respaldo previo en producción.
    if r.produccion {
        if let Some(rid) = r.respaldo {
            anotar_salida(e, did, "Respaldo previo…");
            crate::respaldos::respaldar_y_esperar(e, rid, &format!("despliegue de {por}"), Duration::from_secs(3 * 3600)).await.map_err(|m| format!("el respaldo previo falló, no se despliega: {m}"))?;
            anotar_salida(e, did, "Respaldo previo hecho.");
        }
    }
    // 2. El árbol del commit en una carpeta temporal.
    let tmp = datos.join("despliegues").join(did.to_string());
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("arbol")).map_err(|x| x.to_string())?;
    crate::git::exportar(&datos, &r.repo_nombre, &o.commit, &tmp.join("arbol")).await?;
    // 3. Copia al equipo (rsync por SSH). Lo que se conserva no se toca.
    let (opc, destino) = ssh_equipo(e, r.equipo).await?;
    let (c, s) = crate::equipos::ejecutar(e, r.equipo, &format!("mkdir -p {} && command -v rsync >/dev/null || echo FALTA-RSYNC", cs(&r.carpeta)), 30).await;
    if c != 0 || s.contains("FALTA-RSYNC") {
        return Err(if s.contains("FALTA-RSYNC") { format!("falta rsync en {} (sudo apt install rsync)", r.equipo_nombre) } else { format!("no se pudo preparar la carpeta: {}", s.trim()) });
    }
    let ssh = format!("ssh {}", opc.iter().map(|x| cs(x)).collect::<Vec<_>>().join(" "));
    let mut rs = tokio::process::Command::new("rsync");
    rs.args(["-rlptz", "--delete", "--exclude", ".git", "--exclude", ".git/"]);
    for x in &r.conservar {
        rs.arg("--exclude").arg(format!("/{}", x.trim_end_matches('/')));
    }
    rs.arg("-e").arg(&ssh).arg(format!("{}/", tmp.join("arbol").display())).arg(format!("{destino}:{}/", r.carpeta));
    rs.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(1800), rs.output()).await.map_err(|_| "la copia tardó demasiado".to_string())?.map_err(|_| "falta rsync en este servidor".to_string())?;
    let _ = std::fs::remove_dir_all(&tmp);
    if !out.status.success() {
        return Err(format!("no se pudo copiar: {}", String::from_utf8_lossy(&out.stderr).trim().chars().take(400).collect::<String>()));
    }
    anotar_salida(e, did, "Copiado.");
    // 4. Arrancar.
    let orden = match r.metodo.as_str() {
        "compose" => "docker compose up -d --build --remove-orphans 2>&1".to_string(),
        _ => format!("{} 2>&1", r.orden.clone().unwrap_or_default()),
    };
    anotar_salida(e, did, &format!("$ {orden}"));
    let (c, s) = crate::equipos::ejecutar(e, r.equipo, &format!("cd {} && {orden}", cs(&r.carpeta)), ESPERA_ORDEN).await;
    for l in s.lines().rev().take(200).collect::<Vec<_>>().into_iter().rev() {
        anotar_salida(e, did, l);
    }
    if c != 0 {
        return Err(format!("la orden terminó con código {c}"));
    }
    // 5. Versión: nueva etiqueta vN, o la vieja si se volvió atrás.
    let version = match o.vuelta_a {
        Some(v) => v,
        None => {
            let v = crate::git::ultima_version(&datos, &r.repo_nombre).await + 1;
            match crate::git::etiquetar(&datos, r.repo, &r.repo_nombre, v, &o.commit, &format!("Despliegue de «{}» por {por}", r.nombre)).await {
                Ok(subida) => {
                    let _ = e.0.datos.c().execute("UPDATE despliegues SET etiqueta_subida=?2 WHERE id=?1", params![did, subida as i64]);
                    anotar_salida(e, did, &format!("Etiqueta v{v}{}", if subida { " (subida al remoto)" } else { " (solo en Crewdeck)" }));
                }
                Err(m) => anotar_salida(e, did, &format!("Aviso: no se pudo crear la etiqueta v{v}: {m}")),
            }
            v as i64
        }
    };
    let _ = e.0.datos.c().execute("UPDATE despliegues SET version=?2 WHERE id=?1", params![did, version]);
    anotar_salida(e, did, &format!("Hecho: v{version} en marcha."));
    Ok(version)
}

// ---------- Agentes ----------

/// Recetas que un agente puede desplegar: las de sus repositorios.
pub(crate) fn del_agente(e: &Estado, agente: i64) -> Value {
    let c = e.0.datos.c();
    let ids: Vec<i64> = c
        .prepare("SELECT r.id FROM despliegue_recetas r JOIN repo_agente a ON a.repo=r.repo WHERE a.agente=?1 ORDER BY r.nombre")
        .and_then(|mut q| q.query_map([agente], |x| x.get(0)).map(|f| f.filter_map(Result::ok).collect()))
        .unwrap_or_default();
    drop(c);
    let dentro = en_horario(e);
    let v: Vec<Value> = ids
        .into_iter()
        .filter_map(|id| receta(e, id))
        .map(|r| {
            let (actual, _) = actual_y_anterior(e, r.id);
            let ssh = crate::peticiones::nivel(e, agente, r.equipo, "ssh");
            json!({ "nombre": r.nombre, "repo": r.repo_nombre, "rama": r.rama, "equipo": r.equipo_nombre, "produccion": r.produccion,
                    "actual": actual.map(|a| format!("v{}", a.0)), "pide_aprobacion": r.produccion || !dentro || ssh != "permitido",
                    "permitido": ssh != "prohibido",
                    "nota": "Si cambian compose, Dockerfile, .env o enlaces desde el último despliegue que aprobó una persona (o la receta usa una orden propia y cambió algo), también pide aprobación" })
        })
        .collect();
    json!({ "recetas": v })
}

/// Último commit desplegado bien con una persona detrás (un administrador lo lanzó o lo aprobó).
fn ultimo_aprobado(c: &rusqlite::Connection, receta: i64) -> Option<String> {
    c.query_row(
        "SELECT commit_id FROM despliegues WHERE receta=?1 AND estado='hecho' AND (de_agente=0 OR por LIKE '%(aprobó %') ORDER BY id DESC LIMIT 1",
        [receta],
        |x| x.get(0),
    )
    .ok()
}

/// Segunda auditoría (alta): lo que cambió desde el último despliegue que aprobó una persona en lo que decide qué se
/// ejecuta y con qué permisos (compose, Dockerfile, .env, enlaces; con una orden propia, todo). `None`: nada.
async fn cambios_sensibles(e: &Estado, r: &Receta, commit: &str) -> Option<Vec<String>> {
    let datos = &e.0.config.datos;
    let todo = r.metodo != "compose";
    let ahora = match crate::git::sensible(datos, &r.repo_nombre, commit, todo).await {
        Ok(v) => v,
        Err(_) => return Some(vec!["no se pudo revisar el commit".into()]),
    };
    let ultimo = ultimo_aprobado(&e.0.datos.c(), r.id);
    let antes = match ultimo {
        Some(c) => crate::git::sensible(datos, &r.repo_nombre, &c, todo).await.unwrap_or_default(),
        None => return Some(vec!["primer despliegue aprobado de esta receta".into()]),
    };
    let ruta = |l: &str| l.split_once('\t').map(|x| x.1.to_string()).unwrap_or_else(|| l.to_string());
    let mut v: Vec<String> = ahora.iter().filter(|l| !antes.contains(l)).map(|l| ruta(l)).chain(antes.iter().filter(|l| !ahora.contains(l)).map(|l| ruta(l))).collect();
    v.sort();
    v.dedup();
    (!v.is_empty()).then_some(v)
}

/// Un agente despliega (o vuelve atrás): aprobación si es producción, fuera de horario, su SSH en ese equipo no es
/// «permitido», lo pidió un miembro o cambió algo sensible desde el último despliegue aprobado; espera al resultado.
pub(crate) async fn de_agente(e: &Estado, agente: i64, agente_nombre: &str, p: &Value) -> (StatusCode, Value) {
    let nombre = p["receta"].as_str().unwrap_or("").trim();
    let motivo = p["motivo"].as_str().unwrap_or("").trim().to_string();
    let atras = p["volver"].as_bool().unwrap_or(false);
    if motivo.is_empty() || motivo.chars().count() > 300 {
        return (StatusCode::BAD_REQUEST, json!({ "error": "Explica el motivo en una frase (hasta 300 caracteres)" }));
    }
    let id: Option<i64> = e.0.datos.c().query_row("SELECT r.id FROM despliegue_recetas r JOIN repo_agente a ON a.repo=r.repo WHERE a.agente=?1 AND r.nombre=?2 COLLATE NOCASE", params![agente, nombre], |x| x.get(0)).ok();
    let Some(r) = id.and_then(|id| receta(e, id)) else {
        return (StatusCode::NOT_FOUND, json!({ "error": format!("No hay ninguna receta «{nombre}» de tus repositorios. Mira cuáles hay con: crewdeck-desplegar --lista") }));
    };
    // Desplegar ejecuta lo que hay en el repositorio en ese equipo: es como SSH. Con SSH «prohibido», no.
    let ssh = crate::peticiones::nivel(e, agente, r.equipo, "ssh");
    if ssh == "prohibido" {
        return (StatusCode::FORBIDDEN, json!({ "error": format!("No tienes permiso de SSH en {}, así que tampoco puedes desplegar ahí. Pídeselo a un administrador.", r.equipo_nombre) }));
    }
    let o = match objetivo(e, &r, atras).await {
        Ok(o) => o,
        Err(x) => return (x.0, json!({ "error": x.1 })),
    };
    let que = match o.vuelta_a {
        Some(v) => format!("volver «{}» a v{v}", r.nombre),
        None => format!("desplegar «{}» ({} {}, {})", r.nombre, r.repo_nombre, r.rama, &o.commit[..o.commit.len().min(10)]),
    };
    // Si el turno lo pidió un miembro (no admin), también se aprueba (auditoría 2026-12).
    let miembro = crate::peticiones::turno_de_miembro(e, agente);
    let cambios = cambios_sensibles(e, &r, &o.commit).await;
    let por = if r.produccion || !en_horario(e) || miembro || ssh != "permitido" || cambios.is_some() {
        let mut peligros: Vec<&'static str> = if r.produccion { vec!["despliegue en producción"] } else { vec![] };
        if cambios.is_some() {
            peligros.push("cambia lo que se ejecuta al desplegar (compose, Dockerfile, .env, enlaces u orden propia)");
        }
        let fuera = if !en_horario(e) {
            " (fuera del horario de mantenimiento)".to_string()
        } else if miembro {
            " (lo pidió un miembro)".to_string()
        } else if let Some(c) = &cambios {
            let lista: Vec<&str> = c.iter().take(8).map(String::as_str).collect();
            format!(" (cambió desde el último despliegue aprobado: {}{})", lista.join(", "), if c.len() > 8 { format!(" y {} más", c.len() - 8) } else { String::new() })
        } else {
            String::new()
        };
        match crate::peticiones::pedir_aprobacion(e, agente, agente_nombre, r.equipo, &r.equipo_nombre, &format!("{motivo}{fuera}"), vec![format!("Crewdeck: {que} en {}:{}", r.equipo_nombre, r.carpeta)], peligros, &format!("{agente_nombre} quiere {que} en {}{fuera}: {motivo}", r.equipo_nombre)).await {
            Ok(por) => format!("{agente_nombre} (aprobó {por})"),
            Err(est) => return (StatusCode::OK, json!({ "estado": est })),
        }
    } else {
        agente_nombre.to_string()
    };
    let did = match empezar(e, &r, &o, &por, true, &motivo) {
        Ok(d) => d,
        Err(x) => return (x.0, json!({ "error": x.1 })),
    };
    let fin = correr(e.clone(), r, o, did, por).await;
    let salida = despliegue(&e.0.datos.c(), did, true).and_then(|d| d["salida"].as_str().map(|s| s.lines().rev().take(30).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"))).unwrap_or_default();
    (StatusCode::OK, json!({ "estado": fin["estado"], "version": fin["version"], "salida": salida }))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Segunda auditoría (alta): qué cuenta como «sensible» y cuál es el último despliegue aprobado por una persona.
    #[test]
    fn sensibles_y_ultimo_aprobado() {
        for l in ["100644 blob a\tcompose.yml", "100644 blob a\tapp/docker-compose.override.yaml", "100644 blob a\tDockerfile", "100644 blob a\tweb/Dockerfile.prod",
                  "100644 blob a\t.env", "100644 blob a\tconf/prod.env", "120000 blob a\tdatos", "160000 commit a\tsub", "100644 blob a\tContainerfile", "100644 blob a\tx.dockerfile"] {
            assert!(crate::git::es_sensible(l), "{l}");
        }
        for l in ["100644 blob a\tsrc/main.rs", "100644 blob a\tREADME.md", "100644 blob a\tcomposer.json"] {
            assert!(!crate::git::es_sensible(l), "{l}");
        }
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
        crear_tablas(&c).unwrap();
        assert_eq!(ultimo_aprobado(&c, 1), None);
        let ins = |commit: &str, estado: &str, por: &str, de_agente: i64| {
            c.execute("INSERT INTO despliegues (receta,rama,commit_id,estado,por,de_agente,inicio) VALUES (1,'main',?1,?2,?3,?4,0)", params![commit, estado, por, de_agente]).unwrap();
        };
        ins("a1", "hecho", "lucas", 0);
        ins("a2", "hecho", "Pixel (aprobó lucas)", 1);
        ins("a3", "hecho", "Pixel", 1);
        ins("a4", "fallo", "lucas", 0);
        assert_eq!(ultimo_aprobado(&c, 1).as_deref(), Some("a2"), "el del agente sin aprobación y el fallido no cuentan");
    }

    #[test]
    fn validaciones_y_horario() {
        assert!(carpeta_valida("/opt/miapp") && carpeta_valida("/srv/web/app-1"));
        assert!(!carpeta_valida("/") && !carpeta_valida("/etc") && !carpeta_valida("/opt/../etc") && !carpeta_valida("opt/x") && !carpeta_valida("/opt/a b") && !carpeta_valida("/home/"));
        assert!(ruta_relativa_valida(".env") && ruta_relativa_valida("datos/") && !ruta_relativa_valida("/etc") && !ruta_relativa_valida("../x"));
        assert_eq!(cs("a'b"), r"'a'\''b'");
        let h = Horario { activo: true, dias: vec![0, 6], desde: "22:00".into(), hasta: "02:00".into() };
        assert!(en_horario_a(&h, 6, 23 * 60)); // sábado 23:00
        assert!(en_horario_a(&h, 0, 60)); // domingo 01:00 (empezó el sábado)
        assert!(en_horario_a(&h, 1, 60)); // lunes 01:00 (empezó el domingo)
        assert!(!en_horario_a(&h, 2, 60) && !en_horario_a(&h, 6, 12 * 60));
        let h2 = Horario { activo: true, dias: vec![3], desde: "02:00".into(), hasta: "05:00".into() };
        assert!(en_horario_a(&h2, 3, 3 * 60) && !en_horario_a(&h2, 3, 5 * 60) && !en_horario_a(&h2, 4, 3 * 60));
        assert!(en_horario_a(&Horario { activo: false, dias: vec![], desde: "x".into(), hasta: "y".into() }, 1, 0));
    }
}
