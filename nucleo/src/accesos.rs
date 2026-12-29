//! «Mis apps» en el menú (README, «Por hacer: accesos en el menú»): contenedores, direcciones de la red de casa y
//! enlaces externos fijados por cada usuario; el administrador puede compartirlos con toda la casa.
//! La interfaz los abre en una ventana dentro del panel si la app lo permite (`incrustable`), y si no en otra pestaña.
//! El intermediario para abrirlos por dominio o VPN llega con X4.
//!
//! También guarda las preferencias por usuario que no son de la cuenta (tabla `preferencias_usuario`).

use crate::api::{admin, error, usuario_actual, Estado, R};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

const MAX_POR_USUARIO: i64 = 100;
const TIPOS: [&str; 3] = ["contenedor", "local", "externo"];

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS accesos (
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           usuario_id INTEGER REFERENCES usuarios(id) ON DELETE CASCADE, -- NULL: compartido con la casa
           nombre TEXT NOT NULL, tipo TEXT NOT NULL, url TEXT, contenedor TEXT, puerto INTEGER, ruta TEXT NOT NULL DEFAULT '/',
           seguro INTEGER NOT NULL DEFAULT 0, icono TEXT, incrustable INTEGER, creado INTEGER NOT NULL, creado_por TEXT);
         CREATE TABLE IF NOT EXISTS preferencias_usuario (
           usuario_id INTEGER NOT NULL REFERENCES usuarios(id) ON DELETE CASCADE, clave TEXT NOT NULL, valor TEXT NOT NULL,
           PRIMARY KEY (usuario_id, clave));",
    )
}

// ---------- Preferencias por usuario ----------

pub(crate) fn preferencia(e: &Estado, usuario: i64, clave: &str) -> Option<Value> {
    let s: Option<String> = e.0.datos.c().query_row("SELECT valor FROM preferencias_usuario WHERE usuario_id=?1 AND clave=?2", params![usuario, clave], |r| r.get(0)).optional().ok()?;
    serde_json::from_str(&s?).ok()
}

pub(crate) fn poner_preferencia(e: &Estado, usuario: i64, clave: &str, valor: &Value) -> R<()> {
    e.0.datos
        .c()
        .execute("INSERT INTO preferencias_usuario (usuario_id,clave,valor) VALUES (?1,?2,?3) ON CONFLICT(usuario_id,clave) DO UPDATE SET valor=excluded.valor", params![usuario, clave, valor.to_string()])
        .map(|_| ())
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))
}

// ---------- Validaciones ----------

/// http(s), sin usuario:clave, sin espacios ni caracteres de control. Devuelve el anfitrión.
fn anfitrion(url: &str) -> Option<String> {
    if url.len() > 500 || url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return None;
    }
    let resto = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"))?;
    let autoridad = resto.split(['/', '?', '#']).next()?;
    if autoridad.is_empty() || autoridad.contains('@') {
        return None;
    }
    let host = if let Some(r) = autoridad.strip_prefix('[') { r.split(']').next()?.to_string() } else { autoridad.rsplit_once(':').map_or(autoridad, |(h, p)| if p.chars().all(|c| c.is_ascii_digit()) { h } else { autoridad }).to_string() };
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))).then_some(host.to_lowercase())
}

/// ¿Es una dirección de la red de casa? (IP privada o nombre .local/.lan/.home/.internal o sin punto)
fn de_casa(host: &str) -> bool {
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        return ip.is_private() || ip.is_loopback() || ip.is_link_local();
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        return ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80;
    }
    !host.contains('.') || [".local", ".lan", ".home", ".internal", ".home.arpa"].iter().any(|s| host.ends_with(s))
}

fn ruta_valida(r: &str) -> bool {
    r.starts_with('/') && r.len() <= 300 && !r.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\')
}

fn icono_valido(i: &str) -> bool {
    let tienda = i.strip_prefix("/api/tienda/apps/").and_then(|r| r.strip_suffix("/icono")).is_some_and(|r| {
        let mut p = r.splitn(2, '/');
        p.next().is_some_and(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())) && p.next().is_some_and(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) && !a.contains(".."))
    });
    tienda || anfitrion(i).is_some()
}

