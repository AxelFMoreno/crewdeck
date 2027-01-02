//! Encargo 66: «Instalar Forgejo» con un botón (decisiones del proyecto, 2026-12-21; contrato en PLAN-FASE7 §66).
//! Receta propia (imagen fijada, como la caja de pruebas del 56): un contenedor `crewdeck-forgejo` con SQLite y los
//! datos en `datos/forgejo`, sin asistente web (INSTALL_LOCK), sin registro abierto y sin SSH.
//!
//! Cuentas:
//! - `crewdeck`: cuenta de servicio administradora, con contraseña al azar que nadie ve. Su token vive en
//!   `datos/secretos/forgejo` (600), como los de los repositorios, y nunca se devuelve.
//! - La de quien pulsa el botón: usuario y contraseña escritos en el formulario. La contraseña solo viaja a la API de
//!   Forgejo (por la entrada de curl, nunca en la línea de órdenes) y no se guarda.
//! - Más cuentas con su rol desde Ajustes → Repositorios.
//!
//! Destino por defecto: con Forgejo listo, `POST /api/repos` sin dirección crea el repositorio privado en Forgejo
//! (a nombre del administrador) y lo conecta con el token de `crewdeck`, salvo que se pida «solo local».
//! Para las pruebas: `CREWDECK_FORGEJO_URL` sustituye a `http://127.0.0.1:<puerto>` (un Forgejo de mentira).

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Versión fija (la LTS de 2026): se cambia a mano tras probarla, nunca «latest» ni la etiqueta móvil.
pub(crate) const IMAGEN: &str = "codeberg.org/forgejo/forgejo:15.0.14";
pub(crate) const CONTENEDOR: &str = "crewdeck-forgejo";
const SERVICIO: &str = "crewdeck";
const AJUSTE: &str = "forgejo";
/// Permisos de los tokens de la cuenta de servicio (encargo 66b), en vez de `all`. Revisado en las rutas de Forgejo
/// 11.0.16 (`routers/api/v1/api.go`): todo `/api/v1/admin/*` pide la categoría «admin» (escritura para POST/PATCH,
/// lectura para GET) y nada más; `DELETE /api/v1/repos/{dueño}/{repo}` pide «repository» de escritura; git por HTTP
/// pide «repository» (`CheckRepoScopedToken`), de escritura para subir.
/// - El de la API (`secretos/forgejo`, no sale del núcleo): crear cuentas (`POST /admin/users`), hacerlas
///   administradoras (`PATCH /admin/users/{u}`), listarlas (`GET /admin/users`) y crear repositorios a nombre de otra
///   cuenta (`POST /admin/users/{u}/repos`) → `write:admin`; borrar el repositorio recién creado si falla la parte
///   local → `write:repository`. Crear cuentas solo existe en la API de administración: no hay forma sin `write:admin`.
/// - El de git (`secretos/forgejo-git`): es el que se copia como token de cada repositorio para clonar y subir, así
///   que solo lleva `write:repository`.
const PERMISOS_API: &str = "write:admin,write:repository";
const PERMISOS_GIT: &str = "write:repository";
const TOKEN_API: &str = "forgejo";
const TOKEN_GIT: &str = "forgejo-git";

// ---------- Estado guardado (ajuste `forgejo`, JSON) ----------

/// Hay una instalación en marcha en este proceso (también evita dos a la vez con doble clic o dos pestañas).
static EN_MARCHA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn estado(e: &Estado) -> Value {
    let mut v: Value = e.0.datos.ajuste(AJUSTE).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
    // «preparando» sin instalación en marcha: Crewdeck se reinició a medias. Se puede volver a intentar o quitar.
    if v["estado"] == "preparando" && !EN_MARCHA.load(std::sync::atomic::Ordering::SeqCst) {
        v["estado"] = json!("error");
        v["fase"] = Value::Null;
        v["error"] = json!("La instalación se interrumpió al reiniciar Crewdeck. Vuelve a intentarlo.");
    }
    v
}

fn poner(e: &Estado, cambios: Value) {
    let mut v = estado(e);
    if let (Some(o), Some(c)) = (v.as_object_mut(), cambios.as_object()) {
        for (k, x) in c {
            o.insert(k.clone(), x.clone());
        }
    }
    let _ = e.0.datos.poner_ajuste(AJUSTE, &v.to_string());
}

fn ruta_token(datos: &Path, cual: &str) -> PathBuf {
    datos.join("secretos").join(cual)
}

fn guardar_token(datos: &Path, cual: &str, token: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let dir = datos.join("secretos");
    std::fs::create_dir_all(&dir).map_err(|x| x.to_string())?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|x| x.to_string())?;
    let p = ruta_token(datos, cual);
    let tmp = p.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|x| x.to_string())?;
    f.write_all(token.as_bytes()).map_err(|x| x.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|x| x.to_string())
}

