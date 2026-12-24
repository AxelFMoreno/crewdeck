//! Encargo 70 (PLAN-FASE7 §70; DISENO §466): buscar por significado en las notas y en los archivos de texto de las
//! carpetas que cada quien elija, con la IA local (Ollama del 64) y un modelo de embeddings pequeño.
//!
//! - **Un índice común** (`bia_docs`, `bia_trozos`): cada nota y cada archivo se parte en trozos y cada trozo lleva su
//!   vector (f32, normalizado). Se rehace solo lo que cambió (la nota por su fecha; el archivo por fecha y tamaño).
//! - **Qué entra**: todas las notas, y los archivos de texto de las carpetas que alguien eligió (`bia_carpetas`):
//!   sin ocultos, sin la papelera, sin archivos sensibles (los de `archivos::sensible`), hasta 1 MB cada uno.
//! - **Quién ve qué**: se mira al buscar. Notas: las suyas y las compartidas (como en Notas). Archivos: solo los de las
//!   carpetas que **esa persona** eligió y a las que tiene acceso (su carpeta personal; un administrador, las demás).
//! - El texto nunca sale de casa: va solo al Ollama elegido por un administrador.

use crate::api::{admin, error, usuario_actual, Estado, R};
use crate::datos::Usuario;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// El modelo de embeddings: multilingüe (IBM Granite, Apache 2.0), unos 560 MB, lee trozos de hasta 512 tokens y va
/// bien con CPU. Se probó en la VM (22-dic) contra nomic-embed-text, que en español acertó 5 de 8 y este 8 de 8.
/// No usa prefijos de tarea. Si se cambia, el índice se rehace solo (ver `repasar`).
pub(crate) const MODELO: &str = "granite-embedding:278m";
const TROZO: usize = 1000;
const SOLAPE: usize = 150;
const MAX_TROZOS_DOC: usize = 200;
const MAX_ARCHIVO: u64 = 1024 * 1024;
const MAX_ARCHIVOS: usize = 20_000;
const MAX_PROFUNDIDAD: usize = 12;
const LOTE: usize = 16;
const CADA: Duration = Duration::from_secs(10 * 60);
const EXTENSIONES: &[&str] = &["txt", "md", "markdown", "org", "rst", "csv", "tsv", "log", "html", "htm", "tex", "adoc", "srt", "vtt"];

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS bia_carpetas (
            id INTEGER PRIMARY KEY,
            usuario INTEGER NOT NULL REFERENCES usuarios(id) ON DELETE CASCADE,
            fuente TEXT NOT NULL,
            ruta TEXT NOT NULL,
            UNIQUE (usuario, fuente, ruta)
         );
         CREATE TABLE IF NOT EXISTS bia_docs (
            id INTEGER PRIMARY KEY,
            origen TEXT NOT NULL UNIQUE,
            huella TEXT NOT NULL,
            titulo TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS bia_trozos (
            doc INTEGER NOT NULL REFERENCES bia_docs(id) ON DELETE CASCADE,
            n INTEGER NOT NULL,
            texto TEXT NOT NULL,
            vector BLOB NOT NULL,
            PRIMARY KEY (doc, n)
         );",
    )
}

// ---------- Trozos y vectores ----------

/// Parte un texto en trozos de unos `TROZO` caracteres con un poco de solape, cortando en un salto de línea o un
/// espacio cuando se puede. Los trozos vacíos se saltan.
pub(crate) fn trozos(texto: &str) -> Vec<String> {
    let c: Vec<char> = texto.chars().collect();
    let mut v = vec![];
    let mut i = 0;
    while i < c.len() && v.len() < MAX_TROZOS_DOC {
        let mut fin = (i + TROZO).min(c.len());
        if fin < c.len() {
            let desde = i + TROZO / 2;
            if let Some(k) = (desde..fin).rev().find(|&k| c[k] == '\n').or_else(|| (desde..fin).rev().find(|&k| c[k] == ' ')) {
                fin = k + 1;
            }
        }
        let t: String = c[i..fin].iter().collect();
        if !t.trim().is_empty() {
            v.push(t.trim().to_string());
        }
        if fin >= c.len() {
            break;
        }
        i = fin.saturating_sub(SOLAPE).max(i + 1);
    }
    v
}