fn nombre_limpio(n: &str) -> String {
    n.trim().chars().filter(|c| !c.is_control()).take(40).collect()
}

/// El anfitrión con el que se entró al panel (para armar la dirección de los contenedores).
fn host_peticion(h: &HeaderMap) -> String {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("localhost");
    let sin_puerto = if host.starts_with('[') { host.split(']').next().map(|x| format!("{x}]")).unwrap_or_default() } else { host.split(':').next().unwrap_or("").to_string() };
    if sin_puerto.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)) && !sin_puerto.is_empty() { sin_puerto } else { "localhost".into() }
}

// ---------- Lectura ----------

struct Fila {
    id: i64,
    usuario_id: Option<i64>,
    nombre: String,
    tipo: String,
    url: Option<String>,
    contenedor: Option<String>,
    puerto: Option<i64>,
    ruta: String,
    seguro: bool,
    icono: Option<String>,
    incrustable: Option<bool>,
}

const COLUMNAS: &str = "id,usuario_id,nombre,tipo,url,contenedor,puerto,ruta,seguro,icono,incrustable";

fn fila(r: &rusqlite::Row) -> rusqlite::Result<Fila> {
    Ok(Fila {
        id: r.get(0)?,
        usuario_id: r.get(1)?,
        nombre: r.get(2)?,
        tipo: r.get(3)?,
        url: r.get(4)?,
        contenedor: r.get(5)?,
        puerto: r.get(6)?,
        ruta: r.get(7)?,
        seguro: r.get::<_, i64>(8)? != 0,
        icono: r.get(9)?,
        incrustable: r.get::<_, Option<i64>>(10)?.map(|v| v != 0),
    })
}

fn leer(e: &Estado, id: i64) -> Option<Fila> {
    e.0.datos.c().query_row(&format!("SELECT {COLUMNAS} FROM accesos WHERE id=?1"), [id], fila).optional().ok()?
}

impl Fila {
    fn direccion(&self, host: &str) -> String {
        match self.tipo.as_str() {
            "contenedor" => format!("{}://{host}:{}{}", if self.seguro { "https" } else { "http" }, self.puerto.unwrap_or(80), self.ruta),
            _ => self.url.clone().unwrap_or_default(),
        }
    }

    fn vista(&self, host: &str, yo: i64, soy_admin: bool) -> Value {
        let icono = self.icono.as_ref().map(|i| if i.starts_with('/') { i.clone() } else { format!("/api/accesos/{}/icono", self.id) });
        json!({
            "id": self.id, "nombre": self.nombre, "tipo": self.tipo, "url": self.direccion(host),
            "contenedor": self.contenedor, "puerto": self.puerto, "ruta": self.ruta, "seguro": self.seguro,
            "icono": icono, "incrustable": self.incrustable,
            "compartido": self.usuario_id.is_none(),
            "editable": self.usuario_id == Some(yo) || (self.usuario_id.is_none() && soy_admin),
        })
    }
}

/// Destino del intermediario de «Mis apps» (X4): solo accesos que este usuario ve **y** que fijó un administrador
/// (compartidos o propios de un administrador), de contenedor o de la red de casa, por http. → (nombre, anfitrión, puerto, ruta)
/// → (nombre, host, puerto, ruta de inicio, https). Las apps https también van por el intermediario (revisión externa,
/// punto 4): abiertas directo en `https://mismo-equipo:puerto` recibirían la cookie de sesión del panel, porque las
/// cookies no se separan por puerto.
pub(crate) fn destino_intermediario(e: &Estado, id: i64, usuario: i64) -> Result<(String, String, u16, String, bool), &'static str> {
    let f = leer(e, id).filter(|f| visible(f, usuario)).ok_or("Esa app no existe o no es tuya")?;
    let de_admin = match f.usuario_id {
        None => true,
        Some(u) => e.0.datos.c().query_row("SELECT rol FROM usuarios WHERE id=?1", [u], |r| r.get::<_, String>(0)).is_ok_and(|r| r == "administrador"),
    };
    if !de_admin {
        return Err("Solo se abren por Crewdeck las apps que fijó un administrador");
    }
    let seguro = f.seguro;
    match f.tipo.as_str() {
        "contenedor" => Ok((f.nombre, "127.0.0.1".into(), f.puerto.unwrap_or(if seguro { 443 } else { 80 }) as u16, f.ruta, seguro)),
        "local" => {
            let url = f.url.unwrap_or_default();
            let (resto, seguro) = match url.strip_prefix("https://") {
                Some(r) => (r, true),
                None => (url.strip_prefix("http://").ok_or("Dirección no válida")?, false),
            };
            let (hp, ruta) = resto.split_once('/').map(|(a, b)| (a.to_string(), format!("/{b}"))).unwrap_or((resto.to_string(), "/".into()));
            let (h, p) = match hp.rsplit_once(':') {
                Some((h, p)) if !h.ends_with(']') || hp.starts_with('[') => (h.trim_matches(['[', ']']).to_string(), p.parse::<u16>().map_err(|_| "Puerto no válido")?),
                _ => (hp.clone(), if seguro { 443 } else { 80 }),
            };
            Ok((f.nombre, h, p, ruta, seguro))
        }
        _ => Err("Los enlaces externos se abren en una pestaña nueva"),
    }
}

