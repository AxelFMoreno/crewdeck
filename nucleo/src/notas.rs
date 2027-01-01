//! Fase 5, X1: notas (DISENO §5.10). Markdown con carpeta y etiquetas. Cada persona ve las suyas y las compartidas.
//! Los agentes escriben notas (compartidas, firmadas con su nombre) solo durante un turno en una sala, es decir,
//! cuando alguien se lo pidió en el chat; también pueden buscarlas y leerlas (solo las compartidas).

use crate::api::{error, usuario_actual, Estado, R};
use crate::datos::Usuario;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

const MAX_TITULO: usize = 200;
const MAX_CUERPO: usize = 200_000;
const MAX_CARPETA: usize = 100;
const MAX_ETIQUETAS: usize = 20;
const MAX_ETIQUETA: usize = 40;

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS notas (
            id INTEGER PRIMARY KEY,
            titulo TEXT NOT NULL,
            cuerpo TEXT NOT NULL DEFAULT '',
            carpeta TEXT NOT NULL DEFAULT '',
            etiquetas TEXT NOT NULL DEFAULT '[]',
            dueno INTEGER,
            compartida INTEGER NOT NULL DEFAULT 0,
            autor TEXT NOT NULL,
            agente INTEGER,
            creada INTEGER NOT NULL,
            cambiada INTEGER NOT NULL,
            cambiada_por TEXT NOT NULL DEFAULT ''
         );",
    )
}

#[derive(Deserialize)]
pub struct Pedido {
    titulo: String,
    #[serde(default)]
    cuerpo: String,
    #[serde(default)]
    carpeta: String,
    #[serde(default)]
    etiquetas: Vec<String>,
    #[serde(default)]
    compartida: bool,
}

struct Limpio {
    titulo: String,
    cuerpo: String,
    carpeta: String,
    etiquetas: String,
}

/// Valida y normaliza: título sin saltos, carpeta «a/b» sin «..» ni barras de más, etiquetas en minúsculas sin repetir.
fn limpiar(p: &Pedido) -> Result<Limpio, String> {
    let titulo = p.titulo.split_whitespace().collect::<Vec<_>>().join(" ");
    if titulo.is_empty() {
        return Err("La nota necesita un título".into());
    }
    if titulo.chars().count() > MAX_TITULO {
        return Err(format!("El título admite hasta {MAX_TITULO} caracteres"));
    }
    if p.cuerpo.len() > MAX_CUERPO {
        return Err("La nota es demasiado larga (máximo 200 KB)".into());
    }
    let partes: Vec<String> = p.carpeta.split('/').map(|x| x.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|x| !x.is_empty()).collect();
    if partes.iter().any(|x| x == "." || x == ".." || x.chars().any(char::is_control)) {
        return Err("Nombre de carpeta no válido".into());
    }
    let carpeta = partes.join("/");
    if carpeta.chars().count() > MAX_CARPETA {
        return Err(format!("La carpeta admite hasta {MAX_CARPETA} caracteres"));
    }
    let mut etiquetas: Vec<String> = Vec::new();
    for t in &p.etiquetas {
        let t = t.trim().trim_start_matches('#').to_lowercase().split_whitespace().collect::<Vec<_>>().join("-");
        if t.is_empty() || etiquetas.contains(&t) {
            continue;
        }
        if t.chars().count() > MAX_ETIQUETA || t.chars().any(|c| c.is_control() || c == ',') {
            return Err(format!("Etiqueta no válida: «{t}»"));
        }
        etiquetas.push(t);
    }
    if etiquetas.len() > MAX_ETIQUETAS {
        return Err(format!("Hasta {MAX_ETIQUETAS} etiquetas por nota"));
    }
    Ok(Limpio { titulo, cuerpo: p.cuerpo.replace("\r\n", "\n"), carpeta, etiquetas: json!(etiquetas).to_string() })
}

fn mal(m: String) -> crate::api::Error {
    error(StatusCode::BAD_REQUEST, &m)
}

struct Fila {
    id: i64,
    titulo: String,
    cuerpo: String,
    carpeta: String,
    etiquetas: Value,
    dueno: Option<i64>,
    compartida: bool,
    autor: String,
    agente: Option<i64>,
    creada: i64,
    cambiada: i64,
    cambiada_por: String,
}

const COLS: &str = "id,titulo,cuerpo,carpeta,etiquetas,dueno,compartida,autor,agente,creada,cambiada,cambiada_por";

fn fila(r: &rusqlite::Row) -> rusqlite::Result<Fila> {
    Ok(Fila {
        id: r.get(0)?,
        titulo: r.get(1)?,
        cuerpo: r.get(2)?,
        carpeta: r.get(3)?,
        etiquetas: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or(json!([])),
        dueno: r.get(5)?,
        compartida: r.get(6)?,
        autor: r.get(7)?,
        agente: r.get(8)?,
        creada: r.get(9)?,
        cambiada: r.get(10)?,
        cambiada_por: r.get(11)?,
    })
}