fn token(datos: &Path, cual: &str) -> Option<String> {
    std::fs::read_to_string(ruta_token(datos, cual)).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Dirección con la que el núcleo habla con Forgejo (y con la que clona y sube).
fn base(e: &Estado) -> Option<String> {
    if let Ok(u) = std::env::var("CREWDECK_FORGEJO_URL") {
        return Some(u.trim_end_matches('/').to_string());
    }
    estado(e)["puerto"].as_u64().map(|p| format!("http://127.0.0.1:{p}"))
}

// ---------- Validaciones ----------

/// Nombres de usuario que acepta Forgejo (letras, números, guion, guion bajo y punto; sin empezar por signo).
pub(crate) fn usuario_valido(u: &str) -> bool {
    (1..=40).contains(&u.len())
        && u.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && u.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && !u.ends_with(['-', '.', '_'])
        && !["crewdeck", "admin", "api", "user", "explore", "ghost"].contains(&u.to_lowercase().as_str())
}

pub(crate) fn correo_valido(c: &str) -> bool {
    let Some((a, d)) = c.split_once('@') else { return false };
    !a.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') && c.len() <= 200 && !c.chars().any(|x| x.is_whitespace() || x.is_control() || "<>\"'".contains(x))
}

/// La contraseña de Forgejo: 8 caracteres o más (lo que pide Forgejo por omisión).
fn contrasena_valida(c: &str) -> Result<(), &'static str> {
    if c.chars().count() < 8 {
        return Err("La contraseña de Forgejo debe tener al menos 8 caracteres");
    }
    if c.len() > 200 || c.chars().any(char::is_control) {
        return Err("Esa contraseña no se puede usar");
    }
    Ok(())
}

/// Las variables del contenedor: app.ini por entorno, sin asistente ni registro, SSH apagado, SQLite.
pub(crate) fn entorno(uid: u32, gid: u32, puerto: u16, host: &str) -> Vec<String> {
    [
        format!("USER_UID={uid}"),
        format!("USER_GID={gid}"),
        "FORGEJO__database__DB_TYPE=sqlite3".into(),
        "FORGEJO__security__INSTALL_LOCK=true".into(),
        "FORGEJO__service__DISABLE_REGISTRATION=true".into(),
        "FORGEJO__service__REQUIRE_SIGNIN_VIEW=true".into(),
        "FORGEJO__server__DISABLE_SSH=true".into(),
        "FORGEJO__server__HTTP_PORT=3000".into(),
        format!("FORGEJO__server__ROOT_URL=http://{host}:{puerto}/"),
        "FORGEJO__repository__DEFAULT_PRIVATE=private".into(),
        "FORGEJO__repository__ENABLE_PUSH_CREATE_USER=false".into(),
        "FORGEJO__mailer__ENABLED=false".into(),
    ]
    .to_vec()
}

/// Las órdenes de instalación: (qué se ve, argumentos de docker, segundos como máximo).
pub(crate) fn pasos(datos: &Path, uid: u32, gid: u32, puerto: u16, host: &str) -> Vec<(&'static str, Vec<String>, u64)> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut run = s(&["run", "-d", "--name", CONTENEDOR, "--restart", "unless-stopped", "--memory", "1g", "--pids-limit", "512", "--security-opt", "no-new-privileges"]);
    run.extend(["-p".into(), format!("{puerto}:3000")]);
    run.extend(["-v".into(), format!("{}:/data", datos.join("forgejo").display())]);
    for v in entorno(uid, gid, puerto, host) {
        run.extend(["-e".into(), v]);
    }
    run.push(IMAGEN.into());
    vec![("Bajando la imagen de Forgejo (unos 100 MB)…", s(&["pull", IMAGEN]), 1800), ("Preparando el contenedor…", s(&["rm", "-f", CONTENEDOR]), 60), ("Arrancando Forgejo…", run, 120)]
}

/// Crear la cuenta de servicio (contraseña al azar que nadie ve; no viaja en la línea de órdenes porque es `--random-password`).
fn orden_servicio() -> Vec<String> {
    ["exec", "-u", "git", CONTENEDOR, "forgejo", "admin", "user", "create", "--username", SERVICIO, "--email", "crewdeck@crewdeck.local", "--random-password", "--admin", "--must-change-password=false"].iter().map(|x| x.to_string()).collect()
}

/// Un token de la cuenta de servicio con esos permisos (ver `PERMISOS_API` y `PERMISOS_GIT`).
fn orden_token(cual: &str, permisos: &str) -> Vec<String> {
    let nombre = format!("crewdeck-{cual}-{}", crate::datos::ahora());
    ["exec", "-u", "git", CONTENEDOR, "forgejo", "admin", "user", "generate-access-token", "--username", SERVICIO, "--token-name", &nombre, "--scopes", permisos, "--raw"].iter().map(|x| x.to_string()).collect()
}

/// El token es la última línea con 40 caracteres hexadecimales.
pub(crate) fn leer_token(salida: &str) -> Option<String> {
    salida.lines().rev().map(str::trim).find(|l| l.len() == 40 && l.chars().all(|c| c.is_ascii_hexdigit())).map(String::from)
}