fn normalizar(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
}

pub(crate) fn a_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub(crate) fn de_bytes(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|x| f32::from_le_bytes([x[0], x[1], x[2], x[3]])).collect()
}

fn producto(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return -1.0;
    }
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// ¿Archivo de texto que vale la pena leer? Por extensión; nunca uno sensible ni oculto.
pub(crate) fn se_lee(nombre: &str) -> bool {
    if nombre.starts_with('.') || crate::archivos::sensible(nombre) {
        return false;
    }
    let ext = nombre.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase()).unwrap_or_default();
    EXTENSIONES.contains(&ext.as_str())
}

/// Un fragmento para la lista de resultados: el trozo sin saltos de línea, como mucho 280 caracteres.
fn fragmento(t: &str) -> String {
    let s: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() > 280 {
        format!("{}…", s.chars().take(280).collect::<String>())
    } else {
        s
    }
}

// ---------- Configuración y estado ----------

#[derive(Clone)]
struct Config {
    servidor: i64,
}

fn config(e: &Estado) -> Option<Config> {
    let v: Value = serde_json::from_str(&e.0.datos.ajuste("busqueda_ia")?).ok()?;
    Some(Config { servidor: v["servidor"].as_i64()? })
}

#[derive(Default, Clone)]
struct Repaso {
    fase: Option<String>,
    error: Option<String>,
    ultimo: Option<i64>,
}

fn repaso() -> &'static Mutex<Repaso> {
    static R: OnceLock<Mutex<Repaso>> = OnceLock::new();
    R.get_or_init(Default::default)
}

fn aviso_repaso() -> &'static tokio::sync::Notify {
    static N: OnceLock<tokio::sync::Notify> = OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

fn poner(f: impl FnOnce(&mut Repaso)) {
    f(&mut repaso().lock().unwrap_or_else(|x| x.into_inner()));
}

/// La raíz real de una fuente del índice: «personal:<id>» (la carpeta personal de esa persona) o una fuente del
/// explorador («carpeta:3», «disco:datos», «nube:2»).
fn raiz(e: &Estado, fuente: &str) -> Option<PathBuf> {
    if let Some(id) = fuente.strip_prefix("personal:") {
        let id: i64 = id.parse().ok()?;
        return std::fs::canonicalize(e.0.config.datos.join("personal").join(id.to_string())).ok();
    }
    crate::archivos::ruta_real(e, fuente, "/").ok().and_then(|p| std::fs::canonicalize(p).ok())
}

/// La fuente que guarda el índice para lo que pide la web: «personal» es la de quien pregunta.
fn fuente_indice(u: &Usuario, fuente: &str) -> String {
    if fuente == "personal" { format!("personal:{}", u.id) } else { fuente.to_string() }
}

fn puede_fuente(u: &Usuario, fuente_indice: &str) -> bool {
    if let Some(id) = fuente_indice.strip_prefix("personal:") {
        return id == u.id.to_string();
    }
    u.rol == "administrador"
}

// ---------- El repaso (índice) ----------

/// Al arrancar: el repaso cada 10 minutos (o cuando se pide).
pub(crate) fn arrancar(e: &Estado) {
    let e = e.clone();
    tokio::spawn(async move {
        loop {
            if config(&e).is_some() {
                let r = repasar(&e).await;
                poner(|x| {
                    x.fase = None;
                    match r {
                        Ok(()) => {
                            x.error = None;
                            x.ultimo = Some(crate::datos::ahora());
                        }
                        Err(m) => x.error = Some(m),
                    }
                });
            }
            let _ = tokio::time::timeout(CADA, aviso_repaso().notified()).await;
        }
    });
}

struct Pendiente {
    origen: String,
    huella: String,
    titulo: String,
    texto: String,
}

