//! Encargo 69 (PLAN-FASE7 §69; DISENO §461): DLNA opcional, para que televisores y bocinas de la casa vean las
//! carpetas elegidas (películas, música, fotos) sin instalar nada.
//!
//! - ReadyMedia (MiniDLNA) en un contenedor propio (`crewdeck-dlna`, imagen construida aquí desde Debian, sin
//!   imágenes de terceros). Red del equipo (`--network host`): el anuncio SSDP es multicast y no cruza la red de
//!   Docker. Por eso mismo sus puertos sí pasan por el cortafuegos (ufw), a diferencia de los publicados con `-p`.
//! - Solo lectura: las carpetas de Crewdeck elegidas entran con `readonly`, la raíz del contenedor es de solo lectura
//!   y corre sin privilegios (uid 1600, sin capacidades), con los grupos de las carpetas para poder leerlas.
//! - La configuración la escribe el núcleo con valores validados (nombre, tipo de cada carpeta, interfaz de la red de
//!   casa); nada de lo que escribe la persona llega a una orden.
//! - Cortafuegos: root abre 8200/tcp y 1900/udp solo desde las redes de casa, que calcula él mismo (como Syncthing).

use crate::api::{admin, error, Estado, R};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

pub(crate) const CONTENEDOR: &str = "crewdeck-dlna";
const IMAGEN: &str = "crewdeck-dlna:1";
const VOLUMEN: &str = "crewdeck-dlna";
pub(crate) const PUERTO: u16 = 8200;
const DOCKERFILE: &str = include_str!("../imagenes/dlna/Dockerfile");
const CONF_DENTRO: &str = "/etc/crewdeck/minidlna.conf";
const USUARIO: &str = "1600:1600";
const MAX_CARPETAS: usize = 20;
/// (letra de MiniDLNA, lo que se ve). La letra vacía: de todo.
pub(crate) const TIPOS: &[(&str, &str)] = &[("V", "Películas y videos"), ("A", "Música"), ("P", "Fotos"), ("", "De todo")];

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS dlna (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            nombre TEXT NOT NULL,
            activo INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE IF NOT EXISTS dlna_carpetas (
            carpeta INTEGER PRIMARY KEY REFERENCES carpetas(id) ON DELETE CASCADE,
            tipo TEXT NOT NULL DEFAULT '' CHECK (tipo IN ('V','A','P',''))
         );",
    )
}

// ---------- Validación y órdenes (fijas) ----------

/// El nombre con el que se ve en la tele: 1 a 40 letras, números, espacio y . - _ ( ) '.
pub(crate) fn nombre_valido(n: &str) -> bool {
    let n = n.trim();
    !n.is_empty() && n.chars().count() <= 40 && n.chars().all(|c| c.is_alphanumeric() || " .-_()'".contains(c))
}