// ---------- Docker y la API de Forgejo ----------

async fn docker(args: &[String], segundos: u64) -> (i32, String) {
    let mut c = tokio::process::Command::new("docker");
    c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let Ok(h) = c.spawn() else { return (-1, "Docker no está instalado en este servidor".into()) };
    match tokio::time::timeout(Duration::from_secs(segundos), h.wait_with_output()).await {
        Err(_) => (-1, format!("Tardó más de {segundos} s y se cortó")),
        Ok(Err(x)) => (-1, x.to_string()),
        Ok(Ok(o)) => (o.status.code().unwrap_or(-1), format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))),
    }
}

fn motivo(salida: &str) -> String {
    salida.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("sin detalle").chars().take(300).collect()
}

fn citar(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r"))
}

/// Una petición a la API de Forgejo con curl: el token y el cuerpo (con contraseñas) van por la entrada, nunca en la línea de órdenes.
/// Devuelve (código HTTP, cuerpo).
async fn api_forgejo(base: &str, metodo: &str, ruta: &str, token: Option<&str>, cuerpo: Option<&Value>) -> Result<(u16, Value), String> {
    use tokio::io::AsyncWriteExt;
    let mut conf = format!("url = {}\nrequest = {metodo}\nsilent\nmax-time = 20\nheader = \"Content-Type: application/json\"\nwrite-out = \"\\n%{{http_code}}\"\n", citar(&format!("{base}{ruta}")));
    if let Some(t) = token {
        conf.push_str(&format!("header = {}\n", citar(&format!("Authorization: token {t}"))));
    }
    if let Some(c) = cuerpo {
        conf.push_str(&format!("data-binary = {}\n", citar(&c.to_string())));
    }
    let mut h = tokio::process::Command::new("curl")
        .args(["-K", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "falta curl".to_string())?;
    if let Some(mut si) = h.stdin.take() {
        si.write_all(conf.as_bytes()).await.map_err(|x| x.to_string())?;
    }
    let o = h.wait_with_output().await.map_err(|x| x.to_string())?;
    let t = String::from_utf8_lossy(&o.stdout);
    let (cuerpo, codigo) = t.rsplit_once('\n').unwrap_or(("", t.as_ref()));
    let codigo: u16 = codigo.trim().parse().unwrap_or(0);
    if codigo == 0 {
        return Err("Forgejo no responde".into());
    }
    Ok((codigo, serde_json::from_str(cuerpo).unwrap_or(Value::Null)))
}

/// El mensaje de error de Forgejo, para la persona.
fn msg(v: &Value) -> String {
    v["message"].as_str().unwrap_or("sin detalle").chars().take(200).collect()
}

async fn hacer_admin(base: &str, tok: &str, usuario: &str) -> Result<(), (StatusCode, String)> {
    let (c, r) = api_forgejo(base, "PATCH", &format!("/api/v1/admin/users/{usuario}"), Some(tok), Some(&json!({ "admin": true, "login_name": usuario, "source_id": 0 }))).await.map_err(|m| (StatusCode::BAD_GATEWAY, m))?;
    if c != 200 {
        return Err((StatusCode::BAD_GATEWAY, format!("La cuenta se creó, pero no se pudo hacer administradora: {}", msg(&r))));
    }
    Ok(())
}

async fn crear_cuenta(base: &str, tok: &str, usuario: &str, contrasena: &str, correo: &str, es_admin: bool) -> Result<(), (StatusCode, String)> {
    let cuerpo = json!({ "username": usuario, "login_name": usuario, "email": correo, "password": contrasena, "must_change_password": false, "send_notify": false, "source_id": 0 });
    let (c, r) = api_forgejo(base, "POST", "/api/v1/admin/users", Some(tok), Some(&cuerpo)).await.map_err(|m| (StatusCode::BAD_GATEWAY, m))?;
    match c {
        201 => {}
        422 if msg(&r).contains("already exists") => return Err((StatusCode::CONFLICT, format!("Ya hay una cuenta «{usuario}» o con ese correo en Forgejo"))),
        422 | 400 => return Err((StatusCode::BAD_REQUEST, format!("Forgejo no aceptó la cuenta: {}", msg(&r)))),
        c => return Err((StatusCode::BAD_GATEWAY, format!("Forgejo respondió {c}: {}", msg(&r)))),
    }
    if es_admin {
        hacer_admin(base, tok, usuario).await?;
    }
    Ok(())
}

// ---------- Instalar (en segundo plano) ----------

fn puerto_libre(desde: u16) -> Option<u16> {
    (desde..desde.saturating_add(20)).find(|p| std::net::TcpListener::bind(("0.0.0.0", *p)).is_ok())
}

struct Cuenta {
    usuario: String,
    correo: String,
    contrasena: String,
}

async fn instalar_trabajo(e: Estado, quien: i64, cuenta: Cuenta, puerto: u16, host: String) {
    let datos = e.0.config.datos.clone();
    let falla = |e: &Estado, m: String| {
        poner(e, json!({ "estado": "error", "fase": null, "error": m }));
        crate::bitacora::anotar(e, "sistema", &format!("No se pudo instalar Forgejo: {m}"), json!({ "ruta": "repos" }));
    };
    let _ = std::fs::create_dir_all(datos.join("forgejo"));
    let (uid, gid) = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&datos).map(|m| (m.uid(), m.gid())).unwrap_or((1000, 1000))
    };
    for (fase, args, seg) in pasos(&datos, uid, gid, puerto, &host) {
        poner(&e, json!({ "fase": fase }));
        let (c, salida) = docker(&args, seg).await;
        if c != 0 && args[0] != "rm" {
            return falla(&e, motivo(&salida));
        }
    }
    poner(&e, json!({ "fase": "Esperando a que Forgejo arranque…" }));
    let Some(b) = base(&e) else { return falla(&e, "sin dirección".into()) };
    let mut listo = false;
    for _ in 0..90 {
        // /api/healthz no pide sesión (desde Forgejo 15, /api/v1/version sí, con REQUIRE_SIGNIN_VIEW).
        if matches!(api_forgejo(&b, "GET", "/api/healthz", None, None).await, Ok((200, _))) {
            listo = true;
            break;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    if !listo {
        return falla(&e, "Forgejo no arrancó en 3 minutos (mira su registro en Docker)".into());
    }
    poner(&e, json!({ "fase": "Creando las cuentas…" }));
    // La cuenta de servicio puede existir de una instalación anterior con los mismos datos: entonces solo se pide otro token.
    let (c, salida) = docker(&orden_servicio(), 60).await;
    if c != 0 && !salida.contains("already exists") {
        return falla(&e, motivo(&salida));
    }
    let mut tok = String::new();
    for (cual, permisos) in [(TOKEN_GIT, PERMISOS_GIT), (TOKEN_API, PERMISOS_API)] {
        let (_, salida) = docker(&orden_token(cual, permisos), 60).await;
        let Some(t) = leer_token(&salida) else { return falla(&e, format!("No se pudo sacar el token de la cuenta de servicio: {}", motivo(&salida))) };
        if let Err(m) = guardar_token(&datos, cual, &t) {
            return falla(&e, m);
        }
        tok = t;
    }
    match crear_cuenta(&b, &tok, &cuenta.usuario, &cuenta.contrasena, &cuenta.correo, true).await {
        Ok(()) => {}
        // Reinstalar o reintentar: la cuenta ya estaba (quizá sin llegar a administradora en el intento anterior).
        Err((StatusCode::CONFLICT, _)) => {
            if let Err((_, m)) = hacer_admin(&b, &tok, &cuenta.usuario).await {
                return falla(&e, m);
            }
        }
        Err((_, m)) => return falla(&e, m),
    }
    drop(cuenta.contrasena);
    if let Some(u) = e.0.datos.usuario(quien) {
        let _ = crate::accesos::crear_contenedor(&e, &u, "Forgejo", CONTENEDOR, puerto as i64, true);
    }
    poner(&e, json!({ "estado": "lista", "fase": null, "error": null, "destino": true, "admin": cuenta.usuario }));
    crate::bitacora::anotar(&e, "sistema", &format!("Forgejo listo en el puerto {puerto}, con la cuenta «{}»; los repositorios nuevos se crean ahí", cuenta.usuario), json!({ "ruta": "repos" }));
}

// ---------- API (administradores) ----------

/// GET /api/forgejo
pub async fn ver(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    let s = estado(&e);
    let lista = s["estado"] == "lista";
    let mut version = Value::Null;
    if lista {
        if let Some(b) = base(&e) {
            if let Ok((200, v)) = api_forgejo(&b, "GET", "/api/v1/version", token(&e.0.config.datos, TOKEN_API).as_deref(), None).await {
                version = v["version"].clone();
            }
        }
    }
    let host = crate::accesos::host_de(&h);
    Ok(Json(json!({
        "estado": s["estado"].as_str().unwrap_or("no"),
        "fase": s["fase"], "error": s["error"],
        "funcionando": !version.is_null(), "version": version,
        "puerto": s["puerto"], "url": s["puerto"].as_u64().map(|p| format!("http://{host}:{p}/")),
        "admin": s["admin"], "destino": lista && s["destino"] == true,
        "usuario_sugerido": u.usuario.to_lowercase(), "imagen": IMAGEN,
    })))
}

#[derive(Deserialize)]
pub struct Instalar {
    usuario: String,
    contrasena: String,
    #[serde(default)]
    correo: Option<String>,
    #[serde(default)]
    puerto: Option<u16>,
    #[serde(default)]
    mi_contrasena: String,
}

/// POST /api/forgejo/instalar → 202 y se sigue con GET /api/forgejo.
pub async fn instalar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Instalar>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let usuario = p.usuario.trim().to_string();
    if !usuario_valido(&usuario) {
        return Err(error(StatusCode::BAD_REQUEST, "El usuario de Forgejo lleva de 1 a 40 letras sin acentos, números, guion, guion bajo o punto (y no puede ser «crewdeck» ni «admin»)"));
    }
    contrasena_valida(&p.contrasena).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
    let correo = p.correo.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(String::from).unwrap_or_else(|| format!("{usuario}@crewdeck.local"));
    if !correo_valido(&correo) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese correo no parece válido"));
    }
    let s = estado(&e);
    if s["estado"] == "preparando" {
        return Err(error(StatusCode::CONFLICT, "Forgejo ya se está instalando"));
    }
    if s["estado"] == "lista" {
        return Err(error(StatusCode::CONFLICT, "Forgejo ya está instalado"));
    }
    let puerto = match p.puerto {
        Some(x) if x >= 1024 && x != e.0.config.puerto => x,
        Some(_) => return Err(error(StatusCode::BAD_REQUEST, "Elige un puerto a partir del 1024, distinto del de Crewdeck")),
        None => puerto_libre(3000).ok_or_else(|| error(StatusCode::CONFLICT, "No hay un puerto libre entre el 3000 y el 3019: elige otro"))?,
    };
    if std::env::var("CREWDECK_FORGEJO_URL").is_err() && std::net::TcpListener::bind(("0.0.0.0", puerto)).is_err() {
        return Err(error(StatusCode::CONFLICT, &format!("El puerto {puerto} ya está en uso: elige otro")));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    if EN_MARCHA.compare_exchange(false, true, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst).is_err() {
        return Err(error(StatusCode::CONFLICT, "Forgejo ya se está instalando"));
    }
    poner(&e, json!({ "estado": "preparando", "fase": "Empezando…", "error": null, "puerto": puerto, "destino": false }));
    crate::bitacora::anotar(&e, "sistema", &format!("{} mandó instalar Forgejo", yo.usuario), json!({ "ruta": "repos" }));
    let host = crate::accesos::host_de(&h);
    let e2 = e.clone();
    tokio::spawn(async move {
        instalar_trabajo(e2, yo.id, Cuenta { usuario, correo, contrasena: p.contrasena }, puerto, host).await;
        EN_MARCHA.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    Ok((StatusCode::ACCEPTED, Json(json!({ "estado": "preparando", "puerto": puerto }))))
}

#[derive(Deserialize)]
pub struct Destino {
    activo: bool,
}

/// PUT /api/forgejo/destino {activo}
pub async fn destino(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Destino>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if estado(&e)["estado"] != "lista" {
        return Err(error(StatusCode::CONFLICT, "Forgejo no está instalado"));
    }
    poner(&e, json!({ "destino": p.activo }));
    crate::bitacora::anotar(&e, "sistema", &format!("{} {} que los repositorios nuevos se creen en Forgejo", yo.usuario, if p.activo { "pidió" } else { "dejó de pedir" }), json!({ "ruta": "repos" }));
    Ok(Json(json!({ "destino": p.activo })))
}

fn listo(e: &Estado) -> R<(String, String)> {
    if estado(e)["estado"] != "lista" {
        return Err(error(StatusCode::CONFLICT, "Forgejo no está instalado"));
    }
    let b = base(e).ok_or_else(|| error(StatusCode::CONFLICT, "Forgejo no está instalado"))?;
    let t = token(&e.0.config.datos, TOKEN_API).ok_or_else(|| error(StatusCode::CONFLICT, "Falta el token de Crewdeck en Forgejo: reinstálalo"))?;
    Ok((b, t))
}

/// GET /api/forgejo/cuentas
pub async fn cuentas(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (b, t) = listo(&e)?;
    let (c, r) = api_forgejo(&b, "GET", "/api/v1/admin/users?limit=50", Some(&t), None).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    if c != 200 {
        return Err(error(StatusCode::BAD_GATEWAY, &format!("Forgejo respondió {c}: {}", msg(&r))));
    }
    let v: Vec<Value> = r
        .as_array()
        .map(|a| a.iter().filter(|u| u["login"] != SERVICIO).map(|u| json!({ "usuario": u["login"], "correo": u["email"], "rol": if u["is_admin"] == true { "administrador" } else { "usuario" } })).collect())
        .unwrap_or_default();
    Ok(Json(json!({ "cuentas": v })))
}

#[derive(Deserialize)]
pub struct NuevaCuenta {
    usuario: String,
    contrasena: String,
    #[serde(default)]
    correo: Option<String>,
    rol: String,
    #[serde(default)]
    mi_contrasena: String,
}

/// POST /api/forgejo/cuentas → 201
pub async fn crear(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<NuevaCuenta>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let usuario = p.usuario.trim().to_string();
    if !usuario_valido(&usuario) {
        return Err(error(StatusCode::BAD_REQUEST, "El usuario de Forgejo lleva de 1 a 40 letras sin acentos, números, guion, guion bajo o punto (y no puede ser «crewdeck» ni «admin»)"));
    }
    contrasena_valida(&p.contrasena).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
    let es_admin = match p.rol.as_str() {
        "administrador" => true,
        "usuario" => false,
        _ => return Err(error(StatusCode::BAD_REQUEST, "El rol es administrador o usuario")),
    };
    let correo = p.correo.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(String::from).unwrap_or_else(|| format!("{usuario}@crewdeck.local"));
    if !correo_valido(&correo) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese correo no parece válido"));
    }
    let (b, t) = listo(&e)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    crear_cuenta(&b, &t, &usuario, &p.contrasena, &correo, es_admin).await.map_err(|(c, m)| error(c, &m))?;
    crate::bitacora::anotar(&e, "sistema", &format!("{} creó la cuenta «{usuario}» ({}) en Forgejo", yo.usuario, p.rol), json!({ "ruta": "repos" }));
    Ok((StatusCode::CREATED, Json(json!({ "usuario": usuario, "correo": correo, "rol": p.rol }))))
}

#[derive(Deserialize)]
pub struct Quitar {
    #[serde(default)]
    borrar_datos: bool,
    #[serde(default)]
    mi_contrasena: String,
}

/// POST /api/forgejo/quitar: quita el contenedor; los datos se quedan salvo que se pida borrarlos.
pub async fn quitar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Quitar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let s = estado(&e);
    if s["estado"] == "preparando" {
        return Err(error(StatusCode::CONFLICT, "Espera a que termine de instalarse"));
    }
    if s.get("estado").is_none() {
        return Err(error(StatusCode::NOT_FOUND, "Forgejo no está instalado"));
    }
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let (c, salida) = docker(&["rm".into(), "-f".into(), CONTENEDOR.into()], 60).await;
    if c != 0 && !salida.contains("No such container") && s["estado"] == "lista" {
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo quitar: {}", motivo(&salida))));
    }
    let datos = &e.0.config.datos;
    let _ = std::fs::remove_file(ruta_token(datos, TOKEN_API));
    let _ = std::fs::remove_file(ruta_token(datos, TOKEN_GIT));
    let mut borrados = false;
    if p.borrar_datos {
        let dir = datos.join("forgejo");
        // Dentro hay carpetas de root (las llaves SSH que crea el contenedor): las borra un contenedor desechable con la
        // misma imagen, montando solo esa carpeta; lo que quede (del usuario crewdeck) lo borra el núcleo.
        if dir.exists() {
            let _ = docker(&["run".into(), "--rm".into(), "--network".into(), "none".into(), "-v".into(), format!("{}:/data", dir.display()), "--entrypoint".into(), "sh".into(), IMAGEN.into(), "-c".into(), "rm -rf /data/* /data/.[!.]* 2>/dev/null; true".into()], 120).await;
            let _ = std::fs::remove_dir_all(&dir);
        }
        borrados = !dir.exists();
    }
    let _ = e.0.datos.c().execute("DELETE FROM ajustes WHERE clave=?1", [AJUSTE]);
    crate::accesos::quitar_de_contenedor(&e, CONTENEDOR);
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó Forgejo{}", yo.usuario, if borrados { " y borró sus datos" } else if p.borrar_datos { " (sus datos no se pudieron borrar del todo)" } else { " (sus datos se quedan)" }), json!({ "ruta": "repos" }));
    Ok(Json(json!({ "quitado": true, "datos_borrados": borrados })))
}