async fn repasar(e: &Estado) -> Result<(), String> {
    let cfg = config(e).ok_or("La búsqueda por significado no está activada")?;
    poner(|x| x.fase = Some("Revisando qué cambió…".into()));
    // Vectores de otro modelo no se pueden comparar con los de este: si cambió, se empieza de cero.
    {
        let c = e.0.datos.c();
        let antes: Option<String> = c.query_row("SELECT valor FROM ajustes WHERE clave='busqueda_ia_modelo'", [], |r| r.get(0)).ok();
        if antes.as_deref() != Some(MODELO) {
            let _ = c.execute("DELETE FROM bia_docs", []);
            let _ = c.execute("INSERT INTO ajustes(clave,valor) VALUES('busqueda_ia_modelo',?1) ON CONFLICT(clave) DO UPDATE SET valor=excluded.valor", [MODELO]);
        }
    }
    let conocidos: HashMap<String, String> = {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT origen, huella FROM bia_docs").map_err(|x| x.to_string())?;
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|x| x.to_string())?.filter_map(Result::ok).collect();
        v
    };
    let mut vistos: HashSet<String> = HashSet::new();
    let mut pendientes: Vec<Pendiente> = vec![];
    // Notas.
    {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT id, titulo, cuerpo, cambiada FROM notas").map_err(|x| x.to_string())?;
        let filas: Vec<(i64, String, String, i64)> = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(|x| x.to_string())?.filter_map(Result::ok).collect();
        for (id, titulo, cuerpo, cambiada) in filas {
            let origen = format!("nota:{id}");
            let huella = format!("{cambiada}-{}", cuerpo.len() + titulo.len()); // dos cambios en el mismo segundo
            vistos.insert(origen.clone());
            if conocidos.get(&origen) != Some(&huella) {
                pendientes.push(Pendiente { origen, huella, titulo: titulo.clone(), texto: format!("{titulo}\n\n{cuerpo}") });
            }
        }
    }
    // Archivos de las carpetas elegidas (cada carpeta una vez, aunque la elijan varias personas).
    let carpetas: Vec<(String, String)> = {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT DISTINCT fuente, ruta FROM bia_carpetas").map_err(|x| x.to_string())?;
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|x| x.to_string())?.filter_map(Result::ok).collect();
        v
    };
    let mut contados = 0usize;
    for (fuente, ruta) in carpetas {
        let Some(base) = raiz(e, &fuente) else { continue };
        let Ok(dir) = std::fs::canonicalize(base.join(ruta.trim_start_matches('/'))) else { continue };
        if !dir.starts_with(&base) {
            continue;
        }
        let mut pila = vec![(dir, 0usize)];
        while let Some((d, prof)) = pila.pop() {
            let Ok(l) = std::fs::read_dir(&d) else { continue };
            for x in l.flatten() {
                if contados >= MAX_ARCHIVOS {
                    break;
                }
                let nombre = x.file_name().to_string_lossy().to_string();
                if nombre.starts_with('.') || nombre == ".papelera-crewdeck" {
                    continue;
                }
                let Ok(t) = x.file_type() else { continue };
                if t.is_symlink() {
                    continue; // no se siguen enlaces (podrían salir de la carpeta)
                }
                let p = x.path();
                if t.is_dir() {
                    if prof < MAX_PROFUNDIDAD {
                        pila.push((p, prof + 1));
                    }
                    continue;
                }
                if !t.is_file() || !se_lee(&nombre) {
                    continue;
                }
                let Ok(m) = x.metadata() else { continue };
                if m.len() > MAX_ARCHIVO || m.len() == 0 {
                    continue;
                }
                contados += 1;
                let Ok(rel) = p.strip_prefix(&base) else { continue };
                let origen = format!("{fuente}|/{}", rel.to_string_lossy());
                let huella = format!("{}-{}", m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0), m.len());
                vistos.insert(origen.clone());
                if conocidos.get(&origen) == Some(&huella) {
                    continue;
                }
                let Ok(b) = std::fs::read(&p) else { continue };
                if b.contains(&0) {
                    continue; // no es texto
                }
                pendientes.push(Pendiente { origen, huella, titulo: nombre, texto: String::from_utf8_lossy(&b).to_string() });
            }
        }
    }
    // Lo que ya no está (notas borradas, archivos que se fueron o carpetas que nadie elige ya).
    {
        let c = e.0.datos.c();
        for o in conocidos.keys().filter(|o| !vistos.contains(*o)) {
            let _ = c.execute("DELETE FROM bia_docs WHERE origen=?1", [o]);
        }
    }
    let total = pendientes.len();
    for (k, p) in pendientes.into_iter().enumerate() {
        if config(e).map(|c| c.servidor) != Some(cfg.servidor) {
            return Ok(()); // la desactivaron (o cambiaron de Ollama) a media lectura
        }
        poner(|x| x.fase = Some(format!("Leyendo {} de {total}…", k + 1)));
        let ts = trozos(&p.texto);
        let mut vectores = vec![];
        for lote in ts.chunks(LOTE) {
            let entrada: Vec<String> = lote.iter().map(|t| t.to_string()).collect();
            vectores.extend(crate::ia_local::embeber(e, cfg.servidor, MODELO, &entrada).await?);
        }
        if vectores.len() != ts.len() {
            return Err("La IA local devolvió menos vectores de los pedidos".into());
        }
        let mut c = e.0.datos.c();
        let t = c.transaction().map_err(|x| x.to_string())?;
        t.execute("DELETE FROM bia_docs WHERE origen=?1", [&p.origen]).map_err(|x| x.to_string())?;
        t.execute("INSERT INTO bia_docs (origen,huella,titulo) VALUES (?1,?2,?3)", params![p.origen, p.huella, p.titulo]).map_err(|x| x.to_string())?;
        let doc = t.last_insert_rowid();
        for (n, (texto, mut v)) in ts.into_iter().zip(vectores).enumerate() {
            normalizar(&mut v);
            t.execute("INSERT INTO bia_trozos (doc,n,texto,vector) VALUES (?1,?2,?3,?4)", params![doc, n as i64, texto, a_bytes(&v)]).map_err(|x| x.to_string())?;
        }
        t.commit().map_err(|x| x.to_string())?;
    }
    Ok(())
}