fn extracto(cuerpo: &str) -> String {
    // Sin las imágenes (`![texto](imagenes/…)`): en la lista no dicen nada.
    let sin_img = |l: &str| -> String {
        let mut out = String::new();
        let mut r = l;
        while let Some(i) = r.find("![") {
            let Some(f) = r[i..].find("](").and_then(|j| r[i + j..].find(')').map(|k| i + j + k)) else { break };
            out.push_str(&r[..i]);
            r = &r[f + 1..];
        }
        out.push_str(r);
        out
    };
    // Y sin las marcas de Markdown: negritas, código, enlaces (queda el texto), casillas y tablas.
    let limpio = |l: &str| -> String {
        let l = l.trim();
        if l.starts_with('|') && l.chars().all(|c| "|-: ".contains(c)) {
            return String::new();
        }
        let l = l.trim_start_matches(['#', '>', '-', '*', '+', ' ']);
        let l = l.strip_prefix("[ ] ").or_else(|| l.strip_prefix("[x] ")).or_else(|| l.strip_prefix("[X] ")).unwrap_or(l);
        let mut out = String::new();
        let mut r = sin_img(l);
        // [texto](url) → texto
        while let Some(i) = r.find('[') {
            let Some(j) = r[i..].find("](").map(|j| i + j) else { break };
            let Some(k) = r[j..].find(')').map(|k| j + k) else { break };
            out.push_str(&r[..i]);
            out.push_str(&r[i + 1..j]);
            r = r[k + 1..].to_string();
        }
        out.push_str(&r);
        let out = out.replace("**", "").replace("__", "").replace('`', "").replace("~~", "");
        out.split('|').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
    };
    let t: String = cuerpo.lines().map(limpio).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join(" ");
    let mut s: String = t.chars().take(160).collect();
    if t.chars().count() > 160 {
        s.push('…');
    }
    s
}

fn vista(f: &Fila, yo: Option<&Usuario>, completa: bool) -> Value {
    let mut v = json!({
        "id": f.id, "titulo": f.titulo, "carpeta": f.carpeta, "etiquetas": f.etiquetas, "compartida": f.compartida,
        "autor": f.autor, "de_agente": f.agente.is_some(), "creada": f.creada, "cambiada": f.cambiada, "cambiada_por": f.cambiada_por,
    });
    if let Some(u) = yo {
        v["mia"] = json!(f.dueno == Some(u.id));
        v["puedo_editar"] = json!(puede_editar(f, u));
    }
    if completa {
        v["cuerpo"] = json!(f.cuerpo);
    } else {
        v["extracto"] = json!(extracto(&f.cuerpo));
    }
    v
}

/// Las propias siempre; las compartidas, su dueño o un administrador (las de agentes no tienen dueño).
fn puede_editar(f: &Fila, u: &Usuario) -> bool {
    f.dueno == Some(u.id) || (f.compartida && u.rol == "administrador")
}

fn leer(e: &Estado, id: i64) -> Option<Fila> {
    e.0.datos.c().query_row(&format!("SELECT {COLS} FROM notas WHERE id=?1"), [id], fila).optional().ok().flatten()
}