// ---------- Destino de los repositorios nuevos ----------

/// Un repositorio recién creado en Forgejo para `POST /api/repos`.
pub(crate) struct RepoRemoto {
    /// Dirección para clonar y subir.
    pub url: String,
    pub usuario: String,
    /// El token de git (solo `write:repository`).
    pub token: String,
    duenio: String,
    nombre: String,
}

/// Si Forgejo es el destino: crea el repositorio privado a nombre del administrador de Forgejo. `None` si no hay destino.
pub(crate) async fn crear_repo_remoto(e: &Estado, nombre: &str) -> Result<Option<RepoRemoto>, String> {
    let s = estado(e);
    if s["estado"] != "lista" || s["destino"] != true {
        return Ok(None);
    }
    let (b, t) = listo(e).map_err(|x| x.1)?;
    let duenio = s["admin"].as_str().unwrap_or(SERVICIO).to_string();
    let cuerpo = json!({ "name": nombre, "private": true, "auto_init": false, "description": "Creado desde Crewdeck" });
    let (c, r) = api_forgejo(&b, "POST", &format!("/api/v1/admin/users/{duenio}/repos"), Some(&t), Some(&cuerpo)).await?;
    match c {
        201 => {}
        409 => return Err(format!("En Forgejo ya hay un repositorio «{duenio}/{nombre}»")),
        c => return Err(format!("Forgejo respondió {c}: {}", msg(&r))),
    }
    // Instalaciones de antes del encargo 66b solo tienen un token (el de `all`): se usa ese hasta reinstalar.
    let git = token(&e.0.config.datos, TOKEN_GIT).unwrap_or(t);
    Ok(Some(RepoRemoto { url: format!("{b}/{duenio}/{nombre}.git"), usuario: SERVICIO.to_string(), token: git, duenio, nombre: nombre.to_string() }))
}