// ---------- Rutas ----------

fn quien(e: &Estado, h: &HeaderMap) -> R<Usuario> {
    let u = usuario_actual(e, h)?;
    if u.rol == "invitado" {
        return Err(error(StatusCode::FORBIDDEN, "Los invitados no usan la búsqueda por significado"));
    }
    Ok(u)
}

fn mis_carpetas(e: &Estado, u: &Usuario) -> Vec<(i64, String, String)> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id, fuente, ruta FROM bia_carpetas WHERE usuario=?1 ORDER BY fuente, ruta") else { return vec![] };
    let v = q.query_map([u.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    v
}

async fn vista(e: &Estado, u: &Usuario) -> Value {
    let cfg = config(e);
    let r = repaso().lock().unwrap_or_else(|x| x.into_inner()).clone();
    let (docs, trozos): (i64, i64) = e.0.datos.c().query_row("SELECT (SELECT COUNT(*) FROM bia_docs), (SELECT COUNT(*) FROM bia_trozos)", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0));
    let servidor = cfg.as_ref().map(|c| c.servidor);
    let carpetas: Vec<Value> = mis_carpetas(e, u)
        .into_iter()
        .map(|(id, f, ruta)| json!({ "id": id, "fuente": if f.starts_with("personal:") { "personal".to_string() } else { f.clone() }, "ruta": ruta, "existe": raiz(e, &f).is_some() }))
        .collect();
    let mut v = json!({
        "activa": cfg.is_some(), "modelo": MODELO, "servidor": servidor,
        "servidor_nombre": servidor.and_then(|s| crate::ia_local::nombre_servidor(e, s)),
        "repaso": { "fase": r.fase, "error": r.error, "ultimo": r.ultimo, "docs": docs, "trozos": trozos },
        "carpetas": carpetas,
    });
    if u.rol == "administrador" {
        v["servidores"] = json!(crate::ia_local::servidores_listos(e).into_iter().map(|(id, n)| json!({ "id": id, "nombre": n })).collect::<Vec<_>>());
        v["bajando"] = servidor.and_then(crate::ia_local::bajada_de).unwrap_or(Value::Null);
    }
    v
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    Ok(Json(vista(&e, &u).await))
}