fn interfaz_valida(n: &str) -> bool {
    (1..=15).contains(&n.len()) && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// La interfaz de la red de casa (la de la ruta por defecto), de la salida de `ip -o route show default`.
pub(crate) fn interfaz_de(salida: &str) -> Option<String> {
    let l = salida.lines().next()?;
    let mut p = l.split_whitespace();
    while let Some(x) = p.next() {
        if x == "dev" {
            return p.next().filter(|i| interfaz_valida(i)).map(String::from);
        }
    }
    None
}

/// La configuración de MiniDLNA. `carpetas`: (id de la carpeta de Crewdeck, letra del tipo).
pub(crate) fn conf(nombre: &str, carpetas: &[(i64, String)], interfaz: Option<&str>) -> String {
    let mut s = String::from("# Crewdeck (encargo 69): lo escribe el núcleo; los cambios se hacen en Ajustes.\n");
    s.push_str(&format!(
        "port={PUERTO}\nfriendly_name={}\nmodel_name=Crewdeck\nserial=crewdeck\ndb_dir=/var/cache/minidlna\nlog_dir=/var/cache/minidlna\n\
         log_level=general,artwork,database,inotify,scanner,metadata,http,ssdp,tivo=warn\ninotify=yes\nnotify_interval=300\n\
         wide_links=no\nroot_container=B\nenable_tivo=no\nstrict_dlna=no\n",
        nombre.trim()
    ));
    if let Some(i) = interfaz.filter(|i| interfaz_valida(i)) {
        s.push_str(&format!("network_interface={i}\n"));
    }
    for (id, tipo) in carpetas {
        let t = if tipo.is_empty() { String::new() } else { format!("{tipo},") };
        s.push_str(&format!("media_dir={t}/medios/{id}\n"));
    }
    s
}

/// `docker run` del servidor. `carpetas`: (id, ruta ya validada al crear la carpeta: absoluta, sin comas).
pub(crate) fn args_run(conf_ruta: &str, carpetas: &[(i64, String)], grupos: &[u32], releer: bool) -> Vec<String> {
    let mut a: Vec<String> = [
        "run", "-d", "--name", CONTENEDOR, "--restart", "unless-stopped", "--network", "host",
        "--user", USUARIO, "--read-only", "--tmpfs", "/tmp:size=16m",
        "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
        "--memory", "256m", "--pids-limit", "64", "--label", "crewdeck.dlna=1",
    ]
    .iter()
    .map(|x| x.to_string())
    .collect();
    a.push("-v".into());
    a.push(format!("{VOLUMEN}:/var/cache/minidlna"));
    a.push("--mount".into());
    a.push(format!("type=bind,src={conf_ruta},dst={CONF_DENTRO},readonly"));
    for (id, ruta) in carpetas {
        a.push("--mount".into());
        a.push(format!("type=bind,src={ruta},dst=/medios/{id},readonly"));
    }
    for g in grupos {
        a.push("--group-add".into());
        a.push(g.to_string());
    }
    a.push(IMAGEN.into());
    if releer {
        // -R: vuelve a leer todo desde cero (las carpetas cambian solas con inotify; esto es por si algo se perdió).
        a.push("-R".into());
    }
    a
}

/// Cuántos archivos de cada clase dice la página de estado de MiniDLNA («Audio files», «Video files», «Image files»).
pub(crate) fn contar(html: &str) -> Value {
    let n = |que: &str| -> Option<u64> {
        let i = html.find(que)? + que.len();
        let resto = &html[i..];
        let d: String = resto.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
        // Solo si el número viene en la celda siguiente (no más lejos).
        let hasta = resto.find(|c: char| c.is_ascii_digit())?;
        (hasta < 40).then(|| d.parse().ok()).flatten()
    };
    json!({ "videos": n("Video files"), "musica": n("Audio files"), "fotos": n("Image files") })
}

// ---------- Estado ----------

#[derive(Default, Clone)]
struct Trabajo {
    fase: Option<String>,
    error: Option<String>,
    aviso: Option<String>,
}

fn trabajo() -> &'static Mutex<Trabajo> {
    static T: std::sync::OnceLock<Mutex<Trabajo>> = std::sync::OnceLock::new();
    T.get_or_init(Default::default)
}

fn poner(f: impl FnOnce(&mut Trabajo)) {
    f(&mut trabajo().lock().unwrap_or_else(|x| x.into_inner()));
}