/// Para el respaldo automático a git: el repositorio privado `crewdeck-respaldo` en este Forgejo (lo crea si no
/// está; si ya está, lo reutiliza). Devuelve (dirección, usuario, token de git).
pub(crate) async fn repo_para_respaldo(e: &Estado) -> Result<(String, String, String), String> {
    let s = estado(e);
    if s["estado"] != "lista" {
        return Err("Forgejo no está instalado en este Crewdeck".into());
    }
    let (b, t) = listo(e).map_err(|x| x.1)?;
    let duenio = s["admin"].as_str().unwrap_or(SERVICIO).to_string();
    let nombre = "crewdeck-respaldo";
    let cuerpo = json!({ "name": nombre, "private": true, "auto_init": false, "description": "Respaldo automático de Crewdeck (sin contraseñas ni tokens)" });
    let (c, r) = api_forgejo(&b, "POST", &format!("/api/v1/admin/users/{duenio}/repos"), Some(&t), Some(&cuerpo)).await?;
    if c != 201 && c != 409 {
        return Err(format!("Forgejo respondió {c}: {}", msg(&r)));
    }
    let git = token(&e.0.config.datos, TOKEN_GIT).unwrap_or(t);
    Ok((format!("{b}/{duenio}/{nombre}.git"), SERVICIO.to_string(), git))
}