#[derive(Deserialize)]
pub struct Activar {
    servidor: i64,
}

/// Activar con un Ollama: si le falta el modelo de embeddings, lo manda bajar; el repaso empieza cuando esté.
pub async fn activar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Activar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if !crate::ia_local::servidores_listos(&e).iter().any(|(id, _)| *id == p.servidor) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese servidor de IA local no existe o aún no está listo"));
    }
    let tiene = crate::ia_local::tiene_modelo(&e, p.servidor, MODELO).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo hablar con la IA local: {m}")))?;
    if !tiene {
        crate::ia_local::bajar_para(&e, &h, p.servidor, MODELO).await?;
    }
    e.0.datos.poner_ajuste("busqueda_ia", &json!({ "servidor": p.servidor }).to_string()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} activó la búsqueda por significado", yo.usuario), json!({ "busqueda_ia": p.servidor }));
    if tiene {
        aviso_repaso().notify_one();
    } else {
        // Cuando termine de bajar, el repaso lo intenta (y si aún no está, vuelve a probar en el siguiente).
        let e2 = e.clone();
        tokio::spawn(async move {
            for _ in 0..720 {
                tokio::time::sleep(Duration::from_secs(5)).await;
                match crate::ia_local::bajada_de(p.servidor).map(|b| b["estado"].as_str().unwrap_or("").to_string()) {
                    Some(x) if x == "bajando" => continue,
                    _ => break,
                }
            }
            if config(&e2).is_some() {
                aviso_repaso().notify_one();
            }
        });
    }
    Ok(Json(vista(&e, &yo).await))
}

/// Desactivar: se olvida el Ollama y se borra el índice (las carpetas elegidas se recuerdan).
pub async fn desactivar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    {
        let c = e.0.datos.c();
        let _ = c.execute("DELETE FROM ajustes WHERE clave='busqueda_ia'", []);
        let _ = c.execute("DELETE FROM bia_docs", []);
    }
    poner(|x| *x = Repaso::default());
    crate::bitacora::anotar(&e, "sistema", &format!("{} desactivó la búsqueda por significado y borró su índice", yo.usuario), json!({ "busqueda_ia": null }));
    Ok(Json(vista(&e, &yo).await))
}

#[derive(Deserialize)]
pub struct NuevaCarpeta {
    fuente: String,
    #[serde(default)]
    ruta: String,
}

pub async fn agregar_carpeta(State(e): State<Estado>, h: HeaderMap, Json(p): Json<NuevaCarpeta>) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    let f = fuente_indice(&u, p.fuente.trim());
    if !puede_fuente(&u, &f) {
        return Err(error(StatusCode::FORBIDDEN, "Solo tienes acceso a tu carpeta personal"));
    }
    if f.starts_with("personal:") {
        crate::archivos::dir_personal(&e, &u); // la crea si aún no abrió el explorador
    }
    let base = raiz(&e, &f).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa fuente no existe o no está montada"))?;
    let ruta = if p.ruta.trim().is_empty() { "/".to_string() } else { p.ruta.trim().to_string() };
    if ruta.len() > 1000 || ruta.split('/').any(|x| x == "..") || ruta.chars().any(char::is_control) {
        return Err(error(StatusCode::BAD_REQUEST, "Ruta no válida"));
    }
    let real = std::fs::canonicalize(base.join(ruta.trim_start_matches('/'))).map_err(|_| error(StatusCode::NOT_FOUND, "Esa carpeta no existe"))?;
    if !real.starts_with(&base) || !real.is_dir() {
        return Err(error(StatusCode::BAD_REQUEST, "Eso no es una carpeta de esa fuente"));
    }
    let rel = format!("/{}", real.strip_prefix(&base).map(|x| x.to_string_lossy().to_string()).unwrap_or_default());
    if mis_carpetas(&e, &u).len() >= 20 {
        return Err(error(StatusCode::BAD_REQUEST, "Como mucho 20 carpetas"));
    }
    e.0.datos
        .c()
        .execute("INSERT OR IGNORE INTO bia_carpetas (usuario,fuente,ruta) VALUES (?1,?2,?3)", params![u.id, f, rel])
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    aviso_repaso().notify_one();
    Ok(Json(vista(&e, &u).await))
}