async fn docker(args: &[String], segundos: u64) -> Result<String, String> {
    let (codigo, salida) = crate::complementos::docker_local(args, segundos).await;
    if codigo == 0 {
        Ok(salida)
    } else {
        Err(salida.trim().lines().last().unwrap_or("docker falló").to_string())
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

struct Guardado {
    nombre: String,
    activo: bool,
    /// (id, nombre, ruta, tipo)
    carpetas: Vec<(i64, String, String, String)>,
}

fn guardado(e: &Estado) -> Guardado {
    let c = e.0.datos.c();
    let (nombre, activo) = c
        .query_row("SELECT nombre, activo FROM dlna WHERE id=1", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))
        .optional()
        .ok()
        .flatten()
        .unwrap_or_else(|| (nombre_por_defecto(), false));
    let carpetas = c
        .prepare("SELECT c.id, c.nombre, c.ruta, d.tipo FROM dlna_carpetas d JOIN carpetas c ON c.id=d.carpeta ORDER BY c.nombre")
        .and_then(|mut q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|f| f.filter_map(Result::ok).collect()))
        .unwrap_or_default();
    Guardado { nombre, activo, carpetas }
}

/// «Crewdeck (<nombre del equipo>)», con solo lo que admite el nombre.
fn nombre_por_defecto() -> String {
    let eq: String = crate::sistema::nombre_equipo().chars().filter(|c| c.is_alphanumeric() || " .-_".contains(*c)).take(26).collect();
    if eq.trim().is_empty() { "Crewdeck".into() } else { format!("Crewdeck ({})", eq.trim()) }
}

async fn estado_contenedor() -> String {
    match docker(&s(&["inspect", "-f", "{{.State.Status}}", CONTENEDOR]), 20).await {
        Ok(x) if x.trim() == "running" => "funcionando".into(),
        Ok(_) => "parado".into(),
        Err(_) => "no_existe".into(),
    }
}

/// La página de estado de MiniDLNA (en este equipo). `CREWDECK_DLNA_ESTADO` (pruebas): otra dirección host:puerto.
async fn pagina_estado() -> Option<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir = std::env::var("CREWDECK_DLNA_ESTADO").unwrap_or_else(|_| format!("127.0.0.1:{PUERTO}"));
    let r = tokio::time::timeout(Duration::from_secs(3), async {
        let mut t = tokio::net::TcpStream::connect(&dir).await.ok()?;
        // Con «Host: localhost» (sin puerto) MiniDLNA 1.3 contesta 404: se manda la dirección completa.
        t.write_all(format!("GET / HTTP/1.0\r\nHost: {dir}\r\n\r\n").as_bytes()).await.ok()?;
        let mut b = Vec::new();
        t.take(256 * 1024).read_to_end(&mut b).await.ok()?;
        Some(String::from_utf8_lossy(&b).to_string())
    })
    .await;
    r.ok().flatten()
}

async fn interfaz_lan() -> Option<String> {
    let o = tokio::process::Command::new("ip").args(["-o", "route", "show", "default"]).stdin(std::process::Stdio::null()).output().await.ok()?;
    interfaz_de(&String::from_utf8_lossy(&o.stdout))
}

fn grupo_de(ruta: &str) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(ruta).ok().map(|m| m.gid()).filter(|g| *g != 0)
}