/// Si la parte local de `POST /api/repos` falla después de crear el repositorio en Forgejo, se borra (estaba vacío y
/// lo acabamos de crear nosotros) para que reintentar con el mismo nombre funcione. 404 también vale: ya no está.
pub(crate) async fn borrar_repo_remoto(e: &Estado, r: &RepoRemoto) -> Result<(), String> {
    let (b, t) = listo(e).map_err(|x| x.1)?;
    let (c, v) = api_forgejo(&b, "DELETE", &format!("/api/v1/repos/{}/{}", r.duenio, r.nombre), Some(&t), None).await?;
    match c {
        204 | 404 => Ok(()),
        c => Err(format!("Forgejo respondió {c}: {}", msg(&v))),
    }
}

// ---------- Repositorios que ya hay en Forgejo (2026-12-31) ----------

/// GET /api/forgejo/repos: todos los repositorios de Forgejo (la cuenta de Crewdeck es administradora y los ve todos),
/// los más recientes primero, con el id del repositorio local si ya se trabaja en él aquí.
pub async fn repos(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (b, t) = listo(&e)?;
    let mut todos: Vec<Value> = vec![];
    for pagina in 1..=20 {
        let (c, r) = api_forgejo(&b, "GET", &format!("/api/v1/repos/search?limit=50&page={pagina}&sort=updated&order=desc"), Some(&t), None).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
        if c != 200 {
            return Err(error(StatusCode::BAD_GATEWAY, &format!("Forgejo respondió {c}: {}", msg(&r))));
        }
        let datos = r["data"].as_array().cloned().unwrap_or_default();
        let n = datos.len();
        todos.extend(datos);
        if n < 50 {
            break;
        }
    }
    let locales = e.0.datos.repos();
    let v: Vec<Value> = todos
        .iter()
        .filter_map(|r| {
            let ruta = r["full_name"].as_str()?;
            let url = format!("{b}/{ruta}.git");
            let local = locales.iter().find(|x| x.url.as_deref() == Some(url.as_str())).map(|x| x.id);
            Some(json!({
                "ruta": ruta, "nombre": r["name"], "dueno": r["owner"]["login"], "privado": r["private"], "vacio": r["empty"],
                "descripcion": r["description"], "actualizado": r["updated_at"], "local": local, "sugerido": nombre_local(r["name"].as_str().unwrap_or("")),
            }))
        })
        .collect();
    Ok(Json(json!({ "repos": v })))
}