/// ¿Puede verlo este usuario? (los suyos y los compartidos)
fn visible(f: &Fila, yo: i64) -> bool {
    f.usuario_id.is_none() || f.usuario_id == Some(yo)
}

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let host = host_peticion(&h);
    let soy_admin = u.rol == "administrador";
    let filas: Vec<Fila> = {
        let c = e.0.datos.c();
        let mut st = c.prepare(&format!("SELECT {COLUMNAS} FROM accesos WHERE usuario_id IS NULL OR usuario_id=?1 ORDER BY id")).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?;
        let v = st.query_map([u.id], fila).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer"))?.flatten().collect();
        v
    };
    // Orden propio de cada usuario; lo nuevo va al final.
    let orden: Vec<i64> = preferencia(&e, u.id, "accesos_orden").and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let mut filas = filas;
    filas.sort_by_key(|f| (orden.iter().position(|x| *x == f.id).unwrap_or(usize::MAX), f.id));
    let activo = preferencia(&e, u.id, "mis_apps").and_then(|v| v.as_bool()).unwrap_or(false);
    Ok(Json(json!({ "activo": activo, "accesos": filas.iter().map(|f| f.vista(&host, u.id, soy_admin)).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
pub struct Ajustes {
    activo: bool,
}

pub async fn ajustes(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Ajustes>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    poner_preferencia(&e, u.id, "mis_apps", &json!(p.activo))?;
    Ok(Json(json!({ "activo": p.activo })))
}

#[derive(Deserialize)]
pub struct Orden {
    ids: Vec<i64>,
}

pub async fn ordenar(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Orden>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let ids: Vec<i64> = p.ids.into_iter().take(500).collect();
    poner_preferencia(&e, u.id, "accesos_orden", &json!(ids))?;
    Ok(Json(json!({ "ok": true })))
}

// ---------- Crear, cambiar y quitar ----------

#[derive(Deserialize, Default)]
pub struct Datos {
    #[serde(default)]
    nombre: Option<String>,
    #[serde(default)]
    tipo: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    contenedor: Option<String>,
    #[serde(default)]
    puerto: Option<i64>,
    #[serde(default)]
    ruta: Option<String>,
    #[serde(default)]
    seguro: Option<bool>,
    /// `null` lo quita; ausente lo deja.
    #[serde(default, deserialize_with = "doble_opcion")]
    icono: Option<Option<String>>,
    #[serde(default)]
    compartido: Option<bool>,
}

fn doble_opcion<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// Valida y normaliza; `antes` son los valores actuales al cambiar.
fn validar(p: &Datos, antes: Option<&Fila>) -> R<Fila> {
    let mal = |m: &str| error(StatusCode::BAD_REQUEST, m);
    let nombre = p.nombre.as_deref().map(nombre_limpio).or_else(|| antes.map(|a| a.nombre.clone())).unwrap_or_default();
    if nombre.is_empty() {
        return Err(mal("Ponle un nombre"));
    }
    let tipo = p.tipo.clone().or_else(|| antes.map(|a| a.tipo.clone())).unwrap_or_default();
    if !TIPOS.contains(&tipo.as_str()) {
        return Err(mal("Tipo no válido (contenedor, local o externo)"));
    }
    let mut f = Fila {
        id: antes.map_or(0, |a| a.id),
        usuario_id: None,
        nombre,
        tipo: tipo.clone(),
        url: None,
        contenedor: None,
        puerto: None,
        ruta: "/".into(),
        seguro: p.seguro.or(antes.map(|a| a.seguro)).unwrap_or(false),
        icono: match &p.icono {
            Some(i) => i.as_ref().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            None => antes.and_then(|a| a.icono.clone()),
        },
        incrustable: None,
    };
    if let Some(i) = &f.icono {
        if !icono_valido(i) {
            return Err(mal("El icono debe ser una dirección http(s)"));
        }
    }
    if tipo == "contenedor" {
        let c = p.contenedor.clone().or_else(|| antes.and_then(|a| a.contenedor.clone())).unwrap_or_default();
        if c.is_empty() || c.len() > 128 || !c.chars().all(|x| x.is_ascii_alphanumeric() || "_.-".contains(x)) {
            return Err(mal("Contenedor no válido"));
        }
        let puerto = p.puerto.or(antes.and_then(|a| a.puerto)).unwrap_or(0);
        if !(1..=65535).contains(&puerto) {
            return Err(mal("Puerto no válido"));
        }
        let ruta = p.ruta.clone().or_else(|| antes.map(|a| a.ruta.clone())).unwrap_or_else(|| "/".into());
        if !ruta_valida(&ruta) {
            return Err(mal("La ruta empieza por / y no lleva espacios"));
        }
        f.contenedor = Some(c);
        f.puerto = Some(puerto);
        f.ruta = ruta;
    } else {
        let url = p.url.clone().or_else(|| antes.and_then(|a| a.url.clone())).unwrap_or_default().trim().to_string();
        let host = anfitrion(&url).ok_or_else(|| mal("La dirección empieza por http:// o https://"))?;
        if tipo == "local" && !de_casa(&host) {
            return Err(mal("Esa dirección no es de la red de casa: guárdala como enlace externo"));
        }
        f.seguro = url.starts_with("https://");
        f.url = Some(url);
    }
    Ok(f)
}

pub async fn crear(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Datos>) -> R<(StatusCode, Json<Value>)> {
    let u = usuario_actual(&e, &h)?;
    let compartido = p.compartido.unwrap_or(false);
    if compartido && u.rol != "administrador" {
        return Err(error(StatusCode::FORBIDDEN, "Solo un administrador comparte accesos con la casa"));
    }
    let f = validar(&p, None)?;
    let id = guardar_nuevo(&e, &u, f, compartido)?;
    let f = leer(&e, id).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    Ok((StatusCode::CREATED, Json(f.vista(&host_peticion(&h), u.id, u.rol == "administrador"))))
}

fn guardar_nuevo(e: &Estado, u: &crate::datos::Usuario, f: Fila, compartido: bool) -> R<i64> {
    let c = e.0.datos.c();
    let n: i64 = c.query_row("SELECT COUNT(*) FROM accesos WHERE usuario_id IS ?1", [if compartido { None } else { Some(u.id) }], |r| r.get(0)).unwrap_or(0);
    if n >= MAX_POR_USUARIO {
        return Err(error(StatusCode::CONFLICT, "Ya hay 100 accesos: quita alguno"));
    }
    c.execute(
        "INSERT INTO accesos (usuario_id,nombre,tipo,url,contenedor,puerto,ruta,seguro,icono,creado,creado_por) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![if compartido { None } else { Some(u.id) }, f.nombre, f.tipo, f.url, f.contenedor, f.puerto, f.ruta, f.seguro as i64, f.icono, crate::datos::ahora(), u.usuario],
    )
    .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let id = c.last_insert_rowid();
    drop(c);
    if compartido {
        crate::bitacora::anotar(e, "sistema", &format!("{} compartió «{}» en Mis apps con toda la casa", u.usuario, f.nombre), json!({ "ruta": "ajustes" }));
    }
    Ok(id)
}

/// El acceso, si este usuario puede cambiarlo.
fn editable(e: &Estado, u: &crate::datos::Usuario, id: i64) -> R<Fila> {
    let f = leer(e, id).filter(|f| visible(f, u.id)).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese acceso no existe"))?;
    if f.usuario_id.is_none() && u.rol != "administrador" {
        return Err(error(StatusCode::FORBIDDEN, "Los accesos compartidos los cambia un administrador"));
    }
    Ok(f)
}

pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Datos>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let antes = editable(&e, &u, id)?;
    if p.compartido.is_some() {
        return Err(error(StatusCode::BAD_REQUEST, "Para compartirlo o dejar de compartirlo, crea otro"));
    }
    let f = validar(&p, Some(&antes))?;
    // Si cambia la dirección, hay que volver a comprobar si se deja abrir dentro del panel.
    let misma = f.direccion("x") == antes.direccion("x");
    e.0.datos
        .c()
        .execute(
            "UPDATE accesos SET nombre=?2,tipo=?3,url=?4,contenedor=?5,puerto=?6,ruta=?7,seguro=?8,icono=?9,incrustable=CASE WHEN ?10 THEN incrustable ELSE NULL END WHERE id=?1",
            params![id, f.nombre, f.tipo, f.url, f.contenedor, f.puerto, f.ruta, f.seguro as i64, f.icono, misma],
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    // Otra dirección es otra app: fuera sus sesiones y a otro puerto (otro origen; las cookies que guardó la de antes
    // van firmadas con el puerto viejo y ya no le llegan a la nueva). Segunda auditoría 2026-12.
    if !misma {
        crate::intermediario::olvidar_app(&e, id);
    }
    let f = leer(&e, id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese acceso no existe"))?;
    Ok(Json(f.vista(&host_peticion(&h), u.id, u.rol == "administrador")))
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let f = editable(&e, &u, id)?;
    e.0.datos.c().execute("DELETE FROM accesos WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo quitar"))?;
    // Fuera sus sesiones abiertas y su puerto (auditoría 2026-12).
    crate::intermediario::olvidar_app(&e, id);
    if f.usuario_id.is_none() {
        crate::bitacora::anotar(&e, "sistema", &format!("{} quitó «{}» de Mis apps de la casa", u.usuario, f.nombre), json!({ "ruta": "ajustes" }));
    }
    Ok(Json(json!({ "quitado": id })))
}

// ---------- Para «Mi router» (encargo 60) ----------

/// ¿Ya ve este usuario un acceso de la red de casa a ese host (suyo o compartido)?
pub(crate) fn hay_local_en(e: &Estado, usuario: i64, host: &str) -> bool {
    let c = e.0.datos.c();
    let Ok(mut st) = c.prepare("SELECT url FROM accesos WHERE tipo='local' AND (usuario_id IS NULL OR usuario_id=?1)") else { return false };
    let urls: Vec<Option<String>> = st.query_map([usuario], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
    urls.iter().flatten().any(|u| anfitrion(u).as_deref() == Some(host))
}

/// Crea un acceso de la red de casa con las mismas reglas que el formulario; devuelve su vista.
pub(crate) fn crear_local(e: &Estado, u: &crate::datos::Usuario, nombre: &str, url: &str, compartido: bool, h: &HeaderMap) -> R<Value> {
    let d = Datos { nombre: Some(nombre.into()), tipo: Some("local".into()), url: Some(url.into()), ..Default::default() };
    let f = validar(&d, None)?;
    let id = guardar_nuevo(e, u, f, compartido)?;
    let f = leer(e, id).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    Ok(f.vista(&host_peticion(h), u.id, u.rol == "administrador"))
}

// ---------- Desde Docker ----------

#[derive(Deserialize)]
pub struct DesdeDocker {
    contenedor: String,
    #[serde(default)]
    puerto: Option<i64>,
    #[serde(default)]
    nombre: Option<String>,
    #[serde(default)]
    compartido: bool,
}

/// «Fijar en el menú» en un contenedor (solo administradores, como Docker): nombre, puerto e icono salen solos.
pub async fn desde_docker(State(e): State<Estado>, h: HeaderMap, Json(p): Json<DesdeDocker>) -> R<(StatusCode, Json<Value>)> {
    let u = admin(&e, &h)?;
    let (nombre_ct, mostrar, puertos, icono) = crate::docker::datos_para_acceso(&e, p.contenedor.trim()).await?;
    let puerto = match p.puerto {
        Some(x) => x,
        None => *puertos.first().ok_or_else(|| error(StatusCode::BAD_REQUEST, "Ese contenedor no publica ningún puerto: no se puede abrir desde el navegador"))? as i64,
    };
    let nombre = p.nombre.as_deref().map(nombre_limpio).filter(|n| !n.is_empty()).unwrap_or(mostrar);
    let d = Datos { nombre: Some(nombre), tipo: Some("contenedor".into()), contenedor: Some(nombre_ct), puerto: Some(puerto), icono: Some(icono), ..Default::default() };
    let f = validar(&d, None)?;
    let id = guardar_nuevo(&e, &u, f, p.compartido)?;
    let f = leer(&e, id).ok_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    Ok((StatusCode::CREATED, Json(json!({ "acceso": f.vista(&host_peticion(&h), u.id, true), "puertos": puertos }))))
}

// ---------- Para Forgejo (encargo 66) ----------

/// El host con el que se entró al panel (sin puerto), para armar direcciones de las apps.
pub(crate) fn host_de(h: &HeaderMap) -> String {
    host_peticion(h)
}

/// Fija un contenedor en Mis apps (compartido o no) con las mismas reglas que el formulario.
pub(crate) fn crear_contenedor(e: &Estado, u: &crate::datos::Usuario, nombre: &str, contenedor: &str, puerto: i64, compartido: bool) -> R<i64> {
    let d = Datos { nombre: Some(nombre.into()), tipo: Some("contenedor".into()), contenedor: Some(contenedor.into()), puerto: Some(puerto), ..Default::default() };
    let f = validar(&d, None)?;
    guardar_nuevo(e, u, f, compartido)
}

/// Quita de Mis apps (de todos) los accesos a un contenedor que ya no existe.
pub(crate) fn quitar_de_contenedor(e: &Estado, contenedor: &str) {
    let ids: Vec<i64> = {
        let c = e.0.datos.c();
        let mut q = match c.prepare("SELECT id FROM accesos WHERE tipo='contenedor' AND contenedor=?1") {
            Ok(q) => q,
            Err(_) => return,
        };
        q.query_map([contenedor], |r| r.get(0)).map(|x| x.flatten().collect()).unwrap_or_default()
    };
    let _ = e.0.datos.c().execute("DELETE FROM accesos WHERE tipo='contenedor' AND contenedor=?1", [contenedor]);
    for id in ids {
        crate::intermediario::olvidar_app(e, id);
    }
}

// ---------- Icono y comprobación ----------

/// ¿El icono solo se baja de direcciones públicas (sin SSRF a la red)? Sí en un acceso personal de quien no es
/// administrador, y siempre en los de un contenedor: su icono sale de una etiqueta que pone la imagen (segunda
/// auditoría: «Fijar en el menú» lo copiaba y luego se bajaba sin restricción).
fn icono_solo_publico(dueno: Option<i64>, tipo: &str, rol: &str) -> bool {
    tipo == "contenedor" || (dueno.is_some() && rol != "administrador")
}

pub async fn icono(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Response> {
    let u = usuario_actual(&e, &h)?;
    let f = leer(&e, id).filter(|f| visible(f, u.id)).ok_or_else(|| error(StatusCode::NOT_FOUND, "Sin icono"))?;
    let solo_publicas = icono_solo_publico(f.usuario_id, &f.tipo, &u.rol);
    let url = f.icono.clone().filter(|i| !i.starts_with('/')).ok_or_else(|| error(StatusCode::NOT_FOUND, "Sin icono"))?;
    crate::docker::servir_icono(&e, &url, solo_publicas).await
}

/// Decide por las cabeceras si la página se deja mostrar dentro de otra.
fn se_deja_incrustar(cabeceras: &str) -> bool {
    for l in cabeceras.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
        if k == "x-frame-options" && (v.contains("deny") || v.contains("sameorigin")) {
            return false;
        }
        if k == "content-security-policy" {
            if let Some(fa) = v.split(';').map(str::trim).find(|d| d.starts_with("frame-ancestors")) {
                let valores: Vec<&str> = fa.split_whitespace().skip(1).collect();
                if !valores.contains(&"*") {
                    return false;
                }
            }
        }
    }
    true
}

/// Pregunta a la app si se deja abrir dentro del panel (y si responde). Solo administradores o accesos compartidos:
/// así nadie usa Crewdeck para tantear direcciones de la red.
pub async fn comprobar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let f = leer(&e, id).filter(|f| visible(f, u.id)).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese acceso no existe"))?;
    if u.rol != "administrador" && f.usuario_id.is_some() {
        return Ok(Json(json!({ "incrustable": f.incrustable, "responde": null })));
    }
    // Los contenedores se prueban en este mismo equipo.
    let url = if f.tipo == "contenedor" { f.direccion("127.0.0.1") } else { f.direccion("") };
    let mut c = tokio::process::Command::new("curl");
    c.args(["-sk", "-o", "/dev/null", "-D", "-", "--max-time", "6", "--max-redirs", "0", "--proto", "=http,https", "-A", "Crewdeck", "--url", &url])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let o = c.output().await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Falta curl"))?;
    let cab = String::from_utf8_lossy(&o.stdout).to_string();
    let responde = cab.starts_with("HTTP/");
    // Lo que se abre por el intermediario (X4) llega sin X-Frame-Options ni frame-ancestors propios: siempre cabe.
    let por_intermediario = destino_intermediario(&e, id, u.id).is_ok();
    let incrustable = responde.then(|| por_intermediario || se_deja_incrustar(&cab));
    if let Some(i) = incrustable {
        let _ = e.0.datos.c().execute("UPDATE accesos SET incrustable=?2 WHERE id=?1", params![id, i as i64]);
    }
    Ok(Json(json!({ "incrustable": incrustable, "responde": responde })))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn direcciones() {
        assert_eq!(anfitrion("http://192.168.0.10:8096/web").as_deref(), Some("192.168.0.10"));
        assert_eq!(anfitrion("https://Jellyfin.casa.org").as_deref(), Some("jellyfin.casa.org"));
        assert_eq!(anfitrion("http://[fd00::5]:80/").as_deref(), Some("fd00::5"));
        assert!(anfitrion("javascript:alert(1)").is_none());
        assert!(anfitrion("http://usuario:clave@nas.lan/").is_none());
        assert!(anfitrion("http://x y.lan").is_none());
        assert!(anfitrion("ftp://nas.lan").is_none());
        assert!(de_casa("192.168.0.34") && de_casa("nas.local") && de_casa("nas") && de_casa("fd00::5"));
        assert!(!de_casa("8.8.8.8") && !de_casa("jellyfin.casa.org"));
        assert!(icono_valido("/api/tienda/apps/1/jellyfin/icono") && icono_valido("https://x.org/i.png"));
        assert!(icono_solo_publico(None, "contenedor", "administrador"), "icono de etiqueta fijado en el menú: solo público");
        assert!(icono_solo_publico(Some(2), "url", "miembro") && !icono_solo_publico(None, "url", "administrador") && !icono_solo_publico(Some(1), "url", "administrador"));
        assert!(!icono_valido("/api/tienda/apps/1/../../etc/icono") && !icono_valido("/api/otra/cosa") && !icono_valido("data:image/png;base64,AAA"));
        assert!(ruta_valida("/web/index.html") && !ruta_valida("web") && !ruta_valida("/a b"));
    }

    #[test]
    fn incrustar() {
        assert!(se_deja_incrustar("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n"));
        assert!(!se_deja_incrustar("HTTP/1.1 200 OK\r\nX-Frame-Options: SAMEORIGIN\r\n"));
        assert!(!se_deja_incrustar("HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'self'; frame-ancestors 'self'\r\n"));
        assert!(se_deja_incrustar("HTTP/1.1 200 OK\r\nContent-Security-Policy: frame-ancestors *\r\n"));
        assert!(se_deja_incrustar("HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'self'\r\n"));
    }
}