/// Construye la imagen si falta, escribe la configuración y (re)crea el contenedor; luego pide a root los puertos.
async fn aplicar(e: &Estado, releer: bool) -> Result<Option<String>, String> {
    let g = guardado(e);
    if docker(&s(&["image", "inspect", IMAGEN]), 30).await.is_err() {
        poner(|t| t.fase = Some("Preparando el servidor (la primera vez tarda unos minutos)…".into()));
        let dir = e.0.config.datos.join("imagenes").join("dlna");
        tokio::fs::create_dir_all(&dir).await.map_err(|x| x.to_string())?;
        tokio::fs::write(dir.join("Dockerfile"), DOCKERFILE).await.map_err(|x| x.to_string())?;
        docker(&["build".into(), "-t".into(), IMAGEN.into(), dir.to_string_lossy().to_string()], 1800).await.map_err(|m| format!("No se pudo preparar el servidor: {m}"))?;
    }
    poner(|t| t.fase = Some("Encendiendo…".into()));
    let mut usar = vec![];
    let mut faltan = vec![];
    for (id, nombre, ruta, tipo) in &g.carpetas {
        if std::path::Path::new(ruta).is_dir() && !ruta.contains(',') {
            usar.push((*id, ruta.clone(), tipo.clone()));
        } else {
            faltan.push(nombre.clone());
        }
    }
    if usar.is_empty() {
        return Err("Ninguna de las carpetas elegidas existe ahora en el servidor".into());
    }
    let dir = e.0.config.datos.join("dlna");
    tokio::fs::create_dir_all(&dir).await.map_err(|x| x.to_string())?;
    let ruta_conf = dir.join("minidlna.conf");
    let texto = conf(&g.nombre, &usar.iter().map(|(i, _, t)| (*i, t.clone())).collect::<Vec<_>>(), interfaz_lan().await.as_deref());
    tokio::fs::write(&ruta_conf, texto).await.map_err(|x| x.to_string())?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&ruta_conf, std::fs::Permissions::from_mode(0o644));
    }
    let mut grupos: Vec<u32> = usar.iter().filter_map(|(_, r, _)| grupo_de(r)).collect();
    grupos.sort();
    grupos.dedup();
    let _ = docker(&s(&["rm", "-f", CONTENEDOR]), 60).await;
    if std::env::var("CREWDECK_DLNA_ESTADO").is_err() && std::net::TcpListener::bind(("0.0.0.0", PUERTO)).is_err() {
        return Err(format!("El puerto {PUERTO} ya lo usa otro programa de este equipo (¿otro servidor DLNA, como Jellyfin o Plex?)"));
    }
    let args = args_run(&ruta_conf.to_string_lossy(), &usar.iter().map(|(i, r, _)| (*i, r.clone())).collect::<Vec<_>>(), &grupos, releer);
    docker(&args, 120).await.map_err(|m| format!("No se pudo encender el servidor: {m}"))?;
    let mut avisos = vec![];
    if !faltan.is_empty() {
        avisos.push(format!("No se encontraron estas carpetas y quedaron fuera: {}.", faltan.join(", ")));
    }
    match crate::ayudante::pedir("cf_dlna", json!({ "abrir": true }), Duration::from_secs(60)).await {
        Ok(_) => {}
        Err(m) if m.contains("no tiene ufw") => {}
        Err(m) => avisos.push(format!("No se pudieron abrir sus puertos en el cortafuegos: {m}")),
    }
    Ok((!avisos.is_empty()).then(|| avisos.join(" ")))
}

fn en_curso() -> bool {
    trabajo().lock().unwrap_or_else(|x| x.into_inner()).fase.is_some()
}

fn lanzar(e: &Estado, releer: bool) -> R<()> {
    {
        let mut t = trabajo().lock().unwrap_or_else(|x| x.into_inner());
        if t.fase.is_some() {
            return Err(error(StatusCode::CONFLICT, "Espera a que termine el cambio anterior"));
        }
        *t = Trabajo { fase: Some("Empezando…".into()), error: None, aviso: None };
    }
    let e = e.clone();
    tokio::spawn(async move {
        let r = aplicar(&e, releer).await;
        poner(|t| {
            t.fase = None;
            match r {
                Ok(a) => t.aviso = a,
                Err(m) => t.error = Some(m),
            }
        });
    });
    Ok(())
}

async fn vista(e: &Estado) -> Value {
    let g = guardado(e);
    let t = trabajo().lock().unwrap_or_else(|x| x.into_inner()).clone();
    let estado = if t.fase.is_some() { "preparando".to_string() } else { estado_contenedor().await };
    let archivos = if estado == "funcionando" { pagina_estado().await.map(|h| contar(&h)) } else { None };
    let elegidas: Vec<Value> = g.carpetas.iter().map(|(id, n, r, t)| json!({ "id": id, "nombre": n, "ruta": r, "tipo": t })).collect();
    let todas: Vec<Value> = e.0.datos.carpetas().into_iter().map(|c| json!({ "id": c.id, "nombre": c.nombre, "ruta": c.ruta })).collect();
    json!({
        "activo": g.activo, "nombre": g.nombre, "estado": estado, "fase": t.fase, "error": t.error, "aviso": t.aviso,
        "carpetas": elegidas, "disponibles": todas, "archivos": archivos, "puerto": PUERTO,
        "tipos": TIPOS.iter().map(|(l, n)| json!({ "id": l, "nombre": n })).collect::<Vec<_>>(),
    })
}