/// Nombre local para un repositorio de Forgejo: minúsculas, números, guion o guion bajo (hasta 40).
pub(crate) fn nombre_local(n: &str) -> String {
    let s: String = n.to_lowercase().chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' { c } else { '-' }).collect();
    s.trim_start_matches(['-', '_']).chars().take(40).collect()
}

/// Para «Trabajar aquí»: comprueba que `dueño/repo` existe en Forgejo y da (dirección, usuario, token de git, nombre).
pub(crate) async fn para_clonar(e: &Estado, ruta: &str) -> Result<(String, String, String, String), (StatusCode, String)> {
    let valida = |r: &str| r.split('/').count() == 2 && r.split('/').all(|x| !x.is_empty() && x.len() <= 100 && x.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) && !x.starts_with('.'));
    if !valida(ruta) {
        return Err((StatusCode::BAD_REQUEST, "Repositorio no válido (dueño/nombre)".into()));
    }
    let (b, t) = listo(e).map_err(|x| (x.0, x.1))?;
    let (c, r) = api_forgejo(&b, "GET", &format!("/api/v1/repos/{ruta}"), Some(&t), None).await.map_err(|m| (StatusCode::BAD_GATEWAY, m))?;
    if c == 404 {
        return Err((StatusCode::NOT_FOUND, format!("En Forgejo no hay ningún repositorio «{ruta}»")));
    }
    if c != 200 {
        return Err((StatusCode::BAD_GATEWAY, format!("Forgejo respondió {c}: {}", msg(&r))));
    }
    // Lo que diga Forgejo pasa por la misma regla que lo pedido (va dentro de la dirección para clonar).
    let completo = r["full_name"].as_str().filter(|x| valida(x)).unwrap_or(ruta).to_string();
    let git = token(&e.0.config.datos, TOKEN_GIT).unwrap_or(t);
    Ok((format!("{b}/{completo}.git"), SERVICIO.to_string(), git, nombre_local(r["name"].as_str().unwrap_or(""))))
}