pub async fn quitar_carpeta(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    let n = e.0.datos.c().execute("DELETE FROM bia_carpetas WHERE id=?1 AND usuario=?2", params![id, u.id]).unwrap_or(0);
    if n == 0 {
        return Err(error(StatusCode::NOT_FOUND, "Esa carpeta no está en tu búsqueda"));
    }
    aviso_repaso().notify_one();
    Ok(Json(vista(&e, &u).await))
}

pub async fn repasar_ya(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    if config(&e).is_none() {
        return Err(error(StatusCode::CONFLICT, "La búsqueda por significado no está activada"));
    }
    aviso_repaso().notify_one();
    Ok(Json(vista(&e, &u).await))
}

#[derive(Deserialize)]
pub struct Pregunta {
    #[serde(default)]
    q: String,
}

/// Lo que la persona puede ver de un origen del índice.
enum Visible {
    Nota(i64),
    Archivo { fuente: String, ruta: String },
}

pub async fn buscar(State(e): State<Estado>, h: HeaderMap, Query(p): Query<Pregunta>) -> R<Json<Value>> {
    let u = quien(&e, &h)?;
    let q = p.q.trim();
    if q.chars().count() < 2 || q.len() > 500 {
        return Err(error(StatusCode::BAD_REQUEST, "Escribe qué buscas (de 2 a 500 caracteres)"));
    }
    let cfg = config(&e).ok_or_else(|| error(StatusCode::CONFLICT, "La búsqueda por significado no está activada: un administrador la activa en Ajustes → IA local"))?;
    let mut vq = crate::ia_local::embeber(&e, cfg.servidor, MODELO, &[q.to_string()])
        .await
        .map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("La IA local no respondió: {m}")))?
        .into_iter()
        .next()
        .ok_or_else(|| error(StatusCode::BAD_GATEWAY, "La IA local no devolvió nada"))?;
    normalizar(&mut vq);
    // Qué orígenes puede ver: sus notas y las compartidas; los archivos de sus carpetas elegidas con acceso.
    let notas: HashSet<i64> = {
        let c = e.0.datos.c();
        let mut s = c.prepare("SELECT id FROM notas WHERE compartida=1 OR dueno=?1").map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base"))?;
        let v = s.query_map([u.id], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    let prefijos: Vec<String> = mis_carpetas(&e, &u)
        .into_iter()
        .filter(|(_, f, _)| puede_fuente(&u, f))
        .map(|(_, f, r)| if r == "/" { format!("{f}|/") } else { format!("{f}|{}/", r.trim_end_matches('/')) })
        .collect();
    let visible = |origen: &str| -> Option<Visible> {
        if let Some(id) = origen.strip_prefix("nota:") {
            let id: i64 = id.parse().ok()?;
            return notas.contains(&id).then_some(Visible::Nota(id));
        }
        if !prefijos.iter().any(|p| origen.starts_with(p.as_str())) {
            return None;
        }
        let (f, r) = origen.split_once('|')?;
        Some(Visible::Archivo { fuente: f.to_string(), ruta: r.to_string() })
    };
    let mut mejores: HashMap<i64, (f32, String, String, String)> = HashMap::new();
    {
        let c = e.0.datos.c();
        let mut s = c
            .prepare("SELECT d.id, d.origen, d.titulo, t.texto, t.vector FROM bia_trozos t JOIN bia_docs d ON d.id=t.doc")
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base"))?;
        let filas = s
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, Vec<u8>>(4)?)))
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Error de la base"))?;
        let mut permitido: HashMap<String, bool> = HashMap::new();
        for (doc, origen, titulo, texto, vb) in filas.flatten() {
            let ok = *permitido.entry(origen.clone()).or_insert_with(|| visible(&origen).is_some());
            if !ok {
                continue;
            }
            let p = producto(&vq, &de_bytes(&vb));
            if mejores.get(&doc).is_none_or(|x| p > x.0) {
                mejores.insert(doc, (p, origen, titulo, texto));
            }
        }
    }
    let mut v: Vec<(f32, String, String, String)> = mejores.into_values().filter(|x| x.0 >= 0.35).collect();
    v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let resultados: Vec<Value> = v
        .into_iter()
        .take(12)
        .filter_map(|(p, origen, titulo, texto)| {
            let base = json!({ "titulo": titulo, "fragmento": fragmento(&texto), "puntaje": (p * 100.0).round() / 100.0 });
            match visible(&origen)? {
                Visible::Nota(id) => Some(json!({ "tipo": "nota", "nota": id, "titulo": base["titulo"], "fragmento": base["fragmento"], "puntaje": base["puntaje"] })),
                Visible::Archivo { fuente, ruta } => {
                    let web = if fuente.starts_with("personal:") { "personal".to_string() } else { fuente };
                    let (carpeta, archivo) = ruta.rsplit_once('/').map(|(a, b)| (if a.is_empty() { "/".to_string() } else { a.to_string() }, b.to_string())).unwrap_or(("/".into(), ruta.clone()));
                    Some(json!({ "tipo": "archivo", "fuente": web, "carpeta": carpeta, "archivo": archivo, "titulo": base["titulo"], "fragmento": base["fragmento"], "puntaje": base["puntaje"] }))
                }
            }
        })
        .collect();
    Ok(Json(json!({ "q": q, "resultados": resultados })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn partir() {
        assert!(trozos("").is_empty() && trozos("   \n ").is_empty());
        assert_eq!(trozos("hola mundo"), vec!["hola mundo"]);
        let largo: String = (0..400).map(|i| format!("palabra{i} ")).collect();
        let t = trozos(&largo);
        assert!(t.len() >= 4 && t.iter().all(|x| x.chars().count() <= TROZO));
        // Con solape: el final de uno reaparece al principio del siguiente.
        let fin_0: String = t[0].split_whitespace().last().unwrap().into();
        assert!(t[1].contains(&fin_0));
        let enorme = "a".repeat(TROZO * (MAX_TROZOS_DOC + 50));
        assert_eq!(trozos(&enorme).len(), MAX_TROZOS_DOC);
    }

    #[test]
    fn vectores() {
        let mut v = vec![3.0, 4.0];
        normalizar(&mut v);
        assert!((v[0] - 0.6).abs() < 1e-6 && (v[1] - 0.8).abs() < 1e-6);
        assert_eq!(de_bytes(&a_bytes(&v)), v);
        assert!((producto(&v, &v) - 1.0).abs() < 1e-6);
        assert_eq!(producto(&v, &[1.0]), -1.0);
    }

    #[test]
    fn que_se_lee() {
        for n in ["notas.md", "Receta.TXT", "datos.csv", "pagina.html", "sub.srt"] {
            assert!(se_lee(n), "{n}");
        }
        for n in [".env", ".oculto.md", "foto.jpg", "base.sqlite", "clave.pem", "config.json", "sin_extension", "app.db"] {
            assert!(!se_lee(n), "{n}");
        }
    }

    #[test]
    fn fragmentos() {
        assert_eq!(fragmento("a\n\nb   c"), "a b c");
        assert!(fragmento(&"x ".repeat(400)).ends_with('…'));
    }
}