// ---------- Rutas ----------

pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(vista(&e).await))
}

#[derive(Deserialize)]
pub struct Elegida {
    id: i64,
    #[serde(default)]
    tipo: String,
}

#[derive(Deserialize)]
pub struct Cambio {
    nombre: String,
    carpetas: Vec<Elegida>,
}

/// Encender (o cambiar) el servidor con estas carpetas.
pub async fn poner_carpetas(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if !nombre_valido(&p.nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre debe tener de 1 a 40 caracteres: letras, números, espacio y . - _ ( ) '"));
    }
    if p.carpetas.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Elige al menos una carpeta"));
    }
    if p.carpetas.len() > MAX_CARPETAS {
        return Err(error(StatusCode::BAD_REQUEST, &format!("Como mucho {MAX_CARPETAS} carpetas")));
    }
    let existen: Vec<i64> = e.0.datos.carpetas().into_iter().map(|c| c.id).collect();
    for c in &p.carpetas {
        if !existen.contains(&c.id) {
            return Err(error(StatusCode::BAD_REQUEST, "Una de las carpetas ya no existe"));
        }
        if !TIPOS.iter().any(|(l, _)| *l == c.tipo) {
            return Err(error(StatusCode::BAD_REQUEST, "Tipo de carpeta desconocido"));
        }
    }
    if en_curso() {
        return Err(error(StatusCode::CONFLICT, "Espera a que termine el cambio anterior"));
    }
    {
        let mut c = e.0.datos.c();
        let t = c.transaction().map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
        let r = (|| {
            t.execute("INSERT INTO dlna (id,nombre,activo) VALUES (1,?1,1) ON CONFLICT(id) DO UPDATE SET nombre=excluded.nombre, activo=1", [p.nombre.trim()])?;
            t.execute("DELETE FROM dlna_carpetas", [])?;
            for x in &p.carpetas {
                t.execute("INSERT OR REPLACE INTO dlna_carpetas (carpeta,tipo) VALUES (?1,?2)", params![x.id, x.tipo])?;
            }
            Ok::<_, rusqlite::Error>(())
        })();
        r.and_then(|_| t.commit()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    }
    lanzar(&e, false)?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} encendió el servidor DLNA con {} carpeta(s)", yo.usuario, p.carpetas.len()), json!({ "dlna": true }));
    Ok(Json(vista(&e).await))
}

/// Volver a leer las carpetas desde cero.
pub async fn releer(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !guardado(&e).activo {
        return Err(error(StatusCode::CONFLICT, "El servidor DLNA está apagado"));
    }
    lanzar(&e, true)?;
    Ok(Json(vista(&e).await))
}

/// Apagar y quitar el servidor (las carpetas elegidas se recuerdan para la próxima vez).
pub async fn quitar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if en_curso() {
        return Err(error(StatusCode::CONFLICT, "Espera a que termine el cambio anterior"));
    }
    apagar(&e).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} apagó el servidor DLNA", yo.usuario), json!({ "dlna": false }));
    Ok(Json(vista(&e).await))
}