/// «dueño/nombre» para los mensajes.
impl RepoRemoto {
    pub(crate) fn ruta(&self) -> String {
        format!("{}/{}", self.duenio, self.nombre)
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn nombres_locales() {
        assert_eq!(nombre_local("HomeCast"), "homecast");
        assert_eq!(nombre_local("home-media-server"), "home-media-server");
        assert_eq!(nombre_local("mi.repo_2"), "mi-repo_2");
        assert_eq!(nombre_local("-_raro"), "raro");
        assert_eq!(nombre_local(&"x".repeat(60)).len(), 40);
    }

    #[test]
    fn validaciones() {
        for u in ["lucas", "Lucas_2", "a.b-c", "x"] {
            assert!(usuario_valido(u), "{u}");
        }
        for u in ["", "-lucas", "lucas-", "con espacio", "ñandú", "crewdeck", "Admin", "a/b", &"x".repeat(41)] {
            assert!(!usuario_valido(u), "{u}");
        }
        assert!(correo_valido("lucas@crewdeck.local") && correo_valido("a.b@casa.mx"));
        for c in ["", "lucas", "@casa.mx", "a@casa", "a@.casa", "a b@casa.mx", "a@casa.mx\"x"] {
            assert!(!correo_valido(c), "{c}");
        }
        assert!(contrasena_valida("corta").is_err() && contrasena_valida("buena-clave").is_ok() && contrasena_valida("con\nsalto123").is_err());
    }

    #[test]
    fn ordenes_de_docker() {
        let p = pasos(Path::new("/var/lib/crewdeck"), 990, 991, 3001, "192.168.0.10");
        assert_eq!(p[0].1, vec!["pull", IMAGEN]);
        let run = &p[2].1;
        let tiene = |a: &str, b: &str| run.windows(2).any(|w| w[0] == a && w[1] == b);
        assert!(tiene("-p", "3001:3000") && tiene("-v", "/var/lib/crewdeck/forgejo:/data") && tiene("--name", CONTENEDOR));
        for v in ["USER_UID=990", "USER_GID=991", "FORGEJO__security__INSTALL_LOCK=true", "FORGEJO__service__DISABLE_REGISTRATION=true", "FORGEJO__server__DISABLE_SSH=true", "FORGEJO__server__ROOT_URL=http://192.168.0.10:3001/"] {
            assert!(tiene("-e", v), "{v}");
        }
        assert_eq!(run.last().unwrap(), IMAGEN);
        // Ninguna contraseña en la línea de órdenes.
        assert!(orden_servicio().contains(&"--random-password".to_string()) && !orden_servicio().iter().any(|a| a.starts_with("--password")));
        // Tokens con lo mínimo: nunca `all`; el de git solo `write:repository`.
        assert!(orden_token(TOKEN_API, PERMISOS_API).ends_with(&["--scopes".to_string(), "write:admin,write:repository".to_string(), "--raw".to_string()]));
        assert!(orden_token(TOKEN_GIT, PERMISOS_GIT).ends_with(&["--scopes".to_string(), "write:repository".to_string(), "--raw".to_string()]));
        assert!(orden_token(TOKEN_GIT, PERMISOS_GIT).iter().any(|a| a.starts_with("crewdeck-forgejo-git-")));
        assert!(!PERMISOS_API.contains("all") && !PERMISOS_GIT.contains("admin"));
        // Imagen fijada a una versión exacta (no a la rama `:11`, que se mueve).
        assert_eq!(IMAGEN, "codeberg.org/forgejo/forgejo:15.0.14");
    }

    #[test]
    fn token_de_la_salida() {
        let t = "a".repeat(40);
        assert_eq!(leer_token(&format!("2026/12/21 ...WARN algo\n{t}\n")), Some(t.clone()));
        assert_eq!(leer_token("Command error: user does not exist"), None);
        assert_eq!(leer_token(&"g".repeat(40)), None);
        assert_eq!(citar("a\"b\\c\nd"), "\"a\\\"b\\\\c\\nd\"");
    }
}