/// Busca entre las notas visibles: las de `dueno` (si hay) y las compartidas.
fn buscar(e: &Estado, dueno: Option<i64>, q: &str, carpeta: Option<&str>, etiqueta: Option<&str>, limite: i64) -> Vec<Fila> {
    let patron = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let etiqueta = etiqueta.map(|t| format!("%{}%", json!(t.to_lowercase()).to_string().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
    let c = e.0.datos.c();
    let Ok(mut s) = c.prepare(&format!(
        "SELECT {COLS} FROM notas
         WHERE (compartida=1 OR dueno=?1)
           AND (?2='%%' OR titulo LIKE ?2 ESCAPE '\\' OR cuerpo LIKE ?2 ESCAPE '\\')
           AND (?3 IS NULL OR carpeta=?3 OR carpeta LIKE ?3 || '/%')
           AND (?4 IS NULL OR etiquetas LIKE ?4 ESCAPE '\\')
         ORDER BY cambiada DESC LIMIT ?5"
    )) else {
        return vec![];
    };
    s.query_map(params![dueno, patron, carpeta, etiqueta, limite], fila).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
}

#[derive(Deserialize)]
pub struct Filtro {
    #[serde(default)]
    q: String,
    carpeta: Option<String>,
    etiqueta: Option<String>,
}

/// GET /api/notas?q=&carpeta=&etiqueta= → notas visibles (sin el cuerpo), más todas las carpetas y etiquetas visibles.
pub async fn lista(State(e): State<Estado>, h: HeaderMap, Query(f): Query<Filtro>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let carpeta = f.carpeta.filter(|x| !x.is_empty());
    let etiqueta = f.etiqueta.filter(|x| !x.is_empty());
    let todas = buscar(&e, Some(u.id), "", None, None, 100_000);
    // Búsqueda sin acentos ni mayúsculas y por palabras (todas deben salir), como la app de Notas de antes; con un
    // fragmento del texto alrededor de lo encontrado para resaltarlo en la lista.
    let palabras: Vec<Vec<char>> = f.q.split_whitespace().map(|w| plano(w)).filter(|w| !w.is_empty()).collect();
    let mut notas: Vec<(Fila, Option<String>)> = vec![];
    for n in buscar(&e, Some(u.id), "", carpeta.as_deref(), etiqueta.as_deref(), 100_000) {
        if palabras.is_empty() {
            notas.push((n, None));
        } else {
            let (t, c) = (plano(&n.titulo), plano(&n.cuerpo));
            if palabras.iter().all(|w| contiene(&t, w) || contiene(&c, w)) {
                let frag = palabras.iter().find_map(|w| posicion(&c, w)).map(|i| fragmento(&n.cuerpo, i));
                notas.push((n, frag));
            }
        }
        if notas.len() >= 500 {
            break;
        }
    }
    let mut cuentas = serde_json::Map::new();
    for n in &todas {
        let k = n.carpeta.clone();
        let v = cuentas.get(&k).and_then(Value::as_i64).unwrap_or(0) + 1;
        cuentas.insert(k, json!(v));
    }
    let mut carpetas: Vec<String> = todas.iter().map(|n| n.carpeta.clone()).filter(|c| !c.is_empty()).collect();
    carpetas.sort();
    carpetas.dedup();
    let mut etiquetas: Vec<String> = todas.iter().flat_map(|n| n.etiquetas.as_array().cloned().unwrap_or_default()).filter_map(|x| x.as_str().map(String::from)).collect();
    etiquetas.sort();
    etiquetas.dedup();
    let lista: Vec<Value> = notas
        .iter()
        .map(|(n, frag)| {
            let mut v = vista(n, Some(&u), false);
            if let Some(fr) = frag {
                v["fragmento"] = json!(fr);
            }
            v
        })
        .collect();
    Ok(Json(json!({ "notas": lista, "carpetas": carpetas, "etiquetas": etiquetas, "cuentas": cuentas, "total": todas.len() })))
}

/// Texto en minúsculas y sin acentos, letra por letra (mismo número de letras que el original).
fn plano(s: &str) -> Vec<char> {
    s.chars()
        .map(|c| {
            let c = c.to_lowercase().next().unwrap_or(c);
            match c {
                'á' | 'à' | 'ä' | 'â' => 'a',
                'é' | 'è' | 'ë' | 'ê' => 'e',
                'í' | 'ì' | 'ï' | 'î' => 'i',
                'ó' | 'ò' | 'ö' | 'ô' => 'o',
                'ú' | 'ù' | 'ü' | 'û' => 'u',
                'ñ' => 'n',
                x => x,
            }
        })
        .collect()
}
fn posicion(t: &[char], w: &[char]) -> Option<usize> {
    if w.is_empty() || w.len() > t.len() {
        return None;
    }
    (0..=t.len() - w.len()).find(|&i| t[i..i + w.len()] == *w)
}
fn contiene(t: &[char], w: &[char]) -> bool {
    posicion(t, w).is_some()
}
/// Unas 50 letras antes y 110 después de la posición (en letras), en una línea y sin las imágenes.
fn fragmento(cuerpo: &str, i: usize) -> String {
    let cs: Vec<char> = cuerpo.chars().collect();
    let ini = i.saturating_sub(50);
    let fin = (i + 110).min(cs.len());
    let t: String = cs[ini..fin].iter().collect();
    let t = extracto(&t);
    let t = t.trim_end_matches('…');
    format!("{}{}{}", if ini > 0 { "…" } else { "" }, t, if fin < cs.len() { "…" } else { "" })
}

fn visible(f: &Fila, u: &Usuario) -> bool {
    f.compartida || f.dueno == Some(u.id)
}

/// GET /api/notas/{id}
pub async fn ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    match leer(&e, id) {
        Some(f) if visible(&f, &u) => Ok(Json(vista(&f, Some(&u), true))),
        _ => Err(error(StatusCode::NOT_FOUND, "Esa nota no existe")),
    }
}

/// POST /api/notas {titulo, cuerpo, carpeta, etiquetas, compartida}
pub async fn crear(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Pedido>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let l = limpiar(&p).map_err(mal)?;
    let ahora = crate::datos::ahora();
    let id = {
        let c = e.0.datos.c();
        c.execute(
            "INSERT INTO notas (titulo,cuerpo,carpeta,etiquetas,dueno,compartida,autor,creada,cambiada,cambiada_por) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8,?7)",
            params![l.titulo, l.cuerpo, l.carpeta, l.etiquetas, u.id, p.compartida, u.usuario, ahora],
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar la nota"))?;
        c.last_insert_rowid()
    };
    if p.compartida {
        crate::bitacora::anotar(&e, "nota", &format!("{} guardó la nota compartida «{}»", u.usuario, l.titulo), json!({ "nota": id }));
    }
    let f = leer(&e, id).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer la nota"))?;
    Ok(Json(vista(&f, Some(&u), true)))
}

/// PUT /api/notas/{id} (mismo cuerpo que crear). Solo quien puede editarla; compartir o dejar de compartir, solo su dueño.
pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Pedido>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let f = leer(&e, id).filter(|f| visible(f, &u)).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nota no existe"))?;
    if !puede_editar(&f, &u) {
        return Err(error(StatusCode::FORBIDDEN, "Solo su dueño o un administrador puede cambiar esta nota"));
    }
    let compartida = if f.dueno == Some(u.id) { p.compartida } else { f.compartida };
    let l = limpiar(&p).map_err(mal)?;
    e.0.datos
        .c()
        .execute(
            "UPDATE notas SET titulo=?2,cuerpo=?3,carpeta=?4,etiquetas=?5,compartida=?6,cambiada=?7,cambiada_por=?8 WHERE id=?1",
            params![id, l.titulo, l.cuerpo, l.carpeta, l.etiquetas, compartida, crate::datos::ahora(), u.usuario],
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar la nota"))?;
    if compartida != f.compartida {
        let que = if compartida { "compartió" } else { "dejó de compartir" };
        crate::bitacora::anotar(&e, "nota", &format!("{} {que} la nota «{}»", u.usuario, l.titulo), json!({ "nota": id }));
    }
    let f = leer(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nota no existe"))?;
    Ok(Json(vista(&f, Some(&u), true)))
}

/// DELETE /api/notas/{id}
pub async fn borrar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let f = leer(&e, id).filter(|f| visible(f, &u)).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nota no existe"))?;
    if !puede_editar(&f, &u) {
        return Err(error(StatusCode::FORBIDDEN, "Solo su dueño o un administrador puede borrar esta nota"));
    }
    let _ = e.0.datos.c().execute("DELETE FROM notas WHERE id=?1", [id]);
    if f.compartida {
        crate::bitacora::anotar(&e, "nota", &format!("{} borró la nota compartida «{}»", u.usuario, f.titulo), Value::Null);
    }
    Ok(Json(json!({ "ok": true })))
}

/// Al borrar un usuario, sus notas privadas se van con él; las compartidas se quedan (sin dueño, las editan los administradores).
pub fn al_quitar_usuario(e: &Estado, id: i64) {
    let c = e.0.datos.c();
    let _ = c.execute("DELETE FROM notas WHERE dueno=?1 AND compartida=0", [id]);
    let _ = c.execute("UPDATE notas SET dueno=NULL WHERE dueno=?1", [id]);
}

// ---------- Desde el socket de cada agente (`crewdeck-nota`) ----------

/// POST /notas del socket: guarda una nota compartida firmada por el agente. Solo durante un turno en una sala.
pub fn guardar_de_agente(e: &Estado, agente: i64, nombre: &str, sala: Option<i64>, p: &Value) -> (StatusCode, Value) {
    let Some(sala) = sala else {
        return (StatusCode::CONFLICT, json!({ "error": "Solo puedes guardar notas durante un turno en una sala, cuando alguien te lo pide" }));
    };
    let pedido = Pedido {
        titulo: p["titulo"].as_str().unwrap_or_default().to_string(),
        cuerpo: p["cuerpo"].as_str().unwrap_or_default().to_string(),
        carpeta: p["carpeta"].as_str().unwrap_or_default().to_string(),
        etiquetas: p["etiquetas"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
        compartida: true,
    };
    let l = match limpiar(&pedido) {
        Ok(l) => l,
        Err(m) => return (StatusCode::BAD_REQUEST, json!({ "error": m })),
    };
    let ahora = crate::datos::ahora();
    // Si ya hay una nota suya con ese título, se actualiza (así «guárdame…» repetido no crea copias).
    let existente: Option<i64> = e.0.datos.c().query_row("SELECT id FROM notas WHERE agente=?1 AND titulo=?2", params![agente, l.titulo], |r| r.get(0)).optional().ok().flatten();
    let id = {
        let c = e.0.datos.c();
        let r = match existente {
            Some(id) => c.execute(
                "UPDATE notas SET cuerpo=?2,carpeta=?3,etiquetas=?4,cambiada=?5,cambiada_por=?6 WHERE id=?1",
                params![id, l.cuerpo, l.carpeta, l.etiquetas, ahora, nombre],
            ),
            None => c.execute(
                "INSERT INTO notas (titulo,cuerpo,carpeta,etiquetas,dueno,compartida,autor,agente,creada,cambiada,cambiada_por) VALUES (?1,?2,?3,?4,NULL,1,?5,?6,?7,?7,?5)",
                params![l.titulo, l.cuerpo, l.carpeta, l.etiquetas, nombre, agente, ahora],
            ),
        };
        if r.is_err() {
            return (StatusCode::INTERNAL_SERVER_ERROR, json!({ "error": "No se pudo guardar la nota" }));
        }
        existente.unwrap_or_else(|| c.last_insert_rowid())
    };
    let que = if existente.is_some() { "actualizó" } else { "guardó" };
    crate::bitacora::anotar(e, "nota", &format!("{nombre} {que} la nota «{}»", l.titulo), json!({ "nota": id, "sala": sala }));
    (StatusCode::OK, json!({ "id": id, "titulo": l.titulo, "actualizada": existente.is_some() }))
}

/// GET /notas?q= del socket: notas compartidas que coinciden (sin cuerpo, hasta 30).
pub fn buscar_de_agente(e: &Estado, q: &str) -> Value {
    json!({ "notas": buscar(e, None, q.trim(), None, None, 30).iter().map(|n| vista(n, None, false)).collect::<Vec<_>>() })
}

/// GET /notas/{id} del socket: una nota compartida completa.
pub fn ver_de_agente(e: &Estado, id: i64) -> (StatusCode, Value) {
    match leer(e, id) {
        Some(f) if f.compartida => (StatusCode::OK, vista(&f, None, true)),
        _ => (StatusCode::NOT_FOUND, json!({ "error": "Esa nota no existe o no está compartida" })),
    }
}

// ---------- Exportar a Markdown (encargo 59, decisión del proyecto: «solo lector y poder exportar .md») ----------

/// Un nombre de archivo o de carpeta que sirva en Windows, Mac y Linux: sin `/\:*?"<>|` ni controles,
/// sin puntos ni espacios al final, hasta 80 caracteres. Vacío, «.» o «..» → «_».
fn nombre_seguro(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c }).take(80).collect();
    let t = t.trim().trim_end_matches(['.', ' ']).to_string();
    if t.is_empty() || t == "." || t == ".." {
        "_".into()
    } else {
        t
    }
}

/// Fecha local del servidor «AAAA-MM-DD HH:MM:SS» (la da SQLite, como en el chat).
fn fecha_local(e: &Estado, t: i64) -> String {
    e.0.datos.c().query_row("SELECT datetime(?1, 'unixepoch', 'localtime')", [t], |r| r.get(0)).unwrap_or_default()
}

/// La nota en Markdown con su ficha arriba (front matter; los textos van como cadenas JSON, que YAML lee igual).
fn a_md(f: &Fila, creada: &str, cambiada: &str) -> String {
    let mut s = String::from("---\n");
    s.push_str(&format!("titulo: {}\n", json!(f.titulo)));
    if !f.carpeta.is_empty() {
        s.push_str(&format!("carpeta: {}\n", json!(f.carpeta)));
    }
    s.push_str(&format!("etiquetas: {}\n", f.etiquetas));
    s.push_str(&format!("autor: {}\n", json!(f.autor)));
    s.push_str(&format!("compartida: {}\n", f.compartida));
    s.push_str(&format!("creada: {}\ncambiada: {}\n---\n\n", json!(creada), json!(cambiada)));
    s.push_str(&f.cuerpo);
    if !f.cuerpo.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// «AAAA-MM-DD HH:MM:SS» → (hora, fecha) de MS-DOS para el zip.
fn dos(fecha: &str) -> (u16, u16) {
    let n = |a: usize, b: usize| fecha.get(a..b).and_then(|x| x.parse::<u16>().ok()).unwrap_or(0);
    let (an, me, di, ho, mi, se) = (n(0, 4), n(5, 7), n(8, 10), n(11, 13), n(14, 16), n(17, 19));
    if an < 1980 {
        return (0, (1 << 5) | 1);
    }
    ((ho << 11) | (mi << 5) | (se / 2), ((an - 1980) << 9) | (me << 5) | di)
}

/// Un .zip sencillo (deflate, nombres en UTF-8) con (ruta, contenido, fecha local).
fn zip(archivos: &[(String, Vec<u8>, String)]) -> Vec<u8> {
    use std::io::Write;
    let mut out = Vec::new();
    let mut central = Vec::new();
    let u16le = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    let u32le = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    for (ruta, datos, fecha) in archivos {
        let mut crc = flate2::Crc::new();
        crc.update(datos);
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        let _ = z.write_all(datos);
        let comp = z.finish().unwrap_or_default();
        let (hora, dia) = dos(fecha);
        let desde = out.len() as u32;
        let nombre = ruta.as_bytes();
        // Cabecera local.
        u32le(&mut out, 0x0403_4b50);
        for x in [20u16, 0x0800, 8, hora, dia] {
            u16le(&mut out, x);
        }
        for x in [crc.sum(), comp.len() as u32, datos.len() as u32] {
            u32le(&mut out, x);
        }
        u16le(&mut out, nombre.len() as u16);
        u16le(&mut out, 0);
        out.extend_from_slice(nombre);
        out.extend_from_slice(&comp);
        // Entrada del directorio central.
        u32le(&mut central, 0x0201_4b50);
        for x in [20u16, 20, 0x0800, 8, hora, dia] {
            u16le(&mut central, x);
        }
        for x in [crc.sum(), comp.len() as u32, datos.len() as u32] {
            u32le(&mut central, x);
        }
        for x in [nombre.len() as u16, 0, 0, 0, 0] {
            u16le(&mut central, x);
        }
        u32le(&mut central, 0);
        u32le(&mut central, desde);
        central.extend_from_slice(nombre);
    }
    let inicio = out.len() as u32;
    out.extend_from_slice(&central);
    u32le(&mut out, 0x0605_4b50);
    for x in [0u16, 0, archivos.len() as u16, archivos.len() as u16] {
        u16le(&mut out, x);
    }
    u32le(&mut out, central.len() as u32);
    u32le(&mut out, inicio);
    u16le(&mut out, 0);
    out
}

/// Rutas dentro del zip: las carpetas de la nota (cada parte, con nombre seguro) y el título; si dos chocan, « (2)».
fn rutas_zip(notas: &[(String, String)]) -> Vec<String> {
    let mut usadas = std::collections::HashSet::new();
    notas
        .iter()
        .map(|(carpeta, titulo)| {
            let dir: Vec<String> = carpeta.split('/').filter(|x| !x.is_empty()).map(nombre_seguro).collect();
            let base = nombre_seguro(titulo);
            let pre = if dir.is_empty() { String::new() } else { format!("{}/", dir.join("/")) };
            let mut n = 1;
            loop {
                let r = if n == 1 { format!("{pre}{base}.md") } else { format!("{pre}{base} ({n}).md") };
                if usadas.insert(r.to_lowercase()) {
                    break r;
                }
                n += 1;
            }
        })
        .collect()
}

fn adjunto(tipo: &str, nombre: &str, cuerpo: Vec<u8>) -> axum::response::Response {
    use axum::response::IntoResponse;
    let cod: String = nombre.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    ([(axum::http::header::CONTENT_TYPE, tipo.to_string()), (axum::http::header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{cod}"))], cuerpo).into_response()
}

/// GET /api/notas/{id}/exportar → la nota en .md (las que ves: tuyas o compartidas).
pub async fn exportar_una(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> Result<axum::response::Response, crate::api::Error> {
    let u = usuario_actual(&e, &h)?;
    let f = leer(&e, id).filter(|f| visible(f, &u)).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa nota no existe"))?;
    let md = a_md(&f, &fecha_local(&e, f.creada), &fecha_local(&e, f.cambiada));
    Ok(adjunto("text/markdown; charset=utf-8", &format!("{}.md", nombre_seguro(&f.titulo)), md.into_bytes()))
}

/// GET /api/notas/exportar?q=&carpeta=&etiqueta= → un .zip con las notas que ves y cumplen el filtro, en sus carpetas.
pub async fn exportar(State(e): State<Estado>, h: HeaderMap, Query(q): Query<Filtro>) -> Result<axum::response::Response, crate::api::Error> {
    let u = usuario_actual(&e, &h)?;
    let carpeta = q.carpeta.filter(|x| !x.is_empty());
    let etiqueta = q.etiqueta.filter(|x| !x.is_empty());
    let mut notas = buscar(&e, Some(u.id), q.q.trim(), carpeta.as_deref(), etiqueta.as_deref(), 100_000);
    if notas.is_empty() {
        return Err(error(StatusCode::NOT_FOUND, "No hay notas que exportar"));
    }
    notas.sort_by(|a, b| a.carpeta.cmp(&b.carpeta).then(a.creada.cmp(&b.creada)));
    let rutas = rutas_zip(&notas.iter().map(|n| (n.carpeta.clone(), n.titulo.clone())).collect::<Vec<_>>());
    let archivos: Vec<(String, Vec<u8>, String)> = notas
        .iter()
        .zip(rutas)
        .map(|(n, r)| {
            let (cr, ca) = (fecha_local(&e, n.creada), fecha_local(&e, n.cambiada));
            (r, a_md(n, &cr, &ca).into_bytes(), ca)
        })
        .collect();
    let hoy = fecha_local(&e, crate::datos::ahora());
    let sufijo = carpeta.as_deref().map(|c| format!("-{}", nombre_seguro(&c.replace('/', "-")))).unwrap_or_default();
    Ok(adjunto("application/zip", &format!("notas{sufijo}-{}.zip", hoy.get(..10).unwrap_or("")), zip(&archivos)))
}

// ---------- Imágenes de las notas e importar (2026-12-31) ----------
// Las imágenes viven en `datos/notas-imagenes/<nombre>` y la nota las cita como `![texto](imagenes/<nombre>)`
// (la misma convención que la app de Notas de antes). Se sirven solo con sesión.

const MAX_IMAGEN: usize = 10 * 1024 * 1024;
const MAX_IMPORTAR: usize = 2_000;

fn dir_imagenes(datos: &std::path::Path) -> std::path::PathBuf {
    datos.join("notas-imagenes")
}

/// `letras-numeros-guiones.ext` en minúsculas, sin rutas (lo único que se acepta como nombre de imagen).
pub(crate) fn nombre_imagen_valido(n: &str) -> bool {
    let Some((base, ext)) = n.rsplit_once('.') else { return false };
    !base.is_empty()
        && base.len() <= 100
        && base.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !base.starts_with('-')
        && ["png", "jpg", "jpeg", "webp"].contains(&ext)
}

/// Guarda la imagen (comprobando su firma). Con el mismo nombre y el mismo contenido no hace nada; con el mismo
/// nombre y otro contenido, la guarda con otro nombre. Devuelve el nombre final.
fn guardar_imagen(datos: &std::path::Path, pedido: &str, b: &[u8]) -> Result<String, String> {
    use std::os::unix::fs::PermissionsExt;
    let ext = crate::personalizacion::validar(b, MAX_IMAGEN)?;
    let d = dir_imagenes(datos);
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    let limpio: String = pedido.rsplit_once('.').map(|x| x.0).unwrap_or(pedido).to_lowercase().chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '-' }).collect();
    let limpio = limpio.trim_matches('-').chars().take(60).collect::<String>();
    let base = if limpio.is_empty() { "imagen".to_string() } else { limpio };
    // Auditoría 2027-01-01: las imágenes se sirven a cualquiera con sesión que sepa el nombre, así que el nombre lleva
    // siempre 64 bits al azar (no se adivina el de una nota privada ajena). Al importar, el cuerpo de las notas se
    // reescribe con el nombre nuevo (`renombrar_imagenes`).
    let base: String = base.chars().take(40).collect();
    for _ in 0..20 {
        let nombre = format!("{base}-{:016x}.{ext}", rand::random::<u64>());
        let p = d.join(&nombre);
        match std::fs::symlink_metadata(&p) {
            Ok(_) => continue,
            Err(_) => {
                let tmp = d.join(format!(".{nombre}.nuevo"));
                std::fs::write(&tmp, b).map_err(|e| e.to_string())?;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
                return Ok(nombre);
            }
        }
    }
    Err("No se pudo elegir un nombre para la imagen".into())
}

/// GET /api/notas/imagenes/{nombre}
pub async fn imagen(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> Result<axum::response::Response, crate::api::Error> {
    use axum::response::IntoResponse;
    usuario_actual(&e, &h)?;
    if !nombre_imagen_valido(&nombre) {
        return Err(error(StatusCode::NOT_FOUND, "No hay imagen"));
    }
    let b = std::fs::read(dir_imagenes(&e.0.config.datos).join(&nombre)).map_err(|_| error(StatusCode::NOT_FOUND, "No hay imagen"))?;
    let tipo = crate::personalizacion::firma(&b).map(|x| x.1).ok_or_else(|| error(StatusCode::NOT_FOUND, "No hay imagen"))?;
    use axum::http::header;
    Ok(([(header::CONTENT_TYPE, tipo), (header::CACHE_CONTROL, "private, max-age=604800"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CONTENT_SECURITY_POLICY, "default-src 'none'")], b).into_response())
}

#[derive(Deserialize)]
pub struct ImagenNueva {
    #[serde(default)]
    nombre: String,
    /// La imagen en base64.
    datos: String,
}

fn decodificar(b64: &str) -> Result<Vec<u8>, String> {
    use base64::Engine;
    let t = b64.trim();
    let t = t.split_once("base64,").map(|x| x.1).unwrap_or(t);
    base64::engine::general_purpose::STANDARD.decode(t).map_err(|_| "La imagen no llegó bien (base64)".to_string())
}

/// POST /api/notas/imagenes {nombre, datos} → {nombre, markdown}: para pegar o adjuntar una imagen en una nota.
pub async fn subir_imagen(State(e): State<Estado>, h: HeaderMap, Json(p): Json<ImagenNueva>) -> R<Json<Value>> {
    usuario_actual(&e, &h)?;
    let b = decodificar(&p.datos).map_err(mal)?;
    let n = guardar_imagen(&e.0.config.datos, if p.nombre.is_empty() { "imagen" } else { &p.nombre }, &b).map_err(mal)?;
    let texto = n.rsplit_once('.').map(|x| x.0).unwrap_or(&n).replace('-', " ");
    Ok(Json(json!({ "nombre": n, "markdown": format!("![{texto}](imagenes/{n})") })))
}

#[derive(Deserialize)]
pub struct NotaImportada {
    titulo: String,
    #[serde(default)]
    cuerpo: String,
    #[serde(default)]
    carpeta: String,
    #[serde(default)]
    etiquetas: Vec<String>,
    /// Segundos desde 1970 (si falta o no es razonable, ahora).
    creada: Option<i64>,
    cambiada: Option<i64>,
}

#[derive(Deserialize)]
pub struct Importar {
    #[serde(default)]
    notas: Vec<NotaImportada>,
    #[serde(default)]
    imagenes: Vec<ImagenNueva>,
    #[serde(default)]
    compartida: bool,
}

/// Cambia `imagenes/<viejo>` por `imagenes/<nuevo>` en el cuerpo (cuando una imagen tuvo que cambiar de nombre).
fn renombrar_imagenes(cuerpo: &str, cambios: &[(String, String)]) -> String {
    let mut s = cuerpo.to_string();
    for (v, n) in cambios {
        s = s.replace(&format!("(imagenes/{v})"), &format!("(imagenes/{n})"));
    }
    s
}

/// POST /api/notas/importar {notas, imagenes, compartida}: notas de otro Crewdeck o de otra app (Markdown). Quedan a
/// nombre de quien importa. Una nota con el mismo título en la misma carpeta que ya es suya no se duplica.
pub async fn importar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Importar>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    if p.notas.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "El archivo no trae notas"));
    }
    if p.notas.len() > MAX_IMPORTAR {
        return Err(error(StatusCode::BAD_REQUEST, &format!("Se importan hasta {MAX_IMPORTAR} notas de una vez")));
    }
    let datos = e.0.config.datos.clone();
    let mut cambios: Vec<(String, String)> = vec![];
    let mut imagenes = 0;
    let mut avisos: Vec<String> = vec![];
    for i in &p.imagenes {
        match decodificar(&i.datos).and_then(|b| guardar_imagen(&datos, &i.nombre, &b)) {
            Ok(n) => {
                imagenes += 1;
                if n != i.nombre {
                    cambios.push((i.nombre.clone(), n));
                }
            }
            Err(m) => avisos.push(format!("{}: {m}", i.nombre)),
        }
    }
    let ahora = crate::datos::ahora();
    let razonable = |t: Option<i64>| t.filter(|t| *t > 946_684_800 && *t <= ahora + 86_400);
    let (mut creadas, mut omitidas) = (0, 0);
    for n in &p.notas {
        let pedido = Pedido { titulo: n.titulo.clone(), cuerpo: renombrar_imagenes(&n.cuerpo, &cambios), carpeta: n.carpeta.clone(), etiquetas: n.etiquetas.clone(), compartida: p.compartida };
        let l = match limpiar(&pedido) {
            Ok(l) => l,
            Err(m) => {
                avisos.push(format!("{}: {m}", n.titulo));
                continue;
            }
        };
        let c = e.0.datos.c();
        let ya: bool = c.query_row("SELECT 1 FROM notas WHERE dueno=?1 AND titulo=?2 AND carpeta=?3", params![u.id, l.titulo, l.carpeta], |_| Ok(())).optional().ok().flatten().is_some();
        if ya {
            omitidas += 1;
            continue;
        }
        let creada = razonable(n.creada).unwrap_or(ahora);
        let cambiada = razonable(n.cambiada).unwrap_or(creada).max(creada);
        if c.execute(
            "INSERT INTO notas (titulo,cuerpo,carpeta,etiquetas,dueno,compartida,autor,creada,cambiada,cambiada_por) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?7)",
            params![l.titulo, l.cuerpo, l.carpeta, l.etiquetas, u.id, p.compartida, u.usuario, creada, cambiada],
        )
        .is_ok()
        {
            creadas += 1;
        } else {
            avisos.push(format!("{}: no se pudo guardar", n.titulo));
        }
    }
    crate::bitacora::anotar(&e, "nota", &format!("{} importó {creadas} notas ({imagenes} imágenes)", u.usuario), json!({ "ruta": "notas" }));
    avisos.truncate(30);
    Ok(Json(json!({ "creadas": creadas, "omitidas": omitidas, "imagenes": imagenes, "avisos": avisos })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn imagenes_de_notas() {
        assert!(nombre_imagen_valido("nestling-21-cumplemeses-674042f1c.png"));
        for n in ["../x.png", "a/b.png", "X.png", "-a.png", "a.svg", "a", ".png", "a.png.exe"] {
            assert!(!nombre_imagen_valido(n), "{n}");
        }
        let d = std::env::temp_dir().join(format!("cd-notas-img-{}", rand::random::<u32>()));
        let png = [0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];
        // Siempre con 64 bits al azar: dos subidas iguales no comparten nombre y no se adivina.
        let a = guardar_imagen(&d, "foto-1.png", &png).unwrap();
        let b = guardar_imagen(&d, "foto-1.png", &png).unwrap();
        assert!(a.starts_with("foto-1-") && a.ends_with(".png") && a.len() == "foto-1-".len() + 16 + 4 && nombre_imagen_valido(&a), "{a}");
        assert_ne!(a, b);
        assert!(guardar_imagen(&d, "x.png", b"<svg></svg>").is_err(), "sin firma de imagen no entra");
        let c = guardar_imagen(&d, "../../etc/Foto Grande.PNG", &png).unwrap();
        assert!(c.starts_with("etc-foto-grande-") && nombre_imagen_valido(&c), "{c}");
        assert_eq!(extracto("# Hola\n\n![foto](imagenes/a.png)\nTexto ![x](imagenes/b.png) fin"), "Hola Texto  fin");
        assert_eq!(extracto("Poner **el NAS** en `otra`\n- [x] Router [aquí](https://a.b)\n| A | B |\n|---|---|\n| 1 | 2 |"), "Poner el NAS en otra Router aquí A · B 1 · 2");
        assert!(contiene(&plano("Configuración del Router"), &plano("CONFIGURACION")));
        assert!(!contiene(&plano("abc"), &plano("abcd")));
        let f = fragmento(&format!("{}palabra clave {}", "x ".repeat(60), "y ".repeat(80)), 120);
        assert!(f.starts_with('…') && f.ends_with('…') && f.contains("palabra clave"), "{f}");
        assert_eq!(renombrar_imagenes("a ![x](imagenes/foto-1.png) b", &[("foto-1.png".into(), "foto-2.png".into())]), "a ![x](imagenes/foto-2.png) b");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn exportar_md_y_zip() {
        assert_eq!(nombre_seguro("Wifi: casa/invitados?"), "Wifi- casa-invitados-");
        assert_eq!(nombre_seguro(" .. "), "_");
        assert_eq!(nombre_seguro("Fin..."), "Fin");
        assert_eq!(nombre_seguro("a\nb"), "a-b");
        let r = rutas_zip(&[("Casa/Red".into(), "Wifi".into()), ("Casa/Red".into(), "wifi".into()), ("".into(), "Suelta".into()), ("../x".into(), "a/b".into())]);
        assert_eq!(r, ["Casa/Red/Wifi.md", "Casa/Red/wifi (2).md", "Suelta.md", "_/x/a-b.md"]);
        let f = Fila {
            id: 1, titulo: "Wifi \"casa\"".into(), cuerpo: "# Hola".into(), carpeta: "Casa".into(), etiquetas: json!(["red"]), dueno: Some(1),
            compartida: true, autor: "ana".into(), agente: None, creada: 0, cambiada: 0, cambiada_por: "ana".into(),
        };
        let md = a_md(&f, "2026-12-21 10:00:00", "2026-12-21 11:30:04");
        assert!(md.starts_with("---\ntitulo: \"Wifi \\\"casa\\\"\"\ncarpeta: \"Casa\"\netiquetas: [\"red\"]\nautor: \"ana\"\ncompartida: true\n"));
        assert!(md.ends_with("---\n\n# Hola\n"));
        assert_eq!(dos("2026-12-21 11:30:04"), ((11 << 11) | (30 << 5) | 2, (46 << 9) | (12 << 5) | 21));
        // El zip: dos entradas que se pueden leer de vuelta.
        let z = zip(&[("Casa/Wifi.md".into(), b"hola hola hola".to_vec(), "2026-12-21 11:30:04".into()), ("Ñu.md".into(), vec![], "2026-12-21 11:30:04".into())]);
        assert_eq!(&z[..4], &[0x50, 0x4b, 0x03, 0x04]);
        let fin = &z[z.len() - 22..];
        assert_eq!(&fin[..4], &[0x50, 0x4b, 0x05, 0x06]);
        assert_eq!(u16::from_le_bytes([fin[10], fin[11]]), 2);
        let (clen, nlen) = (u32::from_le_bytes(z[18..22].try_into().unwrap()) as usize, u16::from_le_bytes([z[26], z[27]]) as usize);
        assert_eq!(&z[30..30 + nlen], b"Casa/Wifi.md");
        let mut d = flate2::read::DeflateDecoder::new(&z[30 + nlen..30 + nlen + clen]);
        let mut s = String::new();
        std::io::Read::read_to_string(&mut d, &mut s).unwrap();
        assert_eq!(s, "hola hola hola");
    }

    fn p(titulo: &str, carpeta: &str, etiquetas: &[&str]) -> Pedido {
        Pedido { titulo: titulo.into(), cuerpo: String::new(), carpeta: carpeta.into(), etiquetas: etiquetas.iter().map(|x| x.to_string()).collect(), compartida: false }
    }

    #[test]
    fn limpieza() {
        let l = limpiar(&p("  Wifi   de\n casa ", " Casa / /Red ", &["#Red", "red", "Contraseñas Wifi"])).unwrap();
        assert_eq!(l.titulo, "Wifi de casa");
        assert_eq!(l.carpeta, "Casa/Red");
        assert_eq!(l.etiquetas, r#"["red","contraseñas-wifi"]"#);
        assert!(limpiar(&p("", "", &[])).is_err());
        assert!(limpiar(&p("x", "a/../b", &[])).is_err());
        assert!(limpiar(&p("x", "", &["a,b"])).is_err());
        assert_eq!(extracto("# Título\n\n- uno\n- dos"), "Título uno dos");
    }
}