async fn apagar(e: &Estado) -> Result<(), String> {
    let _ = e.0.datos.c().execute("UPDATE dlna SET activo=0 WHERE id=1", []);
    docker(&s(&["rm", "-f", CONTENEDOR]), 60).await.map_err(|m| format!("No se pudo apagar: {m}"))?;
    let _ = docker(&s(&["volume", "rm", VOLUMEN]), 60).await;
    poner(|t| *t = Trabajo::default());
    match crate::ayudante::pedir("cf_dlna", json!({ "abrir": false }), Duration::from_secs(60)).await {
        Err(m) if !m.contains("no tiene ufw") => poner(|t| t.aviso = Some(format!("No se pudieron cerrar sus puertos en el cortafuegos: {m}"))),
        _ => {}
    }
    Ok(())
}

/// Al borrar una carpeta de Crewdeck: si estaba en el DLNA, se vuelve a crear el servidor sin ella (o se apaga si no
/// queda ninguna).
pub(crate) fn carpetas_cambiaron(e: &Estado) {
    let g = guardado(e);
    if !g.activo {
        return;
    }
    let e = e.clone();
    tokio::spawn(async move {
        if g.carpetas.is_empty() {
            let _ = apagar(&e).await;
            poner(|t| t.aviso = Some("Se borró la última carpeta que compartía: el servidor DLNA se apagó.".into()));
        } else {
            let _ = lanzar(&e, false);
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn nombres() {
        for n in ["Crewdeck", "Tele de la sala (Crewdeck)", "Películas_1.0", "O'Brien"] {
            assert!(nombre_valido(n), "{n}");
        }
        for n in ["", "   ", "a\nport=1", "x=y", "<b>", &"a".repeat(41)] {
            assert!(!nombre_valido(n), "{n}");
        }
    }

    #[test]
    fn interfaz() {
        assert_eq!(interfaz_de("default via 192.168.0.1 dev enp2s0 proto dhcp src 192.168.0.107 metric 100\n").as_deref(), Some("enp2s0"));
        assert_eq!(interfaz_de("default via 10.0.0.1 dev wlp3s0.5 proto static"), Some("wlp3s0.5".into()));
        assert_eq!(interfaz_de(""), None);
        assert_eq!(interfaz_de("default via 1.1.1.1 dev ;reboot"), None);
    }

    #[test]
    fn configuracion() {
        let c = conf("Sala", &[(3, "V".into()), (7, "".into())], Some("enp2s0"));
        assert!(c.contains("friendly_name=Sala\n") && c.contains("port=8200\n") && c.contains("wide_links=no\n"));
        assert!(c.contains("media_dir=V,/medios/3\n") && c.contains("media_dir=/medios/7\n") && c.contains("network_interface=enp2s0\n"));
        assert!(!conf("Sala", &[(1, "A".into())], Some("x;y")).contains("network_interface"));
    }

    #[test]
    fn orden() {
        let a = args_run("/var/lib/crewdeck/dlna/minidlna.conf", &[(3, "/srv/pelis".into())], &[1001], true);
        let t = a.join(" ");
        for x in ["--network host", "--read-only", "--cap-drop ALL", "no-new-privileges", "--user 1600:1600", "--group-add 1001"] {
            assert!(t.contains(x), "{x}");
        }
        assert!(t.contains("type=bind,src=/srv/pelis,dst=/medios/3,readonly"));
        assert!(t.contains("dst=/etc/crewdeck/minidlna.conf,readonly"));
        assert_eq!(a[a.len() - 2], IMAGEN);
        assert_eq!(a.last().unwrap(), "-R");
        assert_eq!(args_run("/c", &[], &[], false).last().unwrap(), IMAGEN);
    }

    #[test]
    fn cuenta() {
        let h = "<h3>Media library</h3><table border=1 cellpadding=10><tr><td>Audio files</td><td>12</td></tr><tr><td>Video files</td><td>3</td></tr><tr><td>Image files</td><td>450</td></tr></table>";
        assert_eq!(contar(h), json!({ "videos": 3, "musica": 12, "fotos": 450 }));
        assert_eq!(contar("nada"), json!({ "videos": null, "musica": null, "fotos": null }));
    }
}
