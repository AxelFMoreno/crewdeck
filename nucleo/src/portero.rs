//! Portero de Docker (auditoría 2026-12): el núcleo ya no está en el grupo `docker` (que equivale a root). Habla con
//! Docker por un socket del ayudante (`SOCKET_DOCKER`, root:crewdeck 0660) que reenvía la API a `/var/run/docker.sock`
//! y revisa lo que puede dar root: crear contenedores (privileged, capacidades, dispositivos, red/pid del equipo,
//! carpetas del equipo, perfiles de seguridad…), volúmenes con montajes, `exec` privilegiado y swarm/plugins.
//!
//! Lo especial (GPU, red del equipo, carpetas fuera de la lista blanca…) solo pasa con una autorización que da el
//! ayudante (`portero_conceder`) tras comprobar él mismo el **código del portero**: un TOTP cuyo secreto solo guarda el
//! ayudante (segunda auditoría 2026-12; antes era la contraseña de inicio de sesión, que pasa por el núcleo). La
//! autorización aprueba exactamente lo que el portero acaba de rechazar para ese proyecto o contenedor (lo que se le
//! enseñó al administrador), con su huella y el id exacto de su imagen; nada más. Recrear ese contenedor con las mismas
//! opciones y la misma imagen sigue pasando; si algo cambia, hay que volver a autorizar.
//! La carpeta de datos de Crewdeck (secretos) y el socket de Docker nunca se montan, ni con autorización. La única
//! excepción es la cuenta de cada agente en la bóveda (`secretos/agentes/<n>`), y solo en su contenedor
//! (`crewdeck-agente-<n>`): ningún otro contenedor la monta, y ese no monta nada más de secretos/.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

mod vigilado;
pub(crate) use vigilado::proyecto_valido as proyecto_vigilable;

/// Socket filtrado. El núcleo lo usa con `DOCKER_HOST=unix://…` (lo pone crewdeck.service).
pub const SOCKET_DOCKER: &str = "/run/crewdeck-ayudante/docker.sock";
const DOCKER_REAL: &str = "/var/run/docker.sock";
/// Aprobaciones, carpetas registradas y la clave del portero. Solo lo escribe el ayudante (root, 0600).
const ARCHIVO: &str = "/etc/crewdeck/portero.json";
/// Marca que el núcleo busca en la salida de docker/compose para saber que el portero dijo que no.
pub const MARCA: &str = "[crewdeck-portero]";
const MAX_CABECERA: usize = 256 * 1024;
const MAX_CUERPO: usize = 4 * 1024 * 1024;
const MAX_CONEXIONES: usize = 128;
const VENTANA: Duration = Duration::from_secs(15 * 60);
/// Subcarpetas de la carpeta de datos que se pueden montar (agentes, compose, Forgejo, DLNA). El resto (secretos,
/// base de datos, git-hogar…) nunca.
const DATOS_MONTABLES: [&str; 8] = ["memoria", "decisiones", "adjuntos", "repos", "sockets", "compose", "forgejo", "dlna"];
/// Carpetas de datos del usuario que se montan sin pedir nada (discos montados desde el panel, /srv, CasaOS…).
const RAICES_LIBRES: [&str; 4] = ["/mnt", "/media", "/srv", "/DATA"];
/// Anclas de montaje (auditoría 2026-12): las carpetas que el núcleo podría cambiar por un enlace (las de su carpeta de
/// datos o las suyas en /mnt, /srv…) no se dan a Docker por su ruta, sino por una carpeta de root que es un montaje
/// «bind» de la carpeta real, hecho sin seguir enlaces. Así, aunque luego cambien la ruta por un enlace a `/`, Docker
/// (que vuelve a montar al reiniciar un contenedor que se cae o al arrancar el equipo) sigue montando la misma carpeta.
pub(crate) const ANCLAS: &str = "/var/lib/anclas-crewdeck";
/// Capacidades que Docker ya da por defecto: pedirlas con cap_add no cambia nada.
const CAPS_DEFECTO: [&str; 14] = ["CHOWN", "DAC_OVERRIDE", "FSETID", "FOWNER", "MKNOD", "NET_RAW", "SETGID", "SETUID", "SETFCAP", "SETPCAP", "NET_BIND_SERVICE", "SYS_CHROOT", "KILL", "AUDIT_WRITE"];

// =====================================================================================================================
// Cliente (núcleo, sin privilegios)
// =====================================================================================================================

/// Si la salida de docker/compose trae un «no» del portero, las líneas que lo explican (sin la marca).
pub fn rechazo(salida: &str) -> Option<Vec<String>> {
    let v: Vec<String> = salida
        .lines()
        .filter(|l| l.contains(MARCA))
        .map(|l| {
            let l = l.split_once("Crewdeck:").map(|x| x.1).unwrap_or(l);
            l.replace(MARCA, "").trim().trim_end_matches('.').to_string()
        })
        .filter(|l| !l.is_empty())
        .collect();
    let mut u = vec![];
    for x in v {
        if !u.contains(&x) {
            u.push(x);
        }
    }
    (!u.is_empty()).then_some(u)
}

/// Autoriza lo que el portero acaba de rechazar para un proyecto compose (`compose:<proyecto>`) o un contenedor
/// (`nombre:<nombre>`). El ayudante comprueba por su cuenta el código del portero (un TOTP cuyo secreto solo tiene él)
/// y la contraseña: el núcleo no puede autorizarse solo, ni con la contraseña que ve al iniciar sesión.
/// Devuelve lo que diga el ayudante: `{aprobados}` o `{falta_codigo, error}` o `{alta: {uri, qr_svg, secreto}}`.
pub async fn conceder(e: &crate::api::Estado, usuario: &str, contrasena: &str, codigo_portero: &str, clave: &str, motivo: &str) -> Result<Value, String> {
    let admins = admins_de(e);
    crate::ayudante::pedir("portero_conceder", json!({ "usuario": usuario, "contrasena": contrasena, "codigo_portero": codigo_portero, "clave": clave, "motivo": motivo, "admins": admins }), Duration::from_secs(20)).await
}

/// Si el ayudante pidió el código del portero (o su alta), el 403 para la web: `pide` (lo de la cuenta, como en
/// `exigir_reautenticacion`), `portero: true` y, la primera vez, `alta` con el QR para la app de autenticación.
pub(crate) fn falta_codigo(v: &Value, pide: &str, delicado: Option<&Value>) -> Option<crate::api::Error> {
    let mut d = json!({ "pide": pide, "portero": true });
    if let Some(x) = delicado {
        d["delicado"] = x.clone();
    }
    if v["alta"].is_object() {
        d["alta"] = v["alta"].clone();
        return Some(crate::api::Error(
            axum::http::StatusCode::FORBIDDEN,
            "El portero de Docker necesita su propio código: añádelo a tu app de autenticación con este QR y escribe el código que te dé".into(),
            Some(d),
        ));
    }
    if v["falta_codigo"] == true {
        let m = v["error"].as_str().unwrap_or("Escribe el código del portero de Docker").to_string();
        return Some(crate::api::Error(axum::http::StatusCode::FORBIDDEN, m, Some(d)));
    }
    None
}

/// Los administradores con su hash (argon2), para que el ayudante tenga la lista al día. Solo la acepta junto con
/// la contraseña de un administrador que él ya conoce (así un núcleo comprometido no puede meter la suya).
pub(crate) fn admins_de(e: &crate::api::Estado) -> Value {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT usuario, hash FROM usuarios WHERE rol='administrador'") else { return json!({}) };
    let m: serde_json::Map<String, Value> = q
        .query_map([], |r| Ok((r.get::<_, String>(0)?.to_lowercase(), r.get::<_, String>(1)?)))
        .map(|f| f.filter_map(Result::ok).map(|(u, h)| (u, json!(h))).collect())
        .unwrap_or_default();
    Value::Object(m)
}

/// Tras crear, cambiar o quitar una cuenta (o cambiar la propia contraseña): el ayudante actualiza su lista de
/// administradores si `contrasena` es la de `usuario` según su propia copia. Si no la conoce, no pasa nada.
pub async fn sincronizar_admins(e: &crate::api::Estado, usuario: &str, contrasena: &str) {
    if !crate::ayudante::disponible() {
        return;
    }
    let admins = admins_de(e);
    if let Err(m) = crate::ayudante::pedir("portero_admins", json!({ "usuario": usuario, "contrasena": contrasena, "admins": admins }), Duration::from_secs(20)).await {
        eprintln!("Portero de Docker: no se actualizó la lista de administradores: {m}");
    }
}

/// Al arrancar el núcleo: la primera vez (instalaciones de antes del portero), las carpetas ya registradas para los
/// agentes pasan a la lista del portero. Después, el ayudante no acepta más listas así.
pub async fn carpetas_iniciales(rutas: Vec<String>) {
    if !crate::ayudante::disponible() {
        return;
    }
    if let Err(m) = crate::ayudante::pedir("portero_carpetas_iniciales", json!({ "rutas": rutas }), Duration::from_secs(10)).await {
        eprintln!("Portero de Docker: {m}");
    }
}

/// Registra una carpeta para montarla en contenedores (agentes, DLNA). Fuera de las raíces libres pide la contraseña y
/// el código del portero (como `conceder`; la respuesta, igual).
pub async fn registrar_carpeta(e: &crate::api::Estado, usuario: &str, ruta: &str, contrasena: &str, codigo_portero: &str) -> Result<Value, String> {
    let admins = admins_de(e);
    crate::ayudante::pedir("portero_carpeta", json!({ "ruta": ruta, "usuario": usuario, "contrasena": contrasena, "codigo_portero": codigo_portero, "admins": admins }), Duration::from_secs(20)).await
}

/// ¿El portero deja montar esta carpeta sin pedir nada? (raíces libres o ya registrada). Sin ayudante: sí.
pub async fn carpeta_libre(ruta: &str) -> bool {
    if !crate::ayudante::disponible() {
        return true;
    }
    crate::ayudante::pedir("portero_carpeta_libre", json!({ "ruta": ruta }), Duration::from_secs(10)).await.map(|v| v == true).unwrap_or(true)
}

/// El núcleo usa el portero si el ayudante lo abrió. Se llama una vez al arrancar, antes de crear hilos.
pub fn usar_si_hay() {
    let puesto = std::env::var("DOCKER_HOST").is_ok_and(|v| !v.is_empty());
    if !puesto && Path::new(SOCKET_DOCKER).exists() {
        std::env::set_var("DOCKER_HOST", format!("unix://{SOCKET_DOCKER}"));
    }
}

// =====================================================================================================================
// Estado del ayudante (root)
// =====================================================================================================================

#[derive(Default)]
struct Estado {
    datos: Value,
    /// Servicio (`compose:p/s` o `nombre:n`) → hasta cuándo se puede entrar (exec/cp/attach) tras autorizarlo.
    ventanas: HashMap<String, Instant>,
    fallos: Vec<Instant>,
    /// Lo que el portero rechazó hace poco por pedir permisos especiales: es lo que se enseña al administrador y lo
    /// único que aprueba su autorización.
    pendientes: Vec<Pendiente>,
    /// Secreto del código del portero aún sin confirmar (alta desde la web), con su hora.
    alta: Option<(String, Instant)>,
    /// Último código del portero bueno: quién, para qué proyecto y cuándo. Durante `SEGUIR` ese administrador puede
    /// seguir con el mismo proyecto (activar su Docker vigilado y aprobar lo que pida al aplicar) solo con su
    /// contraseña: el código es de un solo uso y si no habría que esperar al siguiente a mitad de una misma acción.
    reciente: Option<(String, String, Instant)>,
}

/// Cuánto vale un código del portero para seguir con el mismo proyecto.
const SEGUIR: Duration = Duration::from_secs(120);

#[derive(Clone, Debug)]
struct Pendiente {
    /// `compose:<proyecto>` o `nombre:<contenedor>`: a lo que se ata la autorización.
    ventana: String,
    /// `compose:<proyecto>/<servicio>` o `nombre:<contenedor>`.
    clave: String,
    huella: String,
    resumen: Vec<String>,
    imagen: Value,
    graves: bool,
    volumenes: Vec<String>,
    cuando: Instant,
    /// Proyecto del contenedor (compose o Docker vigilado), para enseñarlo en su página.
    proyecto: Option<String>,
}

static ESTADO: std::sync::OnceLock<Mutex<Estado>> = std::sync::OnceLock::new();

fn estado() -> std::sync::MutexGuard<'static, Estado> {
    ESTADO
        .get_or_init(|| {
            let datos = std::fs::read(ARCHIVO).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
            Mutex::new(Estado { datos, ..Default::default() })
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn guardar(d: &Value) {
    use std::os::unix::fs::OpenOptionsExt;
    let _ = std::fs::create_dir_all("/etc/crewdeck");
    let tmp = format!("{ARCHIVO}.tmp");
    let _ = std::fs::remove_file(&tmp);
    let ok = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(&serde_json::to_vec_pretty(d).unwrap_or_default()))
        .is_ok();
    if ok {
        let _ = std::fs::rename(&tmp, ARCHIVO);
    }
}

/// Proyectos con Docker vigilado (`docker_proyectos` en portero.json).
fn vigilados_de(d: &Value) -> Vec<String> {
    d["docker_proyectos"].as_object().map(|m| m.keys().filter(|p| vigilado::proyecto_valido(p)).cloned().collect()).unwrap_or_default()
}

fn carpetas_registradas(d: &Value) -> Vec<String> {
    d["carpetas"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Comprueba la contraseña de `usuario` (un administrador) contra la copia que guarda el propio ayudante
/// (`claves`, argon2). Vale la de cualquier administrador que el ayudante conozca. Solo la primera vez que se usa el
/// portero (sin ninguna clave y sin `claves_iniciadas`) guarda la de quien autoriza: es la del administrador que ya
/// validó el núcleo. La clave única de antes (`clave`) pasa al primer administrador que la use. Todo se olvida con
/// `sudo crewdeck portero-olvidar-clave`.
fn comprobar_clave(g: &mut Estado, usuario: &str, contrasena: &str) -> Result<(), String> {
    use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
    use argon2::Argon2;
    let ahora = Instant::now();
    g.fallos.retain(|t| ahora.duration_since(*t) < Duration::from_secs(900));
    if g.fallos.len() >= 5 {
        return Err("Demasiados intentos con la clave del portero. Espera 15 minutos.".into());
    }
    if contrasena.is_empty() || contrasena.len() > 1024 {
        return Err("Falta la contraseña".into());
    }
    let usuario = usuario.trim().to_lowercase();
    if !usuario_valido(&usuario) {
        return Err("Falta el usuario".into());
    }
    if !g.datos["claves"].is_object() {
        g.datos["claves"] = json!({});
    }
    if let Some(h) = g.datos["claves"][&usuario].as_str().map(String::from) {
        if !hash_vale(&h, contrasena) {
            g.fallos.push(ahora);
            return Err("El portero de Docker no reconoce esa contraseña. Si la cambiaste fuera de Crewdeck: sudo crewdeck portero-olvidar-clave".into());
        }
        return Ok(());
    }
    let vacias = g.datos["claves"].as_object().map_or(true, |m| m.is_empty());
    if vacias {
        if let Some(h) = g.datos["clave"].as_str().map(String::from) {
            // Clave única de antes: pasa a ser la de este administrador.
            if !hash_vale(&h, contrasena) {
                g.fallos.push(ahora);
                return Err("El portero de Docker no reconoce esa contraseña: es la del administrador que autorizó el primer permiso especial. Si la cambiaste o la olvidaste: sudo crewdeck portero-olvidar-clave".into());
            }
            g.datos["claves"][&usuario] = json!(h);
            g.datos["claves_iniciadas"] = json!(true);
            if let Some(m) = g.datos.as_object_mut() {
                m.remove("clave");
            }
            let d = g.datos.clone();
            guardar(&d);
            return Ok(());
        }
        if g.datos["claves_iniciadas"] != true {
            let h = Argon2::default().hash_password(contrasena.as_bytes(), &SaltString::generate(&mut OsRng)).map_err(|_| "No se pudo guardar la clave".to_string())?.to_string();
            g.datos["claves"][&usuario] = json!(h);
            g.datos["claves_iniciadas"] = json!(true);
            let d = g.datos.clone();
            guardar(&d);
            eprintln!("Portero de Docker: clave de {usuario} guardada (primera autorización)");
            return Ok(());
        }
    }
    g.fallos.push(ahora);
    Err(format!("El portero de Docker aún no conoce la contraseña de {usuario}. La aprende cuando otro administrador que ya conoce autoriza algo delicado, crea o cambia una cuenta (o con: sudo crewdeck portero-olvidar-clave)"))
}

/// Para el modo blindado y el TPM: la contraseña de un administrador comprobada con la copia del propio ayudante (el
/// núcleo no puede colar la suya), y la lista de administradores al día con la que manda el núcleo.
pub(crate) fn verificar_admin(usuario: &str, contrasena: &str, admins: &Value) -> Result<(), String> {
    let mut g = estado();
    comprobar_clave(&mut g, usuario, contrasena).map_err(|m| m.replace("El portero de Docker", "El ayudante").replace("la clave del portero", "la contraseña"))?;
    aplicar_admins_parcial(&mut g, usuario, admins);
    Ok(())
}

/// ¿Conoce el ayudante la contraseña de algún administrador? (si no, la salida de emergencia no puede pedirla).
pub(crate) fn conoce_admins() -> bool {
    let g = estado();
    g.datos["claves"].as_object().is_some_and(|m| !m.is_empty()) || g.datos["clave"].is_string()
}

fn hash_vale(h: &str, contrasena: &str) -> bool {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    PasswordHash::new(h).map(|p| argon2::Argon2::default().verify_password(contrasena.as_bytes(), &p).is_ok()).unwrap_or(false)
}

fn usuario_valido(u: &str) -> bool {
    !u.is_empty() && u.len() <= 64 && u.chars().all(|c| c.is_alphanumeric() || "._-@".contains(c))
}

/// Solo con la contraseña de un administrador conocido (sin el código del portero): de la lista que manda el núcleo
/// se aplican las bajas y el cambio de contraseña de **ese** administrador. Las altas y los cambios de otros esperan a
/// una autorización con el código del portero (segunda auditoría 2026-12: un núcleo comprometido que ve la contraseña
/// al iniciar sesión ya no puede meter un administrador suyo).
fn aplicar_admins_parcial(g: &mut Estado, usuario: &str, admins: &Value) {
    let Some(m) = admins.as_object() else { return };
    let Some(antes) = g.datos["claves"].as_object().cloned() else { return };
    let usuario = usuario.trim().to_lowercase();
    let nueva_lista: HashMap<String, String> = m.iter().filter_map(|(u, h)| h.as_str().map(|h| (u.trim().to_lowercase(), h.to_string()))).collect();
    let mut nueva = serde_json::Map::new();
    for (u, h) in &antes {
        match nueva_lista.get(u) {
            None => {} // baja (o deja de ser administrador)
            Some(h2) if *u == usuario && argon2::password_hash::PasswordHash::new(h2).is_ok_and(|p| p.algorithm.as_str().starts_with("argon2")) => {
                nueva.insert(u.clone(), json!(h2));
            }
            Some(_) => {
                nueva.insert(u.clone(), h.clone());
            }
        }
    }
    if nueva.is_empty() || nueva == antes {
        return;
    }
    g.datos["claves"] = Value::Object(nueva);
    let d = g.datos.clone();
    guardar(&d);
}

/// Resultado del código del portero.
#[derive(Debug, PartialEq)]
enum Factor {
    Vale,
    /// Aún no hay secreto: el QR para darlo de alta (el primer código bueno lo confirma).
    Alta(Value),
    Falta(String),
}

/// Comprueba el código del portero (TOTP con secreto propio del ayudante, de un solo uso). Si aún no hay secreto
/// (instalaciones nuevas o de antes), prepara uno y lo devuelve para darlo de alta: el primer código bueno lo confirma.
/// Lo más seguro es darlo de alta por la consola (`sudo crewdeck portero-codigo`), donde el núcleo no lo ve nunca.
fn comprobar_codigo(g: &mut Estado, codigo: &str) -> Factor {
    let ahora = Instant::now();
    g.fallos.retain(|t| ahora.duration_since(*t) < Duration::from_secs(900));
    if g.fallos.len() >= 5 {
        return Factor::Falta("Demasiados intentos con el portero de Docker. Espera 15 minutos.".into());
    }
    if let Some(sec) = g.datos["codigo"]["secreto"].as_str().map(String::from) {
        if codigo.trim().is_empty() {
            return Factor::Falta("Escribe también el código del portero de Docker (en tu app de autenticación, «Crewdeck portero»)".into());
        }
        let ultimo = g.datos["codigo"]["ultimo"].as_i64().unwrap_or(0);
        return match crate::totp::verificar(&sec, codigo, ultimo) {
            Some(paso) => {
                g.datos["codigo"]["ultimo"] = json!(paso);
                let d = g.datos.clone();
                guardar(&d);
                Factor::Vale
            }
            None => {
                g.fallos.push(ahora);
                Factor::Falta("El código del portero de Docker no es válido o ya se usó: espera al siguiente".into())
            }
        };
    }
    if let Some((sec, t)) = g.alta.clone().filter(|(_, t)| ahora.duration_since(*t) < Duration::from_secs(900)) {
        let _ = t;
        if !codigo.trim().is_empty() {
            if let Some(paso) = crate::totp::verificar(&sec, codigo, 0) {
                g.datos["codigo"] = json!({ "secreto": sec, "ultimo": paso, "alta": hoy() });
                g.alta = None;
                let d = g.datos.clone();
                guardar(&d);
                eprintln!("Portero de Docker: código del portero dado de alta desde la web");
                return Factor::Vale;
            }
            g.fallos.push(ahora);
        }
        return Factor::Alta(alta_de(&sec));
    }
    let sec = crate::totp::nuevo_secreto();
    g.alta = Some((sec.clone(), ahora));
    Factor::Alta(alta_de(&sec))
}

fn alta_de(sec: &str) -> Value {
    let uri = crate::totp::uri(sec, "portero", &crate::sistema::nombre_equipo());
    json!({ "uri": uri, "qr_svg": crate::totp::qr_svg(&uri), "secreto": sec })
}

/// El código del portero y, si vale, la lista completa de administradores y la contraseña de quien autoriza. Ok(None)
/// si todo vale; Ok(Some(respuesta)) si falta el código (o su alta), para que el núcleo se lo pida a la web.
/// Proyecto al que se refiere una acción del portero: `proyecto` (Docker vigilado), `compose:<p>` o el proyecto de lo
/// pendiente para `nombre:<contenedor>`.
fn alcance_de(g: &Estado, a: &Value) -> Option<String> {
    if let Some(p) = a["proyecto"].as_str().filter(|p| vigilado::proyecto_valido(p)) {
        return Some(p.to_string());
    }
    let clave = a["clave"].as_str()?;
    if let Some(p) = clave.strip_prefix("compose:").filter(|p| vigilado::proyecto_valido(p)) {
        return Some(p.to_string());
    }
    let mut ps = g.pendientes.iter().filter(|x| x.ventana == clave).map(|x| x.proyecto.clone());
    let p = ps.next()??;
    ps.all(|x| x.as_deref() == Some(p.as_str())).then_some(p)
}

/// Si el mismo administrador usó un código bueno para el mismo proyecto hace menos de `SEGUIR`.
fn sigue_valiendo(g: &Estado, usuario: &str, alcance: Option<&str>) -> bool {
    match (&g.reciente, alcance) {
        (Some((u, p, t)), Some(al)) => u == usuario && p == al && t.elapsed() < SEGUIR,
        _ => false,
    }
}

fn autorizar_root(g: &mut Estado, a: &Value) -> Result<Option<Value>, String> {
    let usuario = a["usuario"].as_str().unwrap_or("");
    let contrasena = a["contrasena"].as_str().unwrap_or("");
    let alcance = alcance_de(g, a);
    if sigue_valiendo(g, usuario, alcance.as_deref()) {
        aplicar_admins(g, &a["admins"]);
        comprobar_clave(g, usuario, contrasena)?;
        return Ok(None);
    }
    match comprobar_codigo(g, a["codigo_portero"].as_str().unwrap_or("")) {
        Factor::Vale => {
            aplicar_admins(g, &a["admins"]);
            comprobar_clave(g, usuario, contrasena)?;
            g.reciente = alcance.map(|p| (usuario.to_string(), p, Instant::now()));
            Ok(None)
        }
        Factor::Alta(x) => {
            // El QR solo se enseña a un administrador que el ayudante ya conoce (o al primero, como siempre).
            comprobar_clave(g, usuario, contrasena)?;
            Ok(Some(json!({ "alta": x })))
        }
        Factor::Falta(m) => Ok(Some(json!({ "falta_codigo": true, "error": m }))),
    }
}

/// Con el código del portero ya comprobado: la lista de administradores pasa a ser la que manda el núcleo (alta, baja,
/// cambio de rol o de contraseña). Solo hashes argon2 válidos; nunca deja la lista vacía.
fn aplicar_admins(g: &mut Estado, admins: &Value) {
    let Some(m) = admins.as_object() else { return };
    let mut nueva = serde_json::Map::new();
    for (u, h) in m.iter().take(200) {
        let u = u.trim().to_lowercase();
        let Some(h) = h.as_str() else { continue };
        let ok = argon2::password_hash::PasswordHash::new(h).is_ok_and(|p| p.algorithm.as_str().starts_with("argon2"));
        if usuario_valido(&u) && ok {
            nueva.insert(u, json!(h));
        }
    }
    if nueva.is_empty() || g.datos["claves"].as_object() == Some(&nueva) {
        return;
    }
    let antes: Vec<String> = g.datos["claves"].as_object().map(|x| x.keys().cloned().collect()).unwrap_or_default();
    let ahora: Vec<String> = nueva.keys().cloned().collect();
    g.datos["claves"] = Value::Object(nueva);
    g.datos["claves_iniciadas"] = json!(true);
    let d = g.datos.clone();
    guardar(&d);
    eprintln!("Portero de Docker: administradores al día ({} → {})", antes.join(", "), ahora.join(", "));
}

/// Acciones `portero_*` que llegan por el socket del ayudante.
pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    let mut g = estado();
    match accion {
        "portero_conceder" => {
            let clave = a["clave"].as_str().unwrap_or("");
            let (tipo, nombre) = clave.split_once(':').unwrap_or(("", ""));
            if !matches!(tipo, "compose" | "nombre") || !nombre_valido(nombre) {
                return Err("Autorización no válida".into());
            }
            if let Some(r) = autorizar_root(&mut g, a)? {
                return Ok(r);
            }
            let aprobados = aprobar_pendientes(&mut g, clave);
            eprintln!("Portero de Docker: autorizado {clave}: {} ({})", if aprobados.is_empty() { "nada pendiente".to_string() } else { aprobados.join("; ") }, a["motivo"].as_str().unwrap_or("").chars().take(120).collect::<String>());
            Ok(json!({ "aprobados": aprobados }))
        }
        // Consola (root): da de alta (o cambia) el código del portero sin que el núcleo lo vea nunca.
        "portero_codigo_nuevo" => {
            if a["_terminal"] != true {
                return Err("El código del portero se cambia desde la consola: sudo crewdeck portero-codigo".into());
            }
            let sec = crate::totp::nuevo_secreto();
            g.datos["codigo"] = json!({ "secreto": sec, "ultimo": 0, "alta": hoy() });
            g.alta = None;
            let d = g.datos.clone();
            guardar(&d);
            eprintln!("Portero de Docker: código del portero nuevo (consola)");
            Ok(alta_de(&sec))
        }
        "portero_olvidar_clave" => {
            if a["_terminal"] != true {
                return Err("Solo desde la consola: sudo crewdeck portero-olvidar-clave".into());
            }
            olvidar(&mut g);
            Ok(json!({ "ok": true }))
        }
        "portero_carpetas_iniciales" => {
            if g.datos["carpetas_iniciadas"] == true {
                return Ok(json!({ "ya": true }));
            }
            let mut l = carpetas_registradas(&g.datos);
            for r in a["rutas"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).take(500) {
                if let Ok(c) = carpeta_registrable(r) {
                    if !l.contains(&c) {
                        l.push(c);
                    }
                }
            }
            g.datos["carpetas"] = json!(l);
            g.datos["carpetas_iniciadas"] = json!(true);
            let d = g.datos.clone();
            guardar(&d);
            eprintln!("Portero de Docker: {} carpetas registradas de antes", l.len());
            Ok(json!({ "carpetas": l.len() }))
        }
        "portero_carpeta" => {
            let c = carpeta_registrable(a["ruta"].as_str().unwrap_or(""))?;
            let ctx = Contexto::del_sistema(&g.datos);
            if ctx.libre(Path::new(&c)) {
                return Ok(json!({ "libre": true }));
            }
            if let Some(r) = autorizar_root(&mut g, a)? {
                return Ok(r);
            }
            let mut l = carpetas_registradas(&g.datos);
            if !l.contains(&c) {
                l.push(c.clone());
            }
            g.datos["carpetas"] = json!(l);
            g.datos["carpetas_iniciadas"] = json!(true);
            let d = g.datos.clone();
            guardar(&d);
            eprintln!("Portero de Docker: carpeta registrada {c}");
            Ok(json!({ "ruta": c }))
        }
        "portero_admins" => {
            // Sin contar como fallo si el ayudante no conoce a este usuario (p. ej. un miembro que cambia su contraseña).
            let u = a["usuario"].as_str().unwrap_or("").trim().to_lowercase();
            let antigua = g.datos["claves"].as_object().map_or(true, |m| m.is_empty()) && g.datos["clave"].is_string();
            if !g.datos["claves"][&u].is_string() && !antigua {
                return Ok(json!({ "conocido": false }));
            }
            comprobar_clave(&mut g, &u, a["contrasena"].as_str().unwrap_or(""))?;
            aplicar_admins_parcial(&mut g, &u, &a["admins"]);
            Ok(json!({ "conocido": true }))
        }
        "portero_carpeta_libre" => {
            let ctx = Contexto::del_sistema(&g.datos);
            Ok(json!(resolver(a["ruta"].as_str().unwrap_or("")).is_some_and(|c| ctx.libre(&c))))
        }
        "portero_estado" => Ok(json!({
            "socket": SOCKET_DOCKER,
            "con_clave": g.datos["clave"].is_string() || g.datos["claves"].as_object().is_some_and(|m| !m.is_empty()),
            "con_codigo": g.datos["codigo"]["secreto"].is_string(),
            "administradores": g.datos["claves"].as_object().map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "anclas": g.datos["anclas"].as_object().map(|m| m.len()).unwrap_or(0),
            "carpetas": carpetas_registradas(&g.datos),
            "aprobados": g.datos["aprobados"].as_array().map(|a| a.iter().map(|x| json!({ "clave": x["clave"], "resumen": x["resumen"], "fecha": x["fecha"] })).collect::<Vec<_>>()),
            "vigilados": g.datos["docker_proyectos"].clone(),
            "pendientes": g.pendientes.iter().filter(|p| p.cuando.elapsed() < VENTANA).map(|p| json!({ "clave": p.clave, "ventana": p.ventana, "resumen": p.resumen, "proyecto": p.proyecto, "hace": p.cuando.elapsed().as_secs() })).collect::<Vec<_>>(),
            "acciones": vigilado::acciones(),
        })),
        // Docker vigilado de un proyecto. Activarlo pide el código del portero; apagarlo, la contraseña.
        "portero_vigilado" => {
            let p = a["proyecto"].as_str().unwrap_or("");
            if !vigilado::proyecto_valido(p) {
                return Err("Proyecto no válido".into());
            }
            let activar = a["activar"] == true;
            if activar {
                if let Some(r) = autorizar_root(&mut g, a)? {
                    return Ok(r);
                }
            } else {
                comprobar_clave(&mut g, a["usuario"].as_str().unwrap_or(""), a["contrasena"].as_str().unwrap_or(""))?;
            }
            if !g.datos["docker_proyectos"].is_object() {
                g.datos["docker_proyectos"] = json!({});
            }
            if let Some(m) = g.datos["docker_proyectos"].as_object_mut() {
                if activar {
                    m.insert(p.to_string(), json!({ "fecha": hoy(), "por": a["usuario"].as_str().unwrap_or("").chars().take(64).collect::<String>() }));
                } else {
                    m.remove(p);
                }
            }
            let d = g.datos.clone();
            guardar(&d);
            vigilado::sincronizar(&vigilados_de(&d));
            vigilado::anotar(p, format!("Docker vigilado {} por {}", if activar { "activado" } else { "apagado" }, a["usuario"].as_str().unwrap_or("?")), false);
            Ok(json!({ "activo": activar }))
        }
        "portero_olvidar" => {
            let clave = a["clave"].as_str().unwrap_or("");
            if let Some(l) = g.datos["aprobados"].as_array_mut() {
                l.retain(|x| x["clave"] != clave);
            }
            let d = g.datos.clone();
            guardar(&d);
            Ok(json!({ "ok": true }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

/// `sudo crewdeck portero-olvidar-clave`: la próxima autorización vuelve a guardar la clave y a dar de alta el código
/// del portero. Va por el ayudante (para que olvide también lo que tiene en memoria); sin ayudante, en el archivo.
pub fn olvidar_clave_root() -> Result<(), String> {
    let mut g = estado();
    olvidar(&mut g);
    Ok(())
}

fn olvidar(g: &mut Estado) {
    if let Some(m) = g.datos.as_object_mut() {
        m.remove("clave");
        m.remove("claves");
        m.remove("claves_iniciadas");
        m.remove("codigo");
    }
    g.alta = None;
    let d = g.datos.clone();
    guardar(&d);
}

/// Aprueba lo pendiente de `ventana` (lo que el portero rechazó en los últimos 15 min y se enseñó al administrador):
/// cada servicio queda aprobado con su huella y su imagen exactas, y se puede entrar en él 15 min. Devuelve el resumen.
fn aprobar_pendientes(g: &mut Estado, ventana: &str) -> Vec<String> {
    let ahora = Instant::now();
    g.pendientes.retain(|p| ahora.duration_since(p.cuando) < VENTANA);
    let (mios, resto): (Vec<Pendiente>, Vec<Pendiente>) = std::mem::take(&mut g.pendientes).into_iter().partition(|p| p.ventana == ventana);
    g.pendientes = resto;
    if mios.is_empty() {
        return vec![];
    }
    if !g.datos["aprobados"].is_array() {
        g.datos["aprobados"] = json!([]);
    }
    g.ventanas.retain(|_, t| *t > ahora);
    let mut hechos = vec![];
    for p in mios {
        if let Some(l) = g.datos["aprobados"].as_array_mut() {
            l.retain(|x| x["clave"] != p.clave.as_str());
            l.push(json!({ "clave": p.clave, "huella": p.huella, "resumen": p.resumen, "fecha": hoy(), "imagen": p.imagen, "graves": p.graves, "volumenes": p.volumenes }));
        }
        g.ventanas.insert(p.clave.clone(), ahora + VENTANA);
        hechos.push(format!("{}: {}", p.clave, p.resumen.join(", ")));
    }
    let d = g.datos.clone();
    guardar(&d);
    hechos
}

fn carpeta_registrable(r: &str) -> Result<String, String> {
    let c = resolver(r).ok_or("Ruta no válida")?;
    if !c.is_dir() {
        return Err("Esa carpeta no existe".into());
    }
    let ctx = Contexto::del_sistema(&json!({}));
    if ctx.prohibida(&c) {
        return Err("Esa carpeta no se puede dar a los contenedores (datos de Crewdeck o Docker)".into());
    }
    if sistema(&c) {
        return Err("Esa carpeta es del sistema".into());
    }
    Ok(c.to_string_lossy().to_string())
}

/// Carpetas del sistema que no se registran como carpeta de contenedores (sí se pueden autorizar una a una).
fn sistema(c: &Path) -> bool {
    const S: [&str; 16] = ["/etc", "/proc", "/sys", "/dev", "/boot", "/run", "/var", "/root", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/snap", "/tmp", "/opt"];
    c == Path::new("/") || c == Path::new("/home") || S.iter().any(|x| c.starts_with(x)) || {
        // Dentro de /home/<usuario>, nada que empiece por punto (.ssh, .bashrc, .config…) ni la carpeta entera.
        let partes: Vec<_> = c.components().collect();
        c.starts_with("/home") && (partes.len() <= 3 || partes[3].as_os_str().to_string_lossy().starts_with('.'))
    }
}

// =====================================================================================================================
// Rutas
// =====================================================================================================================

/// Ruta real sin seguir trucos: resuelve los enlaces de la parte que existe y no admite `..` en la que falta.
pub(crate) fn resolver(r: &str) -> Option<PathBuf> {
    if !r.starts_with('/') || r.contains('\0') || r.len() > 4096 {
        return None;
    }
    let mut actual = PathBuf::from(r);
    let mut resto: Vec<std::ffi::OsString> = vec![];
    loop {
        if let Ok(mut base) = std::fs::canonicalize(&actual) {
            for n in resto.iter().rev() {
                base.push(n);
            }
            return Some(base);
        }
        // En el tramo que no existe solo valen nombres normales (nada de `..`).
        match actual.components().next_back() {
            Some(Component::Normal(n)) => {
                resto.push(n.to_os_string());
                actual.pop();
            }
            _ => return None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Contexto {
    datos: PathBuf,
    datos_montables: Vec<PathBuf>,
    prohibidas: Vec<PathBuf>,
    libres: Vec<PathBuf>,
    /// Ancla → carpeta real (para juzgar los contenedores ya anclados por su carpeta de verdad).
    anclas: HashMap<PathBuf, PathBuf>,
    /// Si el contenedor es el de un agente (`crewdeck-agente-<n>`): su cuenta en la bóveda, lo único de secretos/ que
    /// puede montar.
    cuenta: Option<PathBuf>,
    /// uid y gid de `crewdeck` (en el ayudante): para saber qué carpetas puede cambiar el núcleo. None en las pruebas.
    quien: Option<(u32, u32)>,
    /// Proyectos con Docker vigilado activado.
    vigilados: Vec<String>,
    /// Carpeta del socket del Docker vigilado de su proyecto: lo único de `/run/crewdeck-docker` que puede montar.
    socket_proyecto: Option<PathBuf>,
}

/// `crewdeck-agente-<n>` (con o sin «/» delante) → n.
pub(crate) fn agente_de_nombre(nombre: &str) -> Option<i64> {
    let n = nombre.trim_start_matches('/').strip_prefix("crewdeck-agente-")?;
    (!n.is_empty() && n.len() <= 18 && n.bytes().all(|b| b.is_ascii_digit()) && !n.starts_with('0')).then(|| n.parse().ok()).flatten()
}

impl Contexto {
    fn del_sistema(d: &Value) -> Self {
        let datos_txt = std::env::var("CREWDECK_DATOS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/var/lib/crewdeck".into());
        let mut c = Self::con(&datos_txt, &carpetas_registradas(d));
        c.quien = QUIEN.get().copied();
        c.vigilados = vigilados_de(d);
        for (h, real) in d["anclas"].as_object().into_iter().flatten() {
            if let Some(r) = real.as_str() {
                c.anclas.insert(Path::new(ANCLAS).join(h), PathBuf::from(r));
            }
        }
        c
    }

    fn con(datos_txt: &str, registradas: &[String]) -> Self {
        let datos = resolver(datos_txt).unwrap_or_else(|| PathBuf::from(datos_txt));
        let datos_montables = DATOS_MONTABLES.iter().map(|x| datos.join(x)).collect();
        let mut prohibidas: Vec<PathBuf> = vec![datos.clone()];
        // También la imagen de la bóveda (en el tipo ext4 va sin cifrar) y el estado del guardia (segunda auditoría).
        for s in [DOCKER_REAL, "/run/docker.sock", "/run/containerd", "/var/lib/docker", "/var/lib/containerd", "/run/crewdeck-ayudante", "/etc/crewdeck", "/var/lib/crewdeck-boveda", "/var/lib/crewdeck-guardia", "/run/crewdeck-guardia", "/run/crewdeck-boveda-nueva", vigilado::DIR] {
            prohibidas.push(PathBuf::from(s));
            if let Some(c) = resolver(s) {
                prohibidas.push(c);
            }
        }
        let mut libres: Vec<PathBuf> = RAICES_LIBRES.iter().filter_map(|r| resolver(r)).collect();
        libres.extend(registradas.iter().filter_map(|r| resolver(r)));
        Contexto { datos, datos_montables, prohibidas, libres, anclas: HashMap::new(), cuenta: None, quien: None, vigilados: vec![], socket_proyecto: None }
    }

    /// Para el contenedor `nombre`: si es el de un agente, puede montar su cuenta de la bóveda (y nada más de ella); si
    /// es el proxy de salida de los agentes (`crewdeck-salida`), su carpeta `salida/` (la lista y lo rechazado).
    pub(crate) fn para(mut self, nombre: Option<&str>) -> Self {
        self.cuenta = if nombre.map(|x| x.trim_start_matches('/')) == Some(crate::salida::CONTENEDOR) {
            Some(self.datos.join("salida"))
        } else {
            nombre.and_then(agente_de_nombre).map(|n| self.datos.join("secretos").join("agentes").join(n.to_string()))
        };
        self
    }

    /// Para un contenedor del proyecto `p`: si tiene el Docker vigilado activado, puede montar su socket (y nada más de
    /// `/run/crewdeck-docker`).
    pub(crate) fn del_proyecto(mut self, p: Option<&str>) -> Self {
        self.socket_proyecto = p.filter(|p| self.vigilados.iter().any(|x| x == p)).map(vigilado::dir_de);
        self
    }

    fn es_su_socket(&self, c: &Path) -> bool {
        self.socket_proyecto.as_ref().is_some_and(|s| c.starts_with(s))
    }

    /// Nunca, ni con autorización: la carpeta de datos (salvo sus subcarpetas montables), el socket de Docker, lo
    /// de containerd y el propio ayudante, y cualquier carpeta que los contenga (`/`, `/var`, `/run`…).
    fn prohibida(&self, c: &Path) -> bool {
        if self.datos_montables.iter().any(|m| c.starts_with(m)) || self.es_su_cuenta(c) || self.es_su_socket(c) {
            return false;
        }
        self.prohibidas.iter().any(|x| c.starts_with(x) || x.starts_with(c))
    }

    /// Se monta sin pedir nada: subcarpetas montables de los datos, raíces libres y carpetas registradas.
    fn libre(&self, c: &Path) -> bool {
        !self.prohibida(c) && (self.datos_montables.iter().any(|m| c.starts_with(m)) || self.es_su_cuenta(c) || self.es_su_socket(c) || self.libres.iter().any(|l| c.starts_with(l)))
    }

    fn es_su_cuenta(&self, c: &Path) -> bool {
        self.cuenta.as_ref().is_some_and(|k| c.starts_with(k))
    }
}

// =====================================================================================================================
// Revisión de cuerpos
// =====================================================================================================================

static NULO: Value = Value::Null;

/// Campo de un objeto sin distinguir mayúsculas (Docker decodifica JSON así).
fn campo<'a>(o: &'a Value, k: &str) -> &'a Value {
    o.as_object().and_then(|m| m.iter().find(|(x, _)| x.eq_ignore_ascii_case(k)).map(|(_, v)| v)).unwrap_or(&NULO)
}

fn campo_mut<'a>(o: &'a mut Value, k: &str) -> Option<&'a mut Value> {
    let m = o.as_object_mut()?;
    let real = m.keys().find(|x| x.eq_ignore_ascii_case(k))?.clone();
    m.get_mut(&real)
}

/// Claves solo ASCII y sin repetir aunque cambien mayúsculas (Go acepta «ſ» por «s» y la última que llega gana:
/// así no hay dos lecturas posibles del mismo cuerpo).
fn claves_sanas(v: &Value, prof: usize) -> bool {
    if prof > 64 {
        return false;
    }
    match v {
        Value::Object(m) => {
            let mut vistas: Vec<String> = vec![];
            for (k, x) in m {
                if !k.is_ascii() {
                    return false;
                }
                let l = k.to_ascii_lowercase();
                if vistas.contains(&l) {
                    return false;
                }
                vistas.push(l);
                if !claves_sanas(x, prof + 1) {
                    return false;
                }
            }
            true
        }
        Value::Array(a) => a.iter().all(|x| claves_sanas(x, prof + 1)),
        _ => true,
    }
}

fn texto(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

fn lista_txt(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect()).unwrap_or_default()
}

fn no_vacio(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Number(_) => true,
    }
}

pub(crate) fn nombre_valido(n: &str) -> bool {
    let n = n.strip_prefix('/').unwrap_or(n);
    (1..=255).contains(&n.len()) && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric()) && n.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Algo especial que pide un contenedor. `grave`: da root o casi (bloquea también exec/cp/attach en ese contenedor).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Especial {
    pub texto: String,
    pub grave: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Revision {
    pub especiales: Vec<Especial>,
    pub prohibidos: Vec<String>,
}

impl Revision {
    fn esp(&mut self, t: String, grave: bool) {
        if !self.especiales.iter().any(|e| e.texto == t) {
            self.especiales.push(Especial { texto: t, grave });
        }
    }
}

/// Consultas a Docker que hacen falta para juzgar (volúmenes con nombre, el contenedor de `container:<id>`).
pub(crate) trait Consultar {
    fn get(&self, ruta: &str) -> Option<Value>;
}

/// Carpeta del equipo en un montaje. Devuelve la ruta real (para reescribirla) si se puede montar.
fn juzgar_carpeta(origen: &str, solo_lectura: bool, ctx: &Contexto, r: &mut Revision) -> Option<String> {
    let Some(c) = resolver(origen) else {
        r.prohibidos.push(format!("ruta no válida: {origen}"));
        return None;
    };
    // Una ancla se juzga (y se reescribe) como la carpeta real que sujeta; al crear se vuelve a anclar.
    let c = ctx.anclas.get(&c).cloned().unwrap_or(c);
    if c.starts_with(ANCLAS) {
        r.prohibidos.push(format!("ancla desconocida: {}", c.display()));
        return None;
    }
    let txt = c.to_string_lossy().to_string();
    if txt.contains(':') || txt.contains(',') {
        r.prohibidos.push(format!("ruta con «:» o «,»: {origen}"));
        return None;
    }
    if ctx.prohibida(&c) || de_la_boveda(&c) {
        let sock = [DOCKER_REAL, "/run/docker.sock"].iter().any(|s| resolver(s).as_deref() == Some(c.as_path()));
        if sock {
            r.prohibidos.push(format!("monta el socket de Docker ({}), que da control de todo el equipo: activa el «Docker vigilado» del proyecto en Crewdeck para darle Docker solo para sus propios contenedores", c.display()));
        } else {
            r.prohibidos.push(format!("monta {} (datos de Crewdeck o Docker: nunca se permite)", c.display()));
        }
        return None;
    }
    if !ctx.libre(&c) {
        // La hora del equipo, en solo lectura, es de lo más común y no da nada.
        let hora = solo_lectura && (c == Path::new("/etc/localtime") || c == Path::new("/etc/timezone") || c.starts_with("/usr/share/zoneinfo"));
        if !hora {
            // Grave solo si es del sistema y con escritura: una carpeta de datos fuera de la lista se autoriza al crear,
            // pero no impide entrar con la terminal.
            r.esp(format!("carpeta del equipo {}{}", txt, if solo_lectura { " (solo lectura)" } else { "" }), sistema(&c) && !solo_lectura);
        }
    }
    Some(txt)
}

/// ¿Es el dispositivo de la bóveda (el mapeo `crewdeck-boveda*` o el loop de su imagen)? Nunca se da a un contenedor.
fn de_la_boveda(c: &Path) -> bool {
    let t = c.to_string_lossy();
    if t.starts_with("/dev/mapper/crewdeck-boveda") || t.starts_with("/var/lib/crewdeck-boveda") {
        return true;
    }
    let real = std::fs::canonicalize(c).unwrap_or_else(|_| c.to_path_buf());
    let Some(n) = real.strip_prefix("/dev").ok().and_then(|x| x.to_str()).map(String::from) else { return false };
    if n.starts_with("dm-") {
        return std::fs::read_to_string(format!("/sys/block/{n}/dm/name")).is_ok_and(|x| x.trim().starts_with("crewdeck-boveda"));
    }
    if n.starts_with("loop") {
        return std::fs::read_to_string(format!("/sys/block/{n}/loop/backing_file")).is_ok_and(|x| x.contains("crewdeck-boveda"));
    }
    false
}

/// Un volumen `local` que hace un bind de una carpeta: (ruta de la opción `device`, solo lectura).
fn bind_de_volumen(opts: &Value) -> Option<(String, bool)> {
    let o = opts.as_object()?;
    let op = o.get("o").and_then(|x| x.as_str()).unwrap_or("");
    let es_bind = op.split(',').any(|x| x.trim() == "bind" || x.trim() == "rbind");
    es_bind.then(|| (o.get("device").and_then(|x| x.as_str()).unwrap_or("").to_string(), op.split(',').any(|x| x.trim() == "ro")))
}

/// Opciones del driver `local` de un volumen: sin opciones, tmpfs, NFS/CIFS o un bind de una carpeta permitida.
/// Si es un bind que se puede montar, devuelve la ruta real de la carpeta (para reescribir `device` y anclarla).
fn juzgar_opciones_volumen(nombre: &str, driver: &str, opts: &Value, ctx: &Contexto, r: &mut Revision) -> Option<String> {
    if !driver.is_empty() && driver != "local" {
        r.esp(format!("volumen {nombre} con el driver {driver}"), true);
        return None;
    }
    let o = opts.as_object().filter(|o| !o.is_empty())?;
    let tipo = o.get("type").and_then(|x| x.as_str()).unwrap_or("");
    let device = o.get("device").and_then(|x| x.as_str()).unwrap_or("");
    if o.keys().any(|k| !matches!(k.as_str(), "type" | "o" | "device" | "size" | "uid" | "gid" | "mode")) {
        r.esp(format!("volumen {nombre} con opciones raras"), true);
    } else if let Some((dev, ro)) = bind_de_volumen(opts) {
        return juzgar_carpeta(&dev, ro, ctx, r);
    } else if tipo == "tmpfs" || (tipo.is_empty() && device.is_empty()) {
    } else if matches!(tipo, "nfs" | "nfs4" | "cifs" | "smb3") && !device.starts_with('/') {
    } else {
        r.esp(format!("volumen {nombre} que monta {tipo} {device}"), true);
    }
    None
}

/// Un volumen con nombre que ya existe. Si hace un bind de una carpeta que el núcleo puede cambiar por un enlace y no
/// está anclada (creado antes de la segunda auditoría o por fuera del portero), no se usa: Docker vuelve a montar su
/// `device` siguiendo enlaces cada vez que el volumen pasa de 0 a 1 contenedores.
fn juzgar_volumen_con_nombre(nombre: &str, ctx: &Contexto, q: &dyn Consultar, r: &mut Revision) {
    if !nombre_valido(nombre) {
        r.prohibidos.push(format!("nombre de volumen no válido: {nombre}"));
        return;
    }
    if let Some(v) = q.get(&format!("/volumes/{nombre}")) {
        let opts = campo(&v, "Options");
        juzgar_opciones_volumen(nombre, texto(campo(&v, "Driver")), opts, ctx, r);
        if let Some((dev, _)) = bind_de_volumen(opts) {
            if let Some(motivo) = bind_sin_anclar(&dev, ctx) {
                r.prohibidos.push(format!("el volumen {nombre} {motivo}: bórralo y vuelve a crearlo (docker volume rm {nombre})"));
            }
        }
    }
}

/// Si la carpeta de un volumen bind ya creado no es segura de volver a montar: no es un ancla, pasa por un enlace o
/// el núcleo la puede cambiar por uno.
fn bind_sin_anclar(dev: &str, ctx: &Contexto) -> Option<&'static str> {
    let p = Path::new(dev);
    if ctx.anclas.contains_key(p) {
        return None;
    }
    if p.starts_with(ANCLAS) {
        return Some("monta un ancla desconocida");
    }
    match resolver(dev) {
        Some(real) if real == p => {}
        _ => return Some("monta una carpeta que pasa por un enlace"),
    }
    if let Some((uid, gid)) = ctx.quien {
        if manipulable(p, uid, gid) {
            return Some("monta una carpeta que Crewdeck podría cambiar por un enlace y no está anclada");
        }
    }
    None
}

/// ¿El modo de red acaba en la red del equipo? (`host`, el id o el nombre de una red con driver `host`, o
/// `container:X` donde X —o el contenedor del que X a su vez toma la red— la tiene). Hasta 4 saltos.
fn red_del_equipo(modo: &str, q: &dyn Consultar, saltos: u8) -> bool {
    let m = modo.trim();
    if m.eq_ignore_ascii_case("host") {
        return true;
    }
    if saltos == 0 {
        return !m.is_empty() && !matches!(m.to_ascii_lowercase().as_str(), "default" | "bridge" | "none");
    }
    if m.is_empty() || matches!(m.to_ascii_lowercase().as_str(), "default" | "bridge" | "none") {
        return false;
    }
    if let Some(id) = m.strip_prefix("container:") {
        if !nombre_valido(id) {
            return true;
        }
        return q.get(&format!("/containers/{id}/json")).is_some_and(|c| red_del_equipo(texto(campo(campo(&c, "HostConfig"), "NetworkMode")), q, saltos - 1));
    }
    if !nombre_valido(m) {
        return true;
    }
    q.get(&format!("/networks/{m}")).is_some_and(|n| texto(campo(&n, "Driver")).eq_ignore_ascii_case("host"))
}

const CAMPOS_HOST: [&str; 22] = [
    "Binds", "Mounts", "Privileged", "CapAdd", "Devices", "DeviceRequests", "DeviceCgroupRules", "NetworkMode", "PidMode", "IpcMode", "UTSMode", "UsernsMode",
    "CgroupnsMode", "SecurityOpt", "VolumesFrom", "Runtime", "CgroupParent", "MaskedPaths", "ReadonlyPaths", "Annotations", "Sysctls", "Cgroup",
];

/// Revisa (y reescribe las rutas con su forma real) el HostConfig de un `containers/create`.
/// `existente`: el HostConfig sale de inspeccionar un contenedor (Docker rellena MaskedPaths y compañía).
pub(crate) fn revisar_host(hc: &mut Value, ctx: &Contexto, q: &dyn Consultar, existente: bool) -> Revision {
    let mut r = Revision::default();
    if !hc.is_object() {
        return r;
    }
    if campo(hc, "Privileged").as_bool() == Some(true) {
        r.esp("modo privilegiado (control total del equipo)".into(), true);
    }
    for c in lista_txt(campo(hc, "CapAdd")) {
        let n = c.trim().to_ascii_uppercase();
        let n = n.strip_prefix("CAP_").unwrap_or(&n).to_string();
        if !CAPS_DEFECTO.contains(&n.as_str()) {
            r.esp(format!("capacidad {n}"), true);
        }
    }
    for d in campo(hc, "Devices").as_array().into_iter().flatten() {
        let p = texto(campo(d, "PathOnHost")).to_string();
        if de_la_boveda(Path::new(&p)) {
            r.prohibidos.push(format!("dispositivo {p} (la bóveda de secretos: nunca se permite)"));
            continue;
        }
        let gpu = p.starts_with("/dev/dri") || p == "/dev/kfd" || p.starts_with("/dev/nvidia");
        r.esp(format!("dispositivo {p}"), !gpu);
    }
    if no_vacio(campo(hc, "DeviceRequests")) {
        let drv: Vec<String> = campo(hc, "DeviceRequests").as_array().into_iter().flatten().map(|d| texto(campo(d, "Driver")).to_string()).collect();
        r.esp(format!("GPU ({})", if drv.iter().all(|d| d.is_empty()) { "todas".into() } else { drv.join(", ") }), false);
    }
    for x in lista_txt(campo(hc, "DeviceCgroupRules")) {
        r.esp(format!("regla de dispositivos {x}"), true);
    }
    let modo = |k: &str| texto(campo(hc, k)).to_ascii_lowercase();
    let red = texto(campo(hc, "NetworkMode")).to_string();
    if red.eq_ignore_ascii_case("host") {
        r.esp("red del equipo".into(), false);
    } else if !red.starts_with("container:") && red_del_equipo(&red, q, 4) {
        // El id o el nombre de una red con driver `host` (segunda auditoría).
        r.esp(format!("red del equipo (a través de la red {red})"), false);
    }
    if modo("PidMode") == "host" {
        r.esp("procesos del equipo (pid: host)".into(), true);
    }
    if modo("IpcMode") == "host" {
        r.esp("memoria compartida del equipo (ipc: host)".into(), false);
    }
    if modo("UTSMode") == "host" {
        r.esp("nombre del equipo (uts: host)".into(), false);
    }
    if modo("UsernsMode") == "host" {
        r.esp("usuarios del equipo (userns: host)".into(), true);
    }
    if modo("CgroupnsMode") == "host" {
        r.esp("cgroups del equipo".into(), false);
    }
    // container:<id>: hereda la red o los procesos de otro; si ese los tiene del equipo, es lo mismo.
    for (k, txt) in [("NetworkMode", "red del equipo"), ("PidMode", "procesos del equipo (pid: host)")] {
        let m = texto(campo(hc, k)).to_string();
        if let Some(id) = m.strip_prefix("container:") {
            if !nombre_valido(id) {
                r.prohibidos.push(format!("{k} no válido"));
            } else if let Some(c) = q.get(&format!("/containers/{id}/json")) {
                let suyo = texto(campo(campo(&c, "HostConfig"), k)).to_string();
                let del_equipo = if k == "NetworkMode" { red_del_equipo(&suyo, q, 3) } else { suyo.eq_ignore_ascii_case("host") };
                if del_equipo {
                    r.esp(format!("{txt} (a través de {id})"), k == "PidMode");
                }
            }
        }
    }
    for s in lista_txt(campo(hc, "SecurityOpt")) {
        let l = s.to_ascii_lowercase().replace(' ', "");
        if !matches!(l.as_str(), "no-new-privileges" | "no-new-privileges:true" | "no-new-privileges=true") {
            r.esp(format!("opción de seguridad {s}"), true);
        }
    }
    let rt = modo("Runtime");
    if !rt.is_empty() && rt != "runc" {
        r.esp(format!("runtime {rt}"), true);
    }
    if no_vacio(campo(hc, "CgroupParent")) {
        r.esp("cgroup propio".into(), true);
    }
    for k in ["MaskedPaths", "ReadonlyPaths"] {
        if campo(hc, k).as_array().is_some_and(|a| !existente || a.is_empty()) {
            r.esp("sin la protección de /proc y /sys".into(), true);
        }
    }
    if no_vacio(campo(hc, "Annotations")) {
        r.esp("anotaciones del runtime".into(), true);
    }
    for v in lista_txt(campo(hc, "VolumesFrom")) {
        r.esp(format!("volúmenes de otro contenedor ({v})"), true);
    }
    // Registro: solo los drivers locales y sin direcciones (syslog/fluentd/gelf con `unix:///…` harían que dockerd, que
    // es root, se conecte al socket que se quiera). Segunda auditoría.
    let log = campo(hc, "LogConfig");
    if no_vacio(log) {
        let tipo = texto(campo(log, "Type")).to_ascii_lowercase();
        let opciones_ok = campo(log, "Config").as_object().map_or(true, |m| {
            m.keys().all(|k| matches!(k.as_str(), "max-size" | "max-file" | "compress" | "labels" | "labels-regex" | "env" | "env-regex" | "tag" | "mode" | "max-buffer-size"))
        });
        if !matches!(tipo.as_str(), "" | "json-file" | "local" | "journald" | "none") || !opciones_ok {
            r.esp(format!("registro con el driver {tipo}"), false);
        }
    }
    // Sysctls: los de red son del espacio de red del contenedor; los demás (kernel.*, fs.mqueue.*) se autorizan.
    if let Some(m) = campo(hc, "Sysctls").as_object() {
        for k in m.keys() {
            if !k.starts_with("net.") {
                r.esp(format!("sysctl {k}"), false);
            }
        }
    } else if no_vacio(campo(hc, "Sysctls")) {
        r.prohibidos.push("Sysctls no válido".into());
    }
    let vd = texto(campo(hc, "VolumeDriver")).to_ascii_lowercase();
    if !vd.is_empty() && vd != "local" {
        r.esp(format!("volúmenes con el driver {vd}"), true);
    }
    // Binds con escritura (ruta real): si el contenedor es grave y el núcleo puede cambiar lo de dentro, se dice.
    let mut escribibles: Vec<String> = vec![];
    // Binds: «origen:destino[:opciones]».
    if let Some(binds) = campo_mut(hc, "Binds").and_then(|b| b.as_array_mut()) {
        for b in binds.iter_mut() {
            let Some(s) = b.as_str().map(String::from) else {
                r.prohibidos.push("Binds no válido".into());
                continue;
            };
            let partes: Vec<&str> = s.splitn(3, ':').collect();
            if partes.len() < 2 {
                r.prohibidos.push(format!("Binds no válido: {s}"));
                continue;
            }
            let ro = partes.get(2).is_some_and(|o| o.split(',').any(|x| x == "ro"));
            if partes[0].starts_with('/') {
                if let Some(real) = juzgar_carpeta(partes[0], ro, ctx, &mut r) {
                    let resto: Vec<&str> = partes[1..].to_vec();
                    *b = json!(format!("{real}:{}", resto.join(":")));
                    if !ro {
                        escribibles.push(real);
                    }
                }
            } else {
                juzgar_volumen_con_nombre(partes[0], ctx, q, &mut r);
            }
        }
    } else if no_vacio(campo(hc, "Binds")) {
        r.prohibidos.push("Binds no válido".into());
    }
    if let Some(ms) = campo_mut(hc, "Mounts").and_then(|b| b.as_array_mut()) {
        for m in ms.iter_mut() {
            let tipo = texto(campo(m, "Type")).to_ascii_lowercase();
            let origen = texto(campo(m, "Source")).to_string();
            let ro = campo(m, "ReadOnly").as_bool() == Some(true);
            match tipo.as_str() {
                "bind" => {
                    if let Some(real) = juzgar_carpeta(&origen, ro, ctx, &mut r) {
                        if let Some(s) = campo_mut(m, "Source") {
                            *s = json!(real);
                        }
                        if !ro {
                            escribibles.push(real);
                        }
                    }
                }
                "volume" => {
                    let dc = campo(campo(m, "VolumeOptions"), "DriverConfig").clone();
                    if no_vacio(&dc) {
                        // Docker crea el volumen con estas opciones al crear el contenedor: el `device` de un bind se
                        // reescribe con su ruta real (y luego se ancla, como los Binds).
                        if let Some(real) = juzgar_opciones_volumen(if origen.is_empty() { "anónimo" } else { &origen }, texto(campo(&dc, "Name")), campo(&dc, "Options"), ctx, &mut r) {
                            if let Some(d) = campo_mut(m, "VolumeOptions").and_then(|x| campo_mut(x, "DriverConfig")).and_then(|x| campo_mut(x, "Options")).and_then(|x| x.get_mut("device")) {
                                *d = json!(real);
                            }
                        }
                    }
                    // Si ya existe uno con ese nombre, Docker usa ese (sin mirar DriverConfig).
                    if !origen.is_empty() {
                        juzgar_volumen_con_nombre(&origen, ctx, q, &mut r);
                    }
                }
                "tmpfs" | "image" => {}
                t => r.esp(format!("montaje de tipo {t}"), true),
            }
        }
    } else if no_vacio(campo(hc, "Mounts")) {
        r.prohibidos.push("Mounts no válido".into());
    }
    // Segunda auditoría: en un contenedor que ya tiene algo grave, montar con escritura una carpeta que el núcleo puede
    // cambiar (./config, compose/<app>/…) deja que un núcleo comprometido escriba ahí lo que la imagen ejecuta al
    // arrancar. Se enseña como un especial grave más (entra en la huella y en lo que ve el administrador).
    if let Some((uid, gid)) = ctx.quien {
        if r.especiales.iter().any(|e| e.grave) {
            for c in escribibles {
                if manipulable(&Path::new(&c).join("x"), uid, gid) {
                    r.esp(format!("escritura en {c} (Crewdeck puede cambiar lo que hay dentro)"), true);
                }
            }
        }
    }
    r
}

/// Revisa un `containers/create` entero. Devuelve la revisión y deja el cuerpo listo para reenviar.
pub(crate) fn revisar_crear(cuerpo: &mut Value, ctx: &Contexto, q: &dyn Consultar) -> Revision {
    if !cuerpo.is_object() || !claves_sanas(cuerpo, 0) {
        return Revision { prohibidos: vec!["cuerpo no válido".into()], ..Default::default() };
    }
    // Docker (por compatibilidad) lee campos de HostConfig también desde arriba: aquí no se admite.
    let fuera: Vec<&str> = CAMPOS_HOST.iter().copied().filter(|k| no_vacio(campo(cuerpo, k))).collect();
    if !fuera.is_empty() {
        return Revision { prohibidos: vec![format!("campos de HostConfig fuera de su sitio: {}", fuera.join(", "))], ..Default::default() };
    }
    let mut r = match campo_mut(cuerpo, "HostConfig") {
        Some(hc) => revisar_host(hc, ctx, q, false),
        None => Revision::default(),
    };
    // Red «host» pedida desde NetworkingConfig.
    if campo(campo(cuerpo, "NetworkingConfig"), "EndpointsConfig").as_object().is_some_and(|m| m.keys().any(|k| k.eq_ignore_ascii_case("host"))) {
        r.esp("red del equipo".into(), false);
    }
    r
}

/// `containers/<id>/update`: nada de dispositivos.
fn revisar_update(cuerpo: &Value) -> Revision {
    let mut r = Revision::default();
    if !claves_sanas(cuerpo, 0) {
        r.prohibidos.push("cuerpo no válido".into());
    }
    for k in ["Devices", "DeviceRequests", "DeviceCgroupRules", "Privileged", "CapAdd", "Binds", "Mounts"] {
        if no_vacio(campo(cuerpo, k)) {
            r.prohibidos.push(format!("{k} no se cambia con update"));
        }
    }
    r
}

/// Volumen nuevo (`volumes/create`). Un bind (`o=bind`, `device=…`) de una carpeta permitida se reescribe con su ruta
/// real (y luego se ancla: ver `anclar_volumen`).
fn revisar_volumen(cuerpo: &mut Value, ctx: &Contexto) -> Revision {
    let mut r = Revision::default();
    if !claves_sanas(cuerpo, 0) {
        r.prohibidos.push("cuerpo no válido".into());
        return r;
    }
    let n = texto(campo(cuerpo, "Name")).to_string();
    let real = juzgar_opciones_volumen(if n.is_empty() { "nuevo" } else { &n }, texto(campo(cuerpo, "Driver")), campo(cuerpo, "DriverOpts"), ctx, &mut r);
    if let Some(real) = real {
        if let Some(d) = campo_mut(cuerpo, "DriverOpts").and_then(|x| x.get_mut("device")) {
            *d = json!(real);
        }
    }
    if no_vacio(campo(cuerpo, "ClusterVolumeSpec")) {
        r.prohibidos.push("volúmenes de swarm".into());
    }
    r
}

/// Proyecto/servicio de compose o nombre del contenedor: a qué se ata una autorización.
fn clave_de(cuerpo: &Value, nombre: Option<&str>) -> (String, String) {
    let l = campo(cuerpo, "Labels");
    let p = l.get("com.docker.compose.project").and_then(|x| x.as_str()).unwrap_or("");
    let s = l.get("com.docker.compose.service").and_then(|x| x.as_str()).unwrap_or("");
    if nombre_valido(p) && nombre_valido(s) {
        return (format!("compose:{p}/{s}"), format!("compose:{p}"));
    }
    let n = nombre.map(|n| n.trim_start_matches('/')).filter(|n| nombre_valido(n)).unwrap_or("sin-nombre");
    (format!("nombre:{n}"), format!("nombre:{n}"))
}

/// Repositorio de una referencia de imagen, sin etiqueta ni digest, en su forma corta (`nginx`, no
/// `docker.io/library/nginx`).
pub(crate) fn repositorio(img: &str) -> String {
    let sin_digest = img.split('@').next().unwrap_or(img);
    let (pre, ult) = sin_digest.rsplit_once('/').map(|(a, b)| (format!("{a}/"), b)).unwrap_or((String::new(), sin_digest));
    let ult = ult.split(':').next().unwrap_or(ult);
    let r = format!("{pre}{ult}").to_ascii_lowercase();
    let r = r.strip_prefix("docker.io/").or_else(|| r.strip_prefix("index.docker.io/")).map(String::from).unwrap_or(r);
    r.strip_prefix("library/").map(String::from).unwrap_or(r)
}

/// Lo que se aprueba: imagen (repositorio), orden, usuario, entorno y lo especial. Si algo cambia, otra huella.
pub(crate) fn huella(cuerpo: &Value, r: &Revision) -> String {
    use sha2::{Digest, Sha256};
    let mut env = lista_txt(campo(cuerpo, "Env"));
    env.sort();
    let mut esp: Vec<&str> = r.especiales.iter().map(|e| e.texto.as_str()).collect();
    esp.sort();
    // Montajes (ya con su ruta real) y healthcheck: en un contenedor aprobado con privilegios, montar otra cosa encima de
    // un binario o cambiar la orden de salud sería ejecutar lo que uno quiera con esos privilegios.
    let hc = campo(cuerpo, "HostConfig");
    let mut binds = lista_txt(campo(hc, "Binds"));
    binds.sort();
    let mut mounts: Vec<String> = campo(hc, "Mounts").as_array().into_iter().flatten().map(|m| m.to_string()).collect();
    mounts.sort();
    let v = json!({
        "binds": binds, "mounts": mounts, "tmpfs": campo(hc, "Tmpfs"), "salud": campo(cuerpo, "Healthcheck"),
        "imagen": repositorio(texto(campo(cuerpo, "Image"))),
        "entrypoint": campo(cuerpo, "Entrypoint"), "cmd": campo(cuerpo, "Cmd"), "user": campo(cuerpo, "User"),
        "workdir": campo(cuerpo, "WorkingDir"), "env": env, "especial": esp,
        // Segunda auditoría (baja): grupos extra y OOM, que no son especiales por sí solos, tampoco cambian sin volver a pedir.
        "grupos": campo(hc, "GroupAdd"), "oom": campo(hc, "OomKillDisable"),
    });
    hex::encode(Sha256::digest(v.to_string().as_bytes()))
}

/// Contenedores que crea el propio Crewdeck con algo especial y fijo: DLNA (red del equipo, que el núcleo ya tiene) y
/// la IA local (GPU). Segunda auditoría: la de la IA local solo con GPU normal (driver vacío o `nvidia`, capacidades de
/// GPU; nada de CDI) y con la imagen tal cual está en el registro (su digest es el que da Docker Hub ahora mismo): una
/// imagen local con el mismo nombre podría usar el hook de NVIDIA, que corre como root.
fn integrado(nombre: Option<&str>, cuerpo: &Value, r: &Revision, q: &dyn Consultar) -> bool {
    let img_ref = texto(campo(cuerpo, "Image")).to_string();
    let img = repositorio(&img_ref);
    let esp = |permitido: &dyn Fn(&str) -> bool| r.especiales.iter().all(|e| permitido(&e.texto));
    match nombre.map(|n| n.trim_start_matches('/')) {
        Some("crewdeck-dlna") => img == "crewdeck-dlna" && esp(&|t| t == "red del equipo"),
        Some("crewdeck-ollama") => {
            img == "ollama/ollama" && esp(&|t| t.starts_with("GPU") || t == "dispositivo /dev/kfd" || t == "dispositivo /dev/dri") && gpu_normal(campo(cuerpo, "HostConfig")) && del_registro(&img_ref, q)
        }
        _ => false,
    }
}

fn gpu_normal(hc: &Value) -> bool {
    campo(hc, "DeviceRequests").as_array().into_iter().flatten().all(|d| {
        let drv = texto(campo(d, "Driver")).to_ascii_lowercase();
        let caps_ok = campo(d, "Capabilities").as_array().into_iter().flatten().all(|g| {
            g.as_array().is_some_and(|l| l.iter().all(|c| matches!(c.as_str().unwrap_or(""), "gpu" | "compute" | "utility" | "graphics" | "video")))
        });
        matches!(drv.as_str(), "" | "nvidia") && caps_ok && campo(d, "Options").as_object().map_or(true, |o| o.is_empty())
    })
}

/// ¿La imagen local es la que hay en el registro? (uno de sus RepoDigests es el digest que da el registro ahora).
fn del_registro(img_ref: &str, q: &dyn Consultar) -> bool {
    if img_ref.is_empty() || !img_ref.bytes().all(|b| b.is_ascii_graphic()) || img_ref.contains("..") {
        return false;
    }
    let Some(d) = q.get(&format!("/distribution/{img_ref}/json")) else { return false };
    let digest = texto(campo(campo(&d, "Descriptor"), "digest")).to_string();
    if !digest.starts_with("sha256:") {
        return false;
    }
    let repo = repositorio(img_ref);
    q.get(&format!("/images/{img_ref}/json"))
        .is_some_and(|i| campo(&i, "RepoDigests").as_array().into_iter().flatten().filter_map(|x| x.as_str()).any(|x| x.split_once('@').is_some_and(|(r, dg)| dg == digest && repositorio(r) == repo)))
}

/// ¿La imagen de ahora es la aprobada? Segunda auditoría: siempre el **id exacto** (el de su contenido). El nombre o
/// los RepoDigests no bastan: con el almacén de containerd se calculan de los nombres locales, y un `docker tag` los
/// imitaría. Al actualizar una app con algo especial se vuelve a autorizar.
fn imagen_coincide(aprob: &Value, img: &Value) -> bool {
    aprob["id"].as_str().is_some_and(|id| !id.is_empty() && texto(campo(img, "Id")) == id)
}

/// Volúmenes con nombre que un `containers/create` monta con escritura.
fn volumenes_rw(cuerpo: &Value) -> Vec<String> {
    let hc = campo(cuerpo, "HostConfig");
    let mut v: Vec<String> = vec![];
    for b in lista_txt(campo(hc, "Binds")) {
        let p: Vec<&str> = b.splitn(3, ':').collect();
        if p.len() >= 2 && !p[0].starts_with('/') && !p.get(2).is_some_and(|o| o.split(',').any(|x| x == "ro")) {
            v.push(p[0].to_string());
        }
    }
    for m in campo(hc, "Mounts").as_array().into_iter().flatten() {
        let s = texto(campo(m, "Source"));
        if texto(campo(m, "Type")).eq_ignore_ascii_case("volume") && !s.is_empty() && campo(m, "ReadOnly").as_bool() != Some(true) {
            v.push(s.to_string());
        }
    }
    v.sort();
    v.dedup();
    v
}

fn hoy() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{s}")
}

/// Marca de `decidir_crear` para «la imagen no está»: se responde 404 como Docker.
const SIN_IMAGEN: &str = "\u{0}sin-imagen:";

/// Decide un `containers/create` ya revisado. Ok = pasa. Si pide algo especial que no está aprobado tal cual, queda
/// pendiente (eso, y solo eso, es lo que aprobará la autorización del administrador: `aprobar_pendientes`).
fn decidir_crear(cuerpo: &Value, nombre: Option<&str>, r: &Revision, q: &dyn Consultar) -> Result<(), String> {
    if !r.prohibidos.is_empty() {
        return Err(format!("no se permite: {}", r.prohibidos.join("; ")));
    }
    let (clave, ventana) = clave_de(cuerpo, nombre);
    let vols = volumenes_rw(cuerpo);
    let integ = !r.especiales.is_empty() && integrado(nombre, cuerpo, r, q);
    let img_ref = texto(campo(cuerpo, "Image")).to_string();
    let img = if r.especiales.is_empty() || integ { Value::Null } else { q.get(&format!("/images/{img_ref}/json")).unwrap_or(Value::Null) };
    let mut g = estado();
    // Un volumen con nombre que monta con escritura un contenedor grave aprobado no lo monta con escritura ningún otro
    // (si no, se escribiría desde ahí lo que el grave ejecuta al arrancar). Segunda auditoría.
    for v in &vols {
        if let Some(a) = g.datos["aprobados"].as_array().into_iter().flatten().find(|a| a["graves"] == true && a["clave"] != clave.as_str() && a["volumenes"].as_array().is_some_and(|l| l.iter().any(|x| x == v.as_str()))) {
            return Err(format!("no se permite: el volumen {v} lo usa con escritura {} (con permisos que dan control del equipo); móntalo en solo lectura", a["clave"].as_str().unwrap_or("?")));
        }
    }
    if r.especiales.is_empty() || integ {
        return Ok(());
    }
    // Sin la imagen descargada no se aprueba nada (la aprobación va atada a su id): se contesta como Docker, 404, y el
    // cliente (`docker run`) la descarga y vuelve a pedir el contenedor, ya con imagen.
    if img.is_null() {
        return Err(format!("{SIN_IMAGEN}{img_ref}"));
    }
    let h = huella(cuerpo, r);
    let resumen: Vec<String> = r.especiales.iter().map(|e| e.texto.clone()).collect();
    let ok = g.datos["aprobados"].as_array().into_iter().flatten().any(|a| a["clave"] == clave.as_str() && a["huella"] == h.as_str() && imagen_coincide(&a["imagen"], &img));
    if ok {
        return Ok(());
    }
    let cambio = g.datos["aprobados"].as_array().into_iter().flatten().any(|a| a["clave"] == clave.as_str());
    let ahora = Instant::now();
    g.pendientes.retain(|p| ahora.duration_since(p.cuando) < VENTANA && p.clave != clave);
    if g.pendientes.len() >= 100 {
        g.pendientes.remove(0);
    }
    g.pendientes.push(Pendiente {
        ventana,
        clave: clave.clone(),
        huella: h,
        resumen: resumen.clone(),
        imagen: json!({ "repo": repositorio(&img_ref), "id": campo(&img, "Id") }),
        graves: r.especiales.iter().any(|e| e.grave),
        volumenes: vols,
        cuando: ahora,
        proyecto: vigilado::proyecto_de(campo(cuerpo, "Labels")),
    });
    let quien = clave.split_once(':').map(|x| x.1).unwrap_or(&clave);
    Err(format!(
        "{quien} pide permisos especiales{}: {}. Autorízalo en Crewdeck con tu contraseña y el código del portero",
        if cambio { " distintos de los que aprobaste (o con otra imagen)" } else { "" },
        resumen.join(", ")
    ))
}

/// Revisa un contenedor que ya existe (para exec, cp, attach y arrancar).
fn contenedor_existente(id: &str, q: &dyn Consultar, ctx: &Contexto) -> Option<(Value, Revision, bool)> {
    let c = q.get(&format!("/containers/{id}/json"))?;
    let mut hc = campo(&c, "HostConfig").clone();
    let nombre = texto(campo(&c, "Name")).to_string();
    let ctx = ctx.clone().para(Some(&nombre)).del_proyecto(vigilado::proyecto_de(campo(campo(&c, "Config"), "Labels")).as_deref());
    let r = revisar_host(&mut hc, &ctx, q, true);
    let cfg = json!({ "Image": campo(campo(&c, "Config"), "Image"), "HostConfig": hc });
    let integ = integrado(Some(&nombre), &cfg, &r, q);
    Some((c, r, integ))
}

/// ¿Se puede entrar en este contenedor grave? Solo los 15 min siguientes a autorizar ese mismo servicio.
fn ventana_abierta(c: &Value) -> bool {
    let cfg = campo(c, "Config");
    let (clave, _) = clave_de(cfg, Some(texto(campo(c, "Name"))));
    estado().ventanas.get(&clave).is_some_and(|t| *t > Instant::now())
}

/// Al arrancar un contenedor: si una carpeta permitida se cambió por un enlace que lleva fuera, no arranca. Segunda
/// auditoría: también los volúmenes `local` que hacen un bind (su `device` tiene que ser un ancla o una carpeta que
/// el núcleo no pueda cambiar). Devuelve las anclas de esos volúmenes, para refrescarlas.
fn revisar_arranque(c: &Value, ctx: &Contexto, q: &dyn Consultar) -> Result<Vec<String>, String> {
    let mut anclas = vec![];
    for m in campo(c, "Mounts").as_array().into_iter().flatten() {
        if texto(campo(m, "Type")).eq_ignore_ascii_case("volume") {
            let n = texto(campo(m, "Name"));
            if n.is_empty() || !nombre_valido(n) {
                continue;
            }
            let v = q.get(&format!("/volumes/{n}")).ok_or_else(|| format!("no se puede revisar el volumen {n}"))?;
            if let Some((dev, _)) = bind_de_volumen(campo(&v, "Options")) {
                if let Some(motivo) = bind_sin_anclar(&dev, ctx) {
                    return Err(format!("el volumen {n} {motivo}: bórralo y vuelve a crearlo"));
                }
                let real = ctx.anclas.get(Path::new(&dev)).cloned();
                match real {
                    Some(real) if !ctx.libre(&real) => return Err(format!("el volumen {n} monta {} (fuera de lo permitido)", real.display())),
                    Some(_) => anclas.push(dev),
                    None => {}
                }
            }
            continue;
        }
        if !texto(campo(m, "Type")).eq_ignore_ascii_case("bind") {
            continue;
        }
        let s = texto(campo(m, "Source"));
        let p = Path::new(s);
        let parecia = ctx.datos_montables.iter().any(|x| p.starts_with(x)) || ctx.libres.iter().any(|x| p.starts_with(x));
        if parecia {
            match resolver(s) {
                Some(real) if real == p || ctx.libre(&real) => {}
                _ => return Err(format!("la carpeta {s} se cambió por un enlace que lleva fuera de lo permitido")),
            }
        }
    }
    Ok(anclas)
}

// =====================================================================================================================
// Anclas de montaje (root)
// =====================================================================================================================

/// uid y gid de `crewdeck` (los pone `arrancar`). Sin ellos (pruebas) no se ancla nada.
static QUIEN: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

mod sys {
    use std::ffi::{c_char, c_int, c_ulong, c_void};
    extern "C" {
        pub fn openat(dirfd: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
        pub fn mkdirat(dirfd: c_int, path: *const c_char, mode: u32) -> c_int;
        pub fn mount(src: *const c_char, target: *const c_char, fstype: *const c_char, flags: c_ulong, data: *const c_void) -> c_int;
        pub fn umount2(target: *const c_char, flags: c_int) -> c_int;
        pub fn close(fd: c_int) -> c_int;
        pub fn fchown(fd: c_int, uid: u32, gid: u32) -> c_int;
        pub fn fchmod(fd: c_int, mode: u32) -> c_int;
    }
    // Iguales en x86_64 y aarch64, salvo O_NOFOLLOW.
    pub const AT_FDCWD: c_int = -100;
    pub const O_PATH: c_int = 0o10000000;
    pub const O_RDONLY: c_int = 0;
    #[cfg(target_arch = "x86_64")]
    pub const O_DIRECTORY: c_int = 0o200000;
    #[cfg(not(target_arch = "x86_64"))]
    pub const O_DIRECTORY: c_int = 0o40000;
    pub const O_CLOEXEC: c_int = 0o2000000;
    #[cfg(target_arch = "x86_64")]
    pub const O_NOFOLLOW: c_int = 0o400000;
    #[cfg(not(target_arch = "x86_64"))]
    pub const O_NOFOLLOW: c_int = 0o100000;
    pub const MS_BIND: c_ulong = 4096;
    pub const MS_REC: c_ulong = 16384;
    pub const MNT_DETACH: c_int = 2;
}

/// Un descriptor O_PATH que se cierra solo.
struct Fd(i32);
impl Drop for Fd {
    fn drop(&mut self) {
        unsafe { sys::close(self.0) };
    }
}
impl Fd {
    /// fstat del propio descriptor (con O_PATH|O_NOFOLLOW sobre un enlace, dice que es un enlace).
    fn meta(&self) -> std::io::Result<std::fs::Metadata> {
        use std::os::fd::FromRawFd;
        let f = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(self.0) });
        f.metadata()
    }
}

fn cstr(s: &std::ffi::OsStr) -> Result<std::ffi::CString, String> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(s.as_bytes()).map_err(|_| "ruta no válida".to_string())
}

/// Abre una ruta absoluta tramo a tramo sin seguir ningún enlace (O_PATH|O_NOFOLLOW y comprobando cada tramo con
/// fstat). Con `crear`, las carpetas que falten se crean (root, 0755), como hace Docker con los Binds.
fn abrir_sin_enlaces(p: &Path, crear: bool) -> Result<Fd, String> {
    use std::os::unix::fs::FileTypeExt;
    let raiz = cstr(std::ffi::OsStr::new("/"))?;
    let fd = unsafe { sys::openat(sys::AT_FDCWD, raiz.as_ptr(), sys::O_PATH | sys::O_CLOEXEC) };
    if fd < 0 {
        return Err("no se pudo abrir /".into());
    }
    let mut actual = Fd(fd);
    let partes: Vec<_> = p.components().collect();
    for (i, c) in partes.iter().enumerate() {
        let n = match c {
            Component::RootDir => continue,
            Component::Normal(n) => cstr(n)?,
            _ => return Err(format!("{} no es una ruta limpia", p.display())),
        };
        let mut fd = unsafe { sys::openat(actual.0, n.as_ptr(), sys::O_PATH | sys::O_NOFOLLOW | sys::O_CLOEXEC) };
        if fd < 0 && crear && std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound {
            unsafe { sys::mkdirat(actual.0, n.as_ptr(), 0o755) };
            fd = unsafe { sys::openat(actual.0, n.as_ptr(), sys::O_PATH | sys::O_NOFOLLOW | sys::O_CLOEXEC) };
        }
        if fd < 0 {
            return Err(format!("no existe {}", p.display()));
        }
        let siguiente = Fd(fd);
        let t = siguiente.meta().map_err(|e| e.to_string())?.file_type();
        let ultimo = i + 1 == partes.len();
        if t.is_symlink() || (!ultimo && !t.is_dir()) || t.is_block_device() || t.is_char_device() {
            return Err(format!("pasa por un enlace o por algo que no es una carpeta ({})", p.display()));
        }
        actual = siguiente;
    }
    Ok(actual)
}

fn dev_ino(m: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (m.dev(), m.ino())
}

/// ¿Puede `crewdeck` (o su grupo) cambiar algún tramo de esta ruta por un enlace? Es decir: ¿alguna carpeta por
/// encima es suya, de su grupo con escritura, o con escritura para todos?
fn manipulable(p: &Path, uid: u32, gid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    let mut a = p.parent();
    while let Some(d) = a {
        if let Ok(m) = std::fs::symlink_metadata(d) {
            let modo = m.mode();
            if m.uid() == uid || (m.gid() == gid && modo & 0o020 != 0) || modo & 0o002 != 0 {
                return true;
            }
        }
        a = d.parent();
    }
    false
}

fn nombre_ancla(real: &Path) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(real.as_os_str().as_encoded_bytes()))[..20].to_string()
}

/// Monta (o deja como está, si ya sujeta esa carpeta) el ancla de `real` y devuelve su ruta.
fn anclar(g: &mut Estado, real: &Path, crear: bool) -> Result<PathBuf, String> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let base = Path::new(ANCLAS);
    match std::fs::symlink_metadata(base) {
        Ok(m) if m.is_dir() && m.uid() == 0 => {}
        Ok(_) => return Err(format!("{ANCLAS} no es una carpeta de root")),
        Err(_) => std::fs::create_dir(base).map_err(|e| format!("no se pudo crear {ANCLAS}: {e}"))?,
    }
    let _ = std::fs::set_permissions(base, std::fs::Permissions::from_mode(0o711));
    let fd = abrir_sin_enlaces(real, crear)?;
    let m = fd.meta().map_err(|e| e.to_string())?;
    let h = nombre_ancla(real);
    let ancla = base.join(&h);
    if std::fs::metadata(&ancla).is_ok_and(|x| dev_ino(&x) == dev_ino(&m)) {
        return Ok(ancla);
    }
    let destino = cstr(ancla.as_os_str())?;
    unsafe { sys::umount2(destino.as_ptr(), sys::MNT_DETACH) };
    // El ancla tiene que ser del mismo tipo que lo que sujeta (carpeta o archivo).
    if let Ok(x) = std::fs::symlink_metadata(&ancla) {
        if x.is_dir() != m.is_dir() || x.file_type().is_symlink() {
            let _ = if x.is_dir() { std::fs::remove_dir(&ancla) } else { std::fs::remove_file(&ancla) };
        }
    }
    if std::fs::symlink_metadata(&ancla).is_err() {
        if m.is_dir() {
            std::fs::create_dir(&ancla).map_err(|e| e.to_string())?;
        } else {
            std::fs::OpenOptions::new().write(true).create_new(true).open(&ancla).map_err(|e| e.to_string())?;
        }
    }
    // El origen es el propio descriptor: no se vuelve a resolver ninguna ruta (sin carreras con enlaces).
    let origen = std::ffi::CString::new(format!("/proc/self/fd/{}", fd.0)).map_err(|_| "fd")?;
    let r = unsafe { sys::mount(origen.as_ptr(), destino.as_ptr(), std::ptr::null(), sys::MS_BIND | sys::MS_REC, std::ptr::null()) };
    if r != 0 {
        return Err(format!("no se pudo anclar {}: {}", real.display(), std::io::Error::last_os_error()));
    }
    let real_txt = real.to_string_lossy().to_string();
    if g.datos["anclas"][&h].as_str() != Some(real_txt.as_str()) {
        if !g.datos["anclas"].is_object() {
            g.datos["anclas"] = json!({});
        }
        g.datos["anclas"][&h] = json!(real_txt);
        let d = g.datos.clone();
        guardar(&d);
    }
    Ok(ancla)
}

/// Antes de reenviar un `containers/create` ya aprobado: las carpetas que el núcleo podría cambiar por un enlace se
/// sustituyen por su ancla.
fn anclar_montajes(cuerpo: &mut Value) -> Result<(), String> {
    let Some(&(uid, gid)) = QUIEN.get() else { return Ok(()) };
    let Some(hc) = campo_mut(cuerpo, "HostConfig") else { return Ok(()) };
    let mut g = estado();
    if let Some(b) = campo_mut(hc, "Binds").and_then(|x| x.as_array_mut()) {
        for x in b.iter_mut() {
            let Some((src, resto)) = x.as_str().and_then(|s| s.split_once(':')).map(|(a, b)| (a.to_string(), b.to_string())) else { continue };
            if src.starts_with('/') && manipulable(Path::new(&src), uid, gid) {
                let a = anclar(&mut g, Path::new(&src), true)?;
                *x = json!(format!("{}:{resto}", a.display()));
            }
        }
    }
    if let Some(ms) = campo_mut(hc, "Mounts").and_then(|x| x.as_array_mut()) {
        for m in ms.iter_mut() {
            if texto(campo(m, "Type")).eq_ignore_ascii_case("volume") {
                if let Some(o) = campo_mut(m, "VolumeOptions").and_then(|x| campo_mut(x, "DriverConfig")).and_then(|x| campo_mut(x, "Options")) {
                    anclar_volumen(&mut g, o, uid, gid)?;
                }
                continue;
            }
            if !texto(campo(m, "Type")).eq_ignore_ascii_case("bind") {
                continue;
            }
            let src = texto(campo(m, "Source")).to_string();
            if src.starts_with('/') && manipulable(Path::new(&src), uid, gid) {
                let a = anclar(&mut g, Path::new(&src), false)?;
                if let Some(s) = campo_mut(m, "Source") {
                    *s = json!(a.to_string_lossy());
                }
            }
        }
    }
    Ok(())
}

/// El `device` de un volumen bind (segunda auditoría): si el núcleo puede cambiar la carpeta por un enlace, se ancla y
/// se reescribe con el ancla (Docker vuelve a montar ese `device` cada vez que el volumen pasa de 0 a 1 usuarios).
fn anclar_volumen(g: &mut Estado, opts: &mut Value, uid: u32, gid: u32) -> Result<(), String> {
    let Some((dev, _)) = bind_de_volumen(opts) else { return Ok(()) };
    if dev.starts_with('/') && !Path::new(&dev).starts_with(ANCLAS) && manipulable(Path::new(&dev), uid, gid) {
        let a = anclar(g, Path::new(&dev), false)?;
        if let Some(d) = opts.get_mut("device") {
            *d = json!(a.to_string_lossy());
        }
    }
    Ok(())
}

/// Al arrancar un contenedor por la API: sus anclas, al día (si la carpeta se borró y se volvió a crear, la nueva).
/// `extra`: las anclas de sus volúmenes bind.
fn refrescar_anclas(c: &Value, extra: &[String]) -> Result<(), String> {
    let mut g = estado();
    let fuentes: Vec<String> = campo(c, "Mounts").as_array().into_iter().flatten().map(|m| texto(campo(m, "Source")).to_string()).chain(extra.iter().cloned()).collect();
    for s in &fuentes {
        let s = s.as_str();
        let Some(h) = s.strip_prefix(ANCLAS).map(|x| x.trim_start_matches('/').to_string()) else { continue };
        let Some(real) = g.datos["anclas"][&h].as_str().map(PathBuf::from) else { return Err(format!("ancla desconocida {s}")) };
        anclar(&mut g, &real, false).map_err(|m| format!("la carpeta {}: {m}", real.display()))?;
    }
    Ok(())
}

/// Monta todas las anclas guardadas. Lo hace `crewdeck portero-anclas` antes de que arranque Docker (drop-in
/// `ExecStartPre` de docker.service) y el ayudante al arrancar. Las de carpetas que ya no existen se quitan; las que
/// ahora pasan por un enlace se quedan vacías (Docker monta una carpeta vacía de root, nunca lo que hay detrás).
pub fn anclas_al_arrancar() {
    let mut g = estado();
    let l: Vec<(String, String)> = g.datos["anclas"].as_object().map(|m| m.iter().filter_map(|(h, r)| r.as_str().map(|r| (h.clone(), r.to_string()))).collect()).unwrap_or_default();
    let mut quitadas = 0;
    for (h, real) in l {
        if let Err(m) = anclar(&mut g, Path::new(&real), false) {
            let ancla = Path::new(ANCLAS).join(&h);
            if let Ok(d) = cstr(ancla.as_os_str()) {
                unsafe { sys::umount2(d.as_ptr(), sys::MNT_DETACH) };
            }
            // Las cuentas de los agentes viven en la bóveda: si aún no está montada (Docker arranca antes que el
            // ayudante, o los secretos están bloqueados), el ancla se queda vacía y con su registro; el ayudante la
            // vuelve a anclar al montar la bóveda.
            if std::fs::symlink_metadata(&real).is_err() && !real.contains("/secretos/agentes/") {
                let _ = std::fs::remove_dir(&ancla).or_else(|_| std::fs::remove_file(&ancla));
                if let Some(o) = g.datos["anclas"].as_object_mut() {
                    o.remove(&h);
                }
                quitadas += 1;
            } else {
                eprintln!("Portero de Docker: no se ancla {real}: {m}");
            }
        }
    }
    if quitadas > 0 {
        let d = g.datos.clone();
        guardar(&d);
    }
}

/// `crewdeck portero-anclas` (root): como mucho 20 s, para no frenar nunca el arranque de Docker.
pub fn anclas_root() -> Result<Value, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        anclas_al_arrancar();
        let _ = tx.send(());
    });
    rx.recv_timeout(Duration::from_secs(20)).map_err(|_| "Portero de Docker: las anclas tardan demasiado (¿un disco de red?); Docker arranca igual".to_string())?;
    Ok(Value::Null)
}

/// Cuentas de los agentes en la bóveda: si `real` ya tiene ancla y ya no sujeta la carpeta de ahora (la bóveda se montó
/// después que Docker, se desbloqueó o se rehízo), la vuelve a anclar. Devuelve si cambió (hay que reiniciar el
/// contenedor para que la vea).
pub(crate) fn reanclar(real: &Path) -> Result<bool, String> {
    let mut g = estado();
    let h = nombre_ancla(real);
    if g.datos["anclas"][&h].as_str() != Some(&*real.to_string_lossy()) {
        return Ok(false);
    }
    let ancla = Path::new(ANCLAS).join(&h);
    let fd = abrir_sin_enlaces(real, false)?;
    let m = fd.meta().map_err(|e| e.to_string())?;
    if std::fs::metadata(&ancla).is_ok_and(|x| dev_ino(&x) == dev_ino(&m)) {
        return Ok(false);
    }
    drop(fd);
    anclar(&mut g, real, false)?;
    Ok(true)
}

/// Suelta (desmonta, sin borrar su registro) las anclas de carpetas de dentro de `raiz` (la bóveda antes de cambiarla
/// de sistema de archivos: si no, el sistema de archivos viejo seguiría montado por ellas).
pub(crate) fn soltar_anclas_bajo(raiz: &Path) -> usize {
    let g = estado();
    let mut n = 0;
    for (h, r) in g.datos["anclas"].as_object().into_iter().flatten() {
        if r.as_str().is_some_and(|r| Path::new(r).starts_with(raiz)) {
            if let Ok(d) = cstr(Path::new(ANCLAS).join(h).as_os_str()) {
                unsafe { sys::umount2(d.as_ptr(), sys::MNT_DETACH) };
                n += 1;
            }
        }
    }
    n
}

/// Vuelve a montar las anclas de dentro de `raiz` (tras montar la bóveda nueva).
pub(crate) fn reanclar_bajo(raiz: &Path) {
    let l: Vec<String> = estado().datos["anclas"].as_object().into_iter().flatten().filter_map(|(_, r)| r.as_str().map(String::from)).filter(|r| Path::new(r).starts_with(raiz)).collect();
    for r in l {
        if let Err(m) = reanclar(Path::new(&r)) {
            eprintln!("Portero de Docker: no se vuelve a anclar {r}: {m}");
        }
    }
}

/// Quita el ancla de una carpeta que se va a borrar (la cuenta de un agente borrado).
pub(crate) fn quitar_ancla(real: &Path) {
    let mut g = estado();
    let h = nombre_ancla(real);
    if g.datos["anclas"][&h].is_null() {
        return;
    }
    let ancla = Path::new(ANCLAS).join(&h);
    if let Ok(d) = cstr(ancla.as_os_str()) {
        unsafe { sys::umount2(d.as_ptr(), sys::MNT_DETACH) };
    }
    let _ = std::fs::remove_dir(&ancla).or_else(|_| std::fs::remove_file(&ancla));
    if let Some(o) = g.datos["anclas"].as_object_mut() {
        o.remove(&h);
    }
    let d = g.datos.clone();
    guardar(&d);
}

/// Crea (si falta) `<base>/<nombre>` como carpeta, sin seguir enlaces en ningún tramo, y le pone dueño y permisos sobre
/// el propio descriptor (sin carreras con enlaces). Para las cuentas de los agentes en la bóveda (ayudante, root).
pub(crate) fn carpeta_sin_enlaces(base: &Path, nombre: &str, uid: u32, gid: u32, modo: u32) -> Result<PathBuf, String> {
    if nombre.is_empty() || nombre.contains('/') || nombre == "." || nombre == ".." {
        return Err("nombre no válido".into());
    }
    let b = abrir_sin_enlaces(base, false)?;
    let n = cstr(std::ffi::OsStr::new(nombre))?;
    unsafe { sys::mkdirat(b.0, n.as_ptr(), modo) };
    let fd = unsafe { sys::openat(b.0, n.as_ptr(), sys::O_RDONLY | sys::O_DIRECTORY | sys::O_NOFOLLOW | sys::O_CLOEXEC) };
    if fd < 0 {
        return Err(format!("no se pudo abrir {}/{nombre}: {}", base.display(), std::io::Error::last_os_error()));
    }
    let f = Fd(fd);
    if unsafe { sys::fchown(f.0, uid, gid) } != 0 || unsafe { sys::fchmod(f.0, modo) } != 0 {
        return Err(format!("no se pudo preparar {}/{nombre}: {}", base.display(), std::io::Error::last_os_error()));
    }
    Ok(base.join(nombre))
}

/// ¿Docker deja a BuildKit construir con permisos inseguros (`security.insecure`, dispositivos)? Se mira la línea de
/// órdenes de dockerd y /etc/docker/daemon.json. Se recuerda 60 s.
fn buildkit_inseguro() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = *c {
        if t.elapsed() < Duration::from_secs(60) {
            return v;
        }
    }
    let mut v = false;
    let pid = std::fs::read_to_string("/var/run/docker.pid").ok().and_then(|p| p.trim().parse::<u32>().ok());
    if let Some(linea) = pid.and_then(|p| std::fs::read(format!("/proc/{p}/cmdline")).ok()) {
        let t = String::from_utf8_lossy(&linea).to_lowercase();
        v |= t.contains("insecure-entitlement") || t.contains("security.insecure") || t.contains("security-insecure");
    }
    if let Some(d) = std::fs::read("/etc/docker/daemon.json").ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        let e = &d["builder"]["entitlements"];
        v |= e.as_object().is_some_and(|m| m.iter().any(|(k, x)| (k.contains("insecure") || k.contains("device")) && x == true));
        v |= d.get("allow-insecure-entitlements").is_some_and(no_vacio) || d.get("allow-insecure-entitlement").is_some_and(no_vacio);
    }
    *c = Some((Instant::now(), v));
    v
}

// =====================================================================================================================
// Proxy HTTP (root)
// =====================================================================================================================

static CONEXIONES: AtomicUsize = AtomicUsize::new(0);

/// Abre el socket filtrado en un hilo aparte. Lo llama el ayudante al arrancar.
pub fn arrancar(uid: u32, gid: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = QUIEN.set((uid, gid));
    // Por si Docker arrancó sin el drop-in (instalaciones de antes): las anclas, montadas.
    std::thread::spawn(anclas_al_arrancar);
    let _ = std::fs::remove_file(SOCKET_DOCKER);
    let l = match std::os::unix::net::UnixListener::bind(SOCKET_DOCKER) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Portero de Docker: no se pudo abrir {SOCKET_DOCKER}: {e}");
            return;
        }
    };
    let _ = std::os::unix::fs::chown(SOCKET_DOCKER, Some(0), Some(gid));
    let _ = std::fs::set_permissions(SOCKET_DOCKER, std::fs::Permissions::from_mode(0o660));
    eprintln!("Portero de Docker escuchando en {SOCKET_DOCKER}");
    let vigilados = vigilados_de(&estado().datos);
    vigilado::sincronizar(&vigilados);
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let quien = crate::ayudante::peer_uid(&c);
            if quien != Some(uid) && quien != Some(0) {
                continue;
            }
            if CONEXIONES.load(Ordering::SeqCst) >= MAX_CONEXIONES {
                let mut c = c;
                let _ = responder(&mut c, 503, "demasiadas conexiones");
                continue;
            }
            CONEXIONES.fetch_add(1, Ordering::SeqCst);
            // Quién habla (pid): lo que cree o ejecute el núcleo en los contenedores de los agentes queda registrado
            // para el modo blindado (solo eso puede abrir las cuentas de los agentes; quien.rs).
            let pid = crate::ayudante::peer_pid(&c).unwrap_or(0);
            std::thread::spawn(move || {
                let _ = conexion(c, pid, None);
                CONEXIONES.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

struct Cabecera {
    primera: String,
    campos: Vec<(String, String)>,
}

impl Cabecera {
    fn valor(&self, k: &str) -> Option<&str> {
        self.campos.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str())
    }
    fn todos(&self, k: &str) -> Vec<&str> {
        self.campos.iter().filter(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str()).collect()
    }
}

/// ¿Trae un cuerpo que Go leería como formulario (o más de un Content-Type)?
fn cuerpo_de_formulario(c: &Cabecera) -> bool {
    let ct = c.todos("content-type");
    ct.len() > 1
        || ct.first().is_some_and(|t| {
            let t = t.trim().to_ascii_lowercase();
            t.starts_with("application/x-www-form-urlencoded") || t.starts_with("multipart/")
        })
}

fn token_valido(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Lee una cabecera HTTP/1.1 estricta (líneas con CRLF, sin plegado). None si la otra parte cerró antes de empezar.
fn leer_cabecera<R: BufRead>(r: &mut R) -> Result<Option<Cabecera>, String> {
    let mut total = 0usize;
    let mut lineas: Vec<String> = vec![];
    loop {
        let mut l = Vec::new();
        let n = r.by_ref().take((MAX_CABECERA - total + 1) as u64).read_until(b'\n', &mut l).map_err(|e| e.to_string())?;
        if n == 0 {
            return if lineas.is_empty() && total == 0 { Ok(None) } else { Err("cabecera cortada".into()) };
        }
        total += n;
        if total > MAX_CABECERA {
            return Err("cabecera demasiado grande".into());
        }
        if !l.ends_with(b"\r\n") {
            return Err("fin de línea no válido".into());
        }
        l.truncate(l.len() - 2);
        if l.is_empty() {
            break;
        }
        let s = String::from_utf8(l).map_err(|_| "cabecera no válida".to_string())?;
        lineas.push(s);
        if lineas.len() > 200 {
            return Err("demasiadas cabeceras".into());
        }
    }
    let primera = lineas.first().cloned().ok_or("cabecera vacía")?;
    let mut campos = vec![];
    for l in &lineas[1..] {
        if l.starts_with(' ') || l.starts_with('\t') {
            return Err("cabecera plegada".into());
        }
        let (k, v) = l.split_once(':').ok_or("cabecera no válida")?;
        if !token_valido(k) || v.bytes().any(|b| b < 0x20 && b != b'\t') {
            return Err("cabecera no válida".into());
        }
        campos.push((k.to_string(), v.trim().to_string()));
    }
    Ok(Some(Cabecera { primera, campos }))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Cuerpo {
    Nada,
    Largo(u64),
    Troceado,
    HastaCerrar,
}

fn cuerpo_de(c: &Cabecera, peticion: bool) -> Result<Cuerpo, String> {
    let te = c.todos("transfer-encoding");
    let cl = c.todos("content-length");
    if !te.is_empty() {
        if te.len() > 1 || !te[0].eq_ignore_ascii_case("chunked") || !cl.is_empty() {
            return Err("Transfer-Encoding no admitido".into());
        }
        return Ok(Cuerpo::Troceado);
    }
    if !cl.is_empty() {
        if cl.iter().any(|x| *x != cl[0]) || cl[0].is_empty() || !cl[0].bytes().all(|b| b.is_ascii_digit()) || cl[0].len() > 15 {
            return Err("Content-Length no válido".into());
        }
        return Ok(Cuerpo::Largo(cl[0].parse().map_err(|_| "Content-Length no válido")?));
    }
    Ok(if peticion { Cuerpo::Nada } else { Cuerpo::HastaCerrar })
}

fn leer_linea_trozo<R: BufRead>(r: &mut R) -> Result<u64, String> {
    let mut l = Vec::new();
    r.by_ref().take(1024).read_until(b'\n', &mut l).map_err(|e| e.to_string())?;
    if !l.ends_with(b"\r\n") {
        return Err("trozo no válido".into());
    }
    let s = String::from_utf8_lossy(&l[..l.len() - 2]).to_string();
    let n = s.split(';').next().unwrap_or("").trim();
    if n.is_empty() || n.len() > 15 || !n.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("trozo no válido".into());
    }
    u64::from_str_radix(n, 16).map_err(|_| "trozo no válido".into())
}

fn fin_trozo<R: BufRead>(r: &mut R) -> Result<(), String> {
    let mut crlf = [0u8; 2];
    r.read_exact(&mut crlf).map_err(|e| e.to_string())?;
    if &crlf != b"\r\n" {
        return Err("trozo no válido".into());
    }
    Ok(())
}

fn saltar_finales<R: BufRead>(r: &mut R) -> Result<(), String> {
    // Cabeceras finales tras el último trozo: se descartan hasta la línea vacía.
    for _ in 0..100 {
        let mut l = Vec::new();
        r.by_ref().take(8192).read_until(b'\n', &mut l).map_err(|e| e.to_string())?;
        if l == b"\r\n" {
            return Ok(());
        }
        if !l.ends_with(b"\r\n") {
            return Err("final no válido".into());
        }
    }
    Err("demasiadas cabeceras finales".into())
}

/// Lee un cuerpo entero (para revisarlo), con tope.
fn leer_cuerpo<R: BufRead>(r: &mut R, c: Cuerpo) -> Result<Vec<u8>, String> {
    let mut v = vec![];
    match c {
        Cuerpo::Nada => {}
        Cuerpo::Largo(n) => {
            if n as usize > MAX_CUERPO {
                return Err("cuerpo demasiado grande".into());
            }
            v.resize(n as usize, 0);
            r.read_exact(&mut v).map_err(|e| e.to_string())?;
        }
        Cuerpo::Troceado => loop {
            let n = leer_linea_trozo(r)?;
            if n == 0 {
                saltar_finales(r)?;
                break;
            }
            if v.len() + n as usize > MAX_CUERPO {
                return Err("cuerpo demasiado grande".into());
            }
            let ini = v.len();
            v.resize(ini + n as usize, 0);
            r.read_exact(&mut v[ini..]).map_err(|e| e.to_string())?;
            fin_trozo(r)?;
        },
        Cuerpo::HastaCerrar => {
            r.by_ref().take(MAX_CUERPO as u64 + 1).read_to_end(&mut v).map_err(|e| e.to_string())?;
            if v.len() > MAX_CUERPO {
                return Err("cuerpo demasiado grande".into());
            }
        }
    }
    Ok(v)
}

/// Pasa un cuerpo tal cual (troceado se vuelve a trocear igual).
fn pasar_cuerpo<R: BufRead, W: Write>(r: &mut R, w: &mut W, c: Cuerpo) -> Result<(), String> {
    match c {
        Cuerpo::Nada => Ok(()),
        Cuerpo::Largo(n) => {
            let copiado = std::io::copy(&mut r.by_ref().take(n), w).map_err(|e| e.to_string())?;
            if copiado != n {
                return Err("cuerpo cortado".into());
            }
            Ok(())
        }
        Cuerpo::Troceado => loop {
            let n = leer_linea_trozo(r)?;
            w.write_all(format!("{n:x}\r\n").as_bytes()).map_err(|e| e.to_string())?;
            if n == 0 {
                saltar_finales(r)?;
                w.write_all(b"\r\n").map_err(|e| e.to_string())?;
                return Ok(());
            }
            let copiado = std::io::copy(&mut r.by_ref().take(n), w).map_err(|e| e.to_string())?;
            if copiado != n {
                return Err("trozo cortado".into());
            }
            fin_trozo(r)?;
            w.write_all(b"\r\n").map_err(|e| e.to_string())?;
        },
        Cuerpo::HastaCerrar => {
            std::io::copy(r, w).map_err(|e| e.to_string())?;
            Ok(())
        }
    }
}

fn responder<W: Write>(w: &mut W, estado: u16, mensaje: &str) -> std::io::Result<()> {
    let razon = match estado {
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let cuerpo = json!({ "message": format!("Crewdeck: {mensaje}. {MARCA}") }).to_string();
    w.write_all(format!("HTTP/1.1 {estado} {razon}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{cuerpo}", cuerpo.len()).as_bytes())
}

fn decodificar(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else if b[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Ruta de la API sin versión, en minúsculas y por tramos. None si es rara (`..`, `//`, `\`, nulos…).
/// También devuelve los tramos tal cual (los nombres de contenedor distinguen mayúsculas).
fn tramos(objetivo: &str) -> Option<(Vec<String>, HashMap<String, String>, Vec<String>)> {
    let (ruta, consulta) = objetivo.split_once('?').unwrap_or((objetivo, ""));
    if !ruta.starts_with('/') {
        return None;
    }
    let mut out = vec![];
    let mut orig = vec![];
    for (i, t) in ruta.split('/').skip(1).enumerate() {
        let d = decodificar(&t.replace('+', "%2B"))?;
        if d == "." || d == ".." || d.contains('\\') || d.contains('/') || d.chars().any(|c| c.is_control()) {
            return None;
        }
        if d.is_empty() {
            // Solo se admite una barra final.
            if i + 1 != ruta.split('/').skip(1).count() {
                return None;
            }
            continue;
        }
        out.push(d.to_ascii_lowercase());
        orig.push(d);
    }
    if out.first().is_some_and(|v| v.len() > 1 && v.starts_with('v') && v[1..].chars().all(|c| c.is_ascii_digit() || c == '.')) {
        out.remove(0);
        orig.remove(0);
    }
    let mut q = HashMap::new();
    let mut vistas: HashMap<String, String> = HashMap::new();
    for par in consulta.split('&').filter(|x| !x.is_empty()) {
        let (k, v) = par.split_once('=').unwrap_or((par, ""));
        // Segunda auditoría: Go distingue mayúsculas en los parámetros y acepta bytes que no son UTF-8. Para que no haya
        // dos lecturas: nada que no se pueda decodificar, ninguna clave repetida con otras mayúsculas y, en las que el
        // portero mira (`name`, `stdin`…), solo en minúsculas y una vez.
        let (Some(k), Some(v)) = (decodificar(k), decodificar(v)) else { return None };
        let l = k.to_ascii_lowercase();
        let revisada = PARAMETROS_REVISADOS.contains(&l.as_str());
        if revisada && k != l {
            return None;
        }
        if let Some(antes) = vistas.get(&l) {
            if *antes != k || revisada {
                return None;
            }
        }
        vistas.insert(l.clone(), k);
        q.entry(l).or_insert(v);
    }
    Some((out, q, orig))
}

/// Parámetros de la consulta que el portero lee para decidir.
const PARAMETROS_REVISADOS: [&str; 4] = ["name", "stdin", "networkmode", "cgroupparent"];

/// Como `httputils.BoolValue` de Docker: verdad si no es vacío, 0, no, false ni none.
fn verdad_docker(v: &str) -> bool {
    !matches!(v.trim().to_lowercase().as_str(), "" | "0" | "no" | "false" | "none")
}

#[derive(Debug, PartialEq)]
enum Que {
    Pasar,
    Crear,
    Update,
    Exec(String),
    Volumen,
    Arrancar(String),
    /// cp hacia dentro, attach con entrada: solo si el contenedor no es «grave».
    SiNoGrave(String),
    Bloquear(&'static str),
}

fn clasificar(metodo: &str, t: &[String], q: &HashMap<String, String>, orig: &[String]) -> Que {
    let s: Vec<&str> = t.iter().map(|x| x.as_str()).collect();
    // El id/nombre del contenedor, tal cual vino (tramo 1).
    let id_real = orig.get(1).cloned().unwrap_or_default();
    let verdad = |k: &str| q.get(k).is_some_and(|v| verdad_docker(v));
    match (metodo, s.as_slice()) {
        ("POST", ["containers", "create"]) => Que::Crear,
        ("POST", ["containers", id, "update"]) => {
            let _ = id;
            Que::Update
        }
        ("POST", ["containers", _, "exec"]) => Que::Exec(id_real),
        ("POST", ["containers", _, "start" | "restart" | "unpause"]) => Que::Arrancar(id_real),
        ("PUT", ["containers", _, "archive"]) => Que::SiNoGrave(id_real),
        ("POST", ["containers", _, "attach"]) | ("GET", ["containers", _, "attach", "ws"]) if verdad("stdin") => Que::SiNoGrave(id_real),
        ("POST", ["volumes", "create"]) => Que::Volumen,
        ("POST", ["build"]) if q.get("networkmode").is_some_and(|v| v.trim().eq_ignore_ascii_case("host") || v.trim().to_ascii_lowercase().starts_with("container:")) => Que::Bloquear("construir con la red del equipo"),
        ("POST", ["build"]) if q.get("cgroupparent").is_some_and(|v| !v.is_empty()) => Que::Bloquear("construir con un cgroup propio"),
        ("POST", ["networks", "host", "connect"]) => Que::Bloquear("conectar a la red del equipo"),
        // BuildKit (`docker build`, `compose build`): sesión y control gRPC. Sin permisos inseguros en Docker solo dan
        // red del equipo al construir (que el núcleo ya tiene); con `security.insecure` darían root: se bloquean.
        (_, ["session" | "grpc"]) if buildkit_inseguro() => Que::Bloquear("BuildKit con permisos inseguros (security.insecure) activados en Docker"),
        (m, [p, ..]) if m != "GET" && m != "HEAD" && matches!(*p, "swarm" | "services" | "secrets" | "configs" | "nodes" | "tasks" | "plugins") => {
            Que::Bloquear("swarm y plugins no se usan desde Crewdeck")
        }
        _ => Que::Pasar,
    }
}

/// Consultas propias a Docker (otra conexión, `Connection: close`).
struct DockerReal;

impl Consultar for DockerReal {
    fn get(&self, ruta: &str) -> Option<Value> {
        if !ruta.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let mut s = UnixStream::connect(DOCKER_REAL).ok()?;
        let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
        s.write_all(format!("GET {ruta} HTTP/1.1\r\nHost: docker\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
        let mut r = BufReader::new(s);
        let c = leer_cabecera(&mut r).ok()??;
        let estado: u16 = c.primera.split(' ').nth(1)?.parse().ok()?;
        let cuerpo = leer_cuerpo(&mut r, cuerpo_de(&c, false).ok()?).ok()?;
        (estado == 200).then(|| serde_json::from_slice(&cuerpo).ok()).flatten()
    }
}

/// Lo que hay que hacer con una petición revisada.
enum Decision {
    Reenviar(Option<Vec<u8>>),
    Rechazar(u16, String),
}

fn revisar_peticion(que: &Que, cuerpo: &[u8], q: &HashMap<String, String>, alcance: Option<&str>) -> Decision {
    let leer = || serde_json::from_slice::<Value>(if cuerpo.is_empty() { b"{}" } else { cuerpo });
    let ctx = || Contexto::del_sistema(&estado().datos);
    match que {
        Que::Crear => {
            let Ok(mut v) = leer() else { return Decision::Rechazar(400, "cuerpo no válido".into()) };
            let nombre = q.get("name").map(|s| s.as_str());
            let quien = format!("{} ({})", nombre.unwrap_or("sin nombre"), texto(campo(&v, "Image")));
            // Las etiquetas de proyecto que trae la imagen no cuentan (las pone quien crea: compose o el portero).
            vigilado::tapar_heredadas(&mut v, &DockerReal);
            // Por el socket de un proyecto (Docker vigilado): su etiqueta y nada de lo de otros, antes de lo de siempre.
            if let Some(p) = alcance {
                if !claves_sanas(&v, 0) {
                    return Decision::Rechazar(400, "cuerpo no válido".into());
                }
                if let Err(m) = vigilado::preparar_crear(&mut v, p) {
                    vigilado::anotar(p, format!("crear {quien}: {m}"), true);
                    return Decision::Rechazar(403, format!("no se permite: {m}"));
                }
            }
            let proyecto = vigilado::proyecto_de(campo(&v, "Labels"));
            let c = ctx().para(nombre).del_proyecto(proyecto.as_deref());
            if let (Some(p), Some(_)) = (proyecto.as_deref(), c.socket_proyecto.as_ref()) {
                vigilado::sustituir_socket(&mut v, p);
            }
            let r = revisar_crear(&mut v, &c, &DockerReal);
            let carpetas = || match alcance {
                Some(p) if r.prohibidos.is_empty() => vigilado::revisar_carpetas(&v, p, &c).map_err(|m| format!("no se permite: {m}")),
                _ => Ok(()),
            };
            match carpetas().and_then(|_| decidir_crear(&v, nombre, &r, &DockerReal)).and_then(|_| anclar_montajes(&mut v)) {
                Ok(()) => {
                    if let Some(p) = alcance {
                        vigilado::anotar(p, format!("crea el contenedor {quien}"), false);
                    }
                    Decision::Reenviar(Some(v.to_string().into_bytes()))
                }
                Err(m) if m.starts_with(SIN_IMAGEN) => Decision::Rechazar(404, format!("No such image: {}", &m[SIN_IMAGEN.len()..])),
                Err(m) => {
                    eprintln!("Portero de Docker: rechazado crear {}: {m}", nombre.unwrap_or("?"));
                    if let Some(p) = alcance {
                        vigilado::anotar(p, format!("crear {quien}: {m}"), true);
                    }
                    Decision::Rechazar(403, m)
                }
            }
        }
        Que::Update => {
            let Ok(v) = leer() else { return Decision::Rechazar(400, "cuerpo no válido".into()) };
            let r = revisar_update(&v);
            if r.prohibidos.is_empty() { Decision::Reenviar(None) } else { Decision::Rechazar(403, format!("no se permite: {}", r.prohibidos.join("; "))) }
        }
        Que::Volumen => {
            let Ok(mut v) = leer() else { return Decision::Rechazar(400, "cuerpo no válido".into()) };
            if let Some(p) = alcance {
                if let Err(m) = vigilado::preparar_otro(&mut v, p, false) {
                    vigilado::anotar(p, format!("crear un volumen: {m}"), true);
                    return Decision::Rechazar(403, format!("no se permite: {m}"));
                }
            }
            let r = revisar_volumen(&mut v, &ctx());
            if let Some(p) = alcance {
                // Tras la revisión normal (rutas ya reales): opciones solo de tmpfs o carpetas del proyecto.
                if let Err(m) = vigilado::revisar_opciones(texto(campo(&v, "Name")), campo(&v, "DriverOpts"), p, &ctx()) {
                    vigilado::anotar(p, format!("crear un volumen: {m}"), true);
                    return Decision::Rechazar(403, format!("no se permite: {m}"));
                }
                vigilado::anotar(p, format!("crea el volumen {}", texto(campo(&v, "Name"))), false);
            }
            if !r.prohibidos.is_empty() || !r.especiales.is_empty() {
                let mut m: Vec<String> = r.prohibidos;
                m.extend(r.especiales.into_iter().map(|e| e.texto));
                return Decision::Rechazar(403, format!("no se permite: {}", m.join("; ")));
            }
            if let Some(&(uid, gid)) = QUIEN.get() {
                let mut g = estado();
                if let Some(o) = campo_mut(&mut v, "DriverOpts") {
                    if let Err(m) = anclar_volumen(&mut g, o, uid, gid) {
                        return Decision::Rechazar(403, m);
                    }
                }
            }
            Decision::Reenviar(Some(v.to_string().into_bytes()))
        }
        Que::Exec(id) | Que::SiNoGrave(id) => {
            if let Que::Exec(_) = que {
                let Ok(v) = leer() else { return Decision::Rechazar(400, "cuerpo no válido".into()) };
                if !claves_sanas(&v, 0) {
                    return Decision::Rechazar(400, "cuerpo no válido".into());
                }
                if campo(&v, "Privileged").as_bool() == Some(true) {
                    return Decision::Rechazar(403, "exec privilegiado no se permite".into());
                }
            }
            if !nombre_valido(id) {
                return Decision::Rechazar(400, "contenedor no válido".into());
            }
            let Some((c, r, integ)) = contenedor_existente(id, &DockerReal, &ctx()) else {
                return Decision::Rechazar(404, format!("no se encuentra el contenedor {id}"));
            };
            let graves: Vec<String> = r.especiales.iter().filter(|e| e.grave).map(|e| e.texto.clone()).collect();
            if let Some(p) = alcance {
                vigilado::anotar(p, format!("{} {id}", if matches!(que, Que::Exec(_)) { "ejecuta una orden en" } else { "copia o se conecta dentro de" }), false);
            }
            if !graves.is_empty() && !integ && !ventana_abierta(&c) {
                return Decision::Rechazar(403, format!("{} tiene permisos que dan control del equipo ({}): entrar o copiar dentro necesita autorización", texto(campo(&c, "Name")).trim_start_matches('/'), graves.join(", ")));
            }
            Decision::Reenviar(None)
        }
        Que::Arrancar(id) => {
            if !nombre_valido(id) {
                return Decision::Rechazar(400, "contenedor no válido".into());
            }
            if let Some(p) = alcance {
                vigilado::anotar(p, format!("arranca {id}"), false);
            }
            if let Some(c) = DockerReal.get(&format!("/containers/{id}/json")) {
                if let Err(m) = revisar_arranque(&c, &ctx(), &DockerReal).and_then(|extra| refrescar_anclas(&c, &extra)) {
                    eprintln!("Portero de Docker: no arranca {id}: {m}");
                    return Decision::Rechazar(403, m);
                }
            }
            Decision::Reenviar(None)
        }
        Que::Bloquear(m) => Decision::Rechazar(403, format!("no se permite: {m}")),
        Que::Pasar => Decision::Reenviar(None),
    }
}

/// Escribe la cabecera de la petición sin las de longitud (se ponen las nuevas).
fn escribir_peticion<W: Write>(w: &mut W, c: &Cabecera, cuerpo: Cuerpo) -> std::io::Result<()> {
    let mut s = String::with_capacity(512);
    s.push_str(&c.primera);
    s.push_str("\r\n");
    for (k, v) in &c.campos {
        if ["content-length", "transfer-encoding", "expect"].iter().any(|x| k.eq_ignore_ascii_case(x)) {
            continue;
        }
        s.push_str(&format!("{k}: {v}\r\n"));
    }
    match cuerpo {
        Cuerpo::Largo(n) => s.push_str(&format!("Content-Length: {n}\r\n")),
        Cuerpo::Troceado => s.push_str("Transfer-Encoding: chunked\r\n"),
        _ => {}
    }
    s.push_str("\r\n");
    w.write_all(s.as_bytes())
}

fn conexion(cliente: UnixStream, pid: i32, alcance: Option<&str>) -> Result<(), String> {
    let docker = match UnixStream::connect(DOCKER_REAL) {
        Ok(d) => d,
        Err(e) => {
            let mut c = cliente;
            let _ = responder(&mut c, 503, "Docker no está en marcha");
            return Err(e.to_string());
        }
    };
    let mut cr = BufReader::with_capacity(64 * 1024, cliente.try_clone().map_err(|e| e.to_string())?);
    let mut cw = cliente;
    let mut dr = BufReader::with_capacity(64 * 1024, docker.try_clone().map_err(|e| e.to_string())?);
    let mut dw = docker;
    loop {
        let _ = cw.set_read_timeout(Some(Duration::from_secs(300)));
        let pet = match leer_cabecera(&mut cr) {
            Ok(Some(p)) => p,
            Ok(None) => return Ok(()),
            Err(m) => {
                let _ = responder(&mut cw, 400, &m);
                return Err(m);
            }
        };
        let _ = cw.set_read_timeout(None);
        let partes: Vec<&str> = pet.primera.split(' ').collect();
        let (metodo, objetivo) = match partes.as_slice() {
            [m, o, v] if token_valido(m) && (*v == "HTTP/1.1" || *v == "HTTP/1.0") && o.starts_with('/') => (m.to_string(), o.to_string()),
            _ => {
                let _ = responder(&mut cw, 400, "petición no válida");
                return Err("petición no válida".into());
            }
        };
        let modo = match cuerpo_de(&pet, true) {
            Ok(m) => m,
            Err(m) => {
                let _ = responder(&mut cw, 400, &m);
                return Err(m);
            }
        };
        if pet.valor("expect").is_some_and(|e| e.eq_ignore_ascii_case("100-continue")) {
            cw.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").map_err(|e| e.to_string())?;
        }
        let Some((t, q, orig)) = tramos(&objetivo) else {
            let _ = responder(&mut cw, 400, "ruta no válida");
            return Err("ruta no válida".into());
        };
        // Go mezcla en los parámetros un cuerpo de formulario (y le da prioridad): la API de Docker no los usa nunca.
        if cuerpo_de_formulario(&pet) {
            let _ = responder(&mut cw, 400, "cuerpo de formulario no admitido");
            return Err("formulario".into());
        }
        let que = clasificar(&metodo.to_ascii_uppercase(), &t, &q, &orig);
        // Docker vigilado: lista blanca de lo que puede pedir el proyecto, y qué hay que revisar o filtrar.
        let mut lista: Option<vigilado::Lista> = None;
        let mut con_cuerpo = false;
        if let Some(p) = alcance {
            let consulta = objetivo.split_once('?').map(|x| x.1).unwrap_or("");
            match vigilado::permiso(&metodo.to_ascii_uppercase(), &t, &q, &orig, consulta, p) {
                vigilado::Permiso::No(m) => {
                    vigilado::anotar(p, format!("{} /{}: {m}", metodo.to_ascii_uppercase(), t.join("/")), true);
                    let _ = responder(&mut cw, 403, &format!("Docker vigilado: {m}"));
                    return Ok(());
                }
                vigilado::Permiso::Si => {
                    let s: Vec<&str> = t.iter().map(|x| x.as_str()).collect();
                    let acc = match (metodo.to_ascii_uppercase().as_str(), s.as_slice()) {
                        ("POST", ["containers", id, a]) if matches!(*a, "stop" | "restart" | "kill" | "pause" | "update" | "rename") => Some(format!("{a} {id}")),
                        ("DELETE", ["containers" | "volumes" | "networks", id]) => Some(format!("borra {}", id)),
                        ("POST", ["images", "create"]) => Some(format!("baja la imagen {}", q.get("fromimage").or_else(|| q.get("repo")).map(|x| x.as_str()).unwrap_or("?"))),
                        ("POST", ["build"]) => Some("construye una imagen".to_string()),
                        ("POST", ["images", .., "tag"]) => Some(format!("etiqueta una imagen como {}", q.get("repo").map(|x| x.as_str()).unwrap_or("?"))),
                        _ => None,
                    };
                    if let Some(a) = acc {
                        vigilado::anotar(p, a, false);
                    }
                }
                vigilado::Permiso::Cuerpo => con_cuerpo = true,
                vigilado::Permiso::Lista(l) => lista = Some(l),
            }
        }
        let es_head = metodo.eq_ignore_ascii_case("HEAD");
        let hijack = matches!((metodo.as_str(), t.iter().map(|x| x.as_str()).collect::<Vec<_>>().as_slice()), ("POST", ["containers", _, "attach"]) | ("POST", ["exec", _, "start"]) | ("GET", ["containers", _, "attach", "ws"]) | ("POST", ["session"]) | ("POST", ["grpc"]));
        if que == Que::Pasar && con_cuerpo {
            // Docker vigilado: crear una red o conectar a una (el resto con cuerpo ya pasa por `revisar_peticion`).
            let p = alcance.unwrap_or("");
            let cuerpo = match leer_cuerpo(&mut cr, modo) {
                Ok(c) => c,
                Err(m) => {
                    let _ = responder(&mut cw, 413, &m);
                    return Err(m);
                }
            };
            let mut v: Value = match serde_json::from_slice(if cuerpo.is_empty() { b"{}" } else { &cuerpo }) {
                Ok(v) if claves_sanas(&v, 0) => v,
                _ => {
                    responder(&mut cw, 400, "cuerpo no válido").map_err(|e| e.to_string())?;
                    continue;
                }
            };
            let crear = t.last().map(|x| x.as_str()) == Some("create");
            let r = if crear { vigilado::preparar_otro(&mut v, p, true) } else { vigilado::revisar_conectar(&v, p) };
            if let Err(m) = r {
                vigilado::anotar(p, format!("/{}: {m}", t.join("/")), true);
                responder(&mut cw, 403, &format!("Docker vigilado: no se permite: {m}")).map_err(|e| e.to_string())?;
                continue;
            }
            vigilado::anotar(p, if crear { format!("crea la red {}", texto(campo(&v, "Name"))) } else { format!("{} {}", t.join(" "), texto(campo(&v, "Container"))) }, false);
            let b = v.to_string().into_bytes();
            escribir_peticion(&mut dw, &pet, Cuerpo::Largo(b.len() as u64)).map_err(|e| e.to_string())?;
            dw.write_all(&b).map_err(|e| e.to_string())?;
        } else if que == Que::Pasar {
            escribir_peticion(&mut dw, &pet, modo).map_err(|e| e.to_string())?;
            pasar_cuerpo(&mut cr, &mut dw, modo)?;
        } else {
            let cuerpo = match leer_cuerpo(&mut cr, modo) {
                Ok(c) => c,
                Err(m) => {
                    let _ = responder(&mut cw, 413, &m);
                    return Err(m);
                }
            };
            match revisar_peticion(&que, &cuerpo, &q, alcance) {
                Decision::Rechazar(e, m) => {
                    responder(&mut cw, e, &m).map_err(|e| e.to_string())?;
                    continue;
                }
                Decision::Reenviar(nuevo) => {
                    let b = nuevo.unwrap_or(cuerpo);
                    escribir_peticion(&mut dw, &pet, if b.is_empty() && modo == Cuerpo::Nada { Cuerpo::Nada } else { Cuerpo::Largo(b.len() as u64) }).map_err(|e| e.to_string())?;
                    dw.write_all(&b).map_err(|e| e.to_string())?;
                }
            }
        }
        // Respuesta (las 1xx que no sean 101 se pasan y se sigue leyendo).
        let resp = loop {
            let r = leer_cabecera(&mut dr)?.ok_or("Docker cerró la conexión")?;
            let codigo: u16 = r.primera.split(' ').nth(1).and_then(|x| x.parse().ok()).ok_or("respuesta no válida")?;
            if (100..200).contains(&codigo) && codigo != 101 {
                continue;
            }
            break r;
        };
        let codigo: u16 = resp.primera.split(' ').nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
        // Docker vigilado: las listas (contenedores, volúmenes, redes) salen solo con lo del proyecto.
        if let (Some(l), 200, false) = (&lista, codigo, es_head) {
            let modo_r = cuerpo_de(&resp, false)?;
            let b = leer_cuerpo(&mut dr, modo_r)?;
            let f = vigilado::filtrar(l, &b, alcance.unwrap_or(""));
            let mut cab = format!("{}\r\n", resp.primera);
            for (k, v) in &resp.campos {
                if !k.eq_ignore_ascii_case("content-length") && !k.eq_ignore_ascii_case("transfer-encoding") {
                    cab.push_str(&format!("{k}: {v}\r\n"));
                }
            }
            cab.push_str(&format!("Content-Length: {}\r\n\r\n", f.len()));
            cw.write_all(cab.as_bytes()).map_err(|e| e.to_string())?;
            cw.write_all(&f).map_err(|e| e.to_string())?;
            if modo_r == Cuerpo::HastaCerrar || resp.valor("connection").is_some_and(|v| v.eq_ignore_ascii_case("close")) {
                let _ = cw.shutdown(std::net::Shutdown::Both);
                return Ok(());
            }
            continue;
        }
        let mut cab = String::new();
        cab.push_str(&resp.primera);
        cab.push_str("\r\n");
        for (k, v) in &resp.campos {
            cab.push_str(&format!("{k}: {v}\r\n"));
        }
        cab.push_str("\r\n");
        cw.write_all(cab.as_bytes()).map_err(|e| e.to_string())?;
        let tipo = resp.valor("content-type").unwrap_or("").to_ascii_lowercase();
        let crudo = codigo == 101 || (hijack && codigo == 200 && tipo.starts_with("application/vnd.docker.") && resp.valor("content-length").is_none() && resp.valor("transfer-encoding").is_none());
        if crudo {
            // A partir de aquí es un flujo en los dos sentidos (terminal, attach, BuildKit).
            empalmar(cr, cw, dr, dw);
            return Ok(());
        }
        let modo_r = if es_head || codigo == 204 || codigo == 304 { Cuerpo::Nada } else { cuerpo_de(&resp, false)? };
        let registrar = codigo == 201 && matches!(que, Que::Crear | Que::Exec(_)) && matches!(modo_r, Cuerpo::Largo(_) | Cuerpo::Troceado);
        if registrar {
            // Respuesta pequeña (el id): se lee entera, se registra y se pasa con el mismo formato.
            let b = leer_cuerpo(&mut dr, modo_r)?;
            if crate::quien::es_nucleo(pid) {
                let id = serde_json::from_slice::<Value>(&b).ok().and_then(|v| v["Id"].as_str().map(String::from)).unwrap_or_default();
                match &que {
                    Que::Crear => {
                        if let Some(n) = q.get("name").and_then(|x| agente_de_nombre(x)) {
                            crate::quien::registrar_contenedor(&id, n);
                        }
                    }
                    Que::Exec(c) => crate::quien::registrar_exec(&id, c),
                    _ => {}
                }
            }
            if modo_r == Cuerpo::Troceado {
                if !b.is_empty() {
                    cw.write_all(format!("{:x}\r\n", b.len()).as_bytes()).map_err(|e| e.to_string())?;
                    cw.write_all(&b).map_err(|e| e.to_string())?;
                    cw.write_all(b"\r\n").map_err(|e| e.to_string())?;
                }
                cw.write_all(b"0\r\n\r\n").map_err(|e| e.to_string())?;
            } else {
                cw.write_all(&b).map_err(|e| e.to_string())?;
            }
        } else {
            pasar_cuerpo(&mut dr, &mut cw, modo_r)?;
        }
        if modo_r == Cuerpo::HastaCerrar || resp.valor("connection").is_some_and(|v| v.eq_ignore_ascii_case("close")) {
            let _ = cw.shutdown(std::net::Shutdown::Both);
            return Ok(());
        }
    }
}

fn empalmar(mut cr: BufReader<UnixStream>, mut cw: UnixStream, mut dr: BufReader<UnixStream>, mut dw: UnixStream) {
    let (c2, d2) = (cw.try_clone(), dw.try_clone());
    let ida = std::thread::spawn(move || {
        let _ = std::io::copy(&mut cr, &mut dw);
        let _ = dw.shutdown(std::net::Shutdown::Write);
    });
    let _ = std::io::copy(&mut dr, &mut cw);
    let _ = cw.shutdown(std::net::Shutdown::Both);
    if let Ok(d) = d2 {
        let _ = d.shutdown(std::net::Shutdown::Both);
    }
    drop(c2);
    let _ = ida.join();
}

// =====================================================================================================================
// Pruebas
// =====================================================================================================================

#[cfg(test)]
mod pruebas {
    use super::*;

    struct Falso(HashMap<String, Value>);
    impl Consultar for Falso {
        fn get(&self, ruta: &str) -> Option<Value> {
            self.0.get(ruta).cloned()
        }
    }

    fn ctx(dir: &Path) -> Contexto {
        Contexto::con(dir.join("datos").to_str().unwrap(), &[dir.join("registrada").to_string_lossy().to_string()])
    }

    fn preparar() -> PathBuf {
        let d = std::env::temp_dir().join(format!("portero-{}-{}", std::process::id(), rand::random::<u32>()));
        for x in ["datos/memoria", "datos/secretos", "datos/compose/app/config", "registrada/sub", "otra"] {
            std::fs::create_dir_all(d.join(x)).unwrap();
        }
        std::os::unix::fs::symlink("/usr/share", d.join("datos/compose/app/enlace")).unwrap();
        std::os::unix::fs::symlink(d.join("datos"), d.join("registrada/datos")).unwrap();
        d
    }

    fn crear(hc: Value) -> Value {
        json!({ "Image": "nginx:1", "HostConfig": hc })
    }

    fn revisar(d: &Path, mut v: Value) -> (Revision, Value) {
        let r = revisar_crear(&mut v, &ctx(d), &Falso(HashMap::new()));
        (r, v)
    }

    #[test]
    fn agente_normal_pasa() {
        let d = preparar();
        let m = d.join("datos/memoria").to_string_lossy().to_string();
        let (r, _) = revisar(&d, crear(json!({
            "Binds": ["crewdeck-agente-1:/home/agente"], "CapDrop": ["ALL"], "SecurityOpt": ["no-new-privileges"], "Memory": 2147483648u64,
            "Mounts": [{ "Type": "bind", "Source": m, "Target": "/memoria" }, { "Type": "bind", "Source": d.join("registrada/sub").to_string_lossy(), "Target": "/carpetas/x", "ReadOnly": true }],
            "GroupAdd": ["100"], "RestartPolicy": { "Name": "unless-stopped" }, "PidsLimit": 512,
        })));
        assert!(r.prohibidos.is_empty() && r.especiales.is_empty(), "{r:?}");
    }

    #[test]
    fn privilegios_y_compania() {
        let d = preparar();
        let (r, _) = revisar(&d, crear(json!({ "Privileged": true, "CapAdd": ["CHOWN", "cap_sys_admin"], "PidMode": "host", "NetworkMode": "HOST", "SecurityOpt": ["seccomp=unconfined"], "Devices": [{ "PathOnHost": "/dev/sda" }], "DeviceRequests": [{ "Driver": "nvidia" }] })));
        let t: Vec<&str> = r.especiales.iter().map(|e| e.texto.as_str()).collect();
        assert!(t.iter().any(|x| x.contains("privilegiado")) && t.contains(&"capacidad SYS_ADMIN") && !t.contains(&"capacidad CHOWN"), "{t:?}");
        assert!(t.iter().any(|x| x.contains("pid: host")) && t.contains(&"red del equipo") && t.iter().any(|x| x.contains("seccomp")) && t.contains(&"dispositivo /dev/sda") && t.iter().any(|x| x.starts_with("GPU")));
        // Mayúsculas distintas en las claves: Docker las acepta, el portero también las ve.
        let (r, _) = revisar(&d, json!({ "image": "x", "hostconfig": { "privileged": true } }));
        assert!(r.especiales.iter().any(|e| e.texto.contains("privilegiado")));
        // Dos veces la misma clave con otras mayúsculas o claves no ASCII: fuera.
        let (r, _) = revisar(&d, json!({ "Image": "x", "HostConfig": { "Privileged": false, "privileged": true } }));
        assert!(!r.prohibidos.is_empty());
        let (r, _) = revisar(&d, json!({ "Image": "x", "HostConfig": { "Bindſ": ["/:/h"] } }));
        assert!(!r.prohibidos.is_empty());
        // HostConfig arriba (compatibilidad de Docker): fuera.
        let (r, _) = revisar(&d, json!({ "Image": "x", "Privileged": true }));
        assert!(!r.prohibidos.is_empty());
    }

    #[test]
    fn carpetas() {
        let d = preparar();
        for b in ["/:/h", "/var/run/docker.sock:/s", "/run/docker.sock:/s", "/var/lib:/x"] {
            let (r, _) = revisar(&d, crear(json!({ "Binds": [b] })));
            assert!(!r.prohibidos.is_empty(), "{b}");
        }
        let datos = d.join("datos").to_string_lossy().to_string();
        for b in [format!("{datos}:/x"), format!("{datos}/secretos:/x"), format!("{datos}/memoria/../secretos:/x"), format!("{}/registrada/datos/secretos:/x", d.display()), format!("{datos}/no-existe/../secretos:/x")] {
            let (r, _) = revisar(&d, crear(json!({ "Binds": [b.clone()] })));
            assert!(!r.prohibidos.is_empty(), "{b}");
        }
        // Enlace dentro de compose/<app> que lleva a /etc: especial (fuera de la lista), con la ruta real.
        let (r, v) = revisar(&d, crear(json!({ "Binds": [format!("{datos}/compose/app/enlace:/x:rw")] })));
        assert!(r.prohibidos.is_empty() && r.especiales.iter().any(|e| e.texto.starts_with("carpeta del equipo /usr/share")), "{r:?}");
        assert_eq!(v["HostConfig"]["Binds"][0], "/usr/share:/x:rw");
        // /etc entero lleva /etc/crewdeck (claves): nunca.
        let (r, _) = revisar(&d, crear(json!({ "Binds": ["/etc:/e:ro"] })));
        assert!(!r.prohibidos.is_empty());
        // Lo de compose/<app> y lo que aún no existe dentro: libre, reescrito.
        let (r, v) = revisar(&d, crear(json!({ "Binds": [format!("{datos}/compose/app/config/nueva:/c")] })));
        assert!(r.especiales.is_empty() && r.prohibidos.is_empty());
        assert!(v["HostConfig"]["Binds"][0].as_str().unwrap().ends_with("/compose/app/config/nueva:/c"));
        // Fuera de la lista: especial. /etc/localtime en solo lectura: libre.
        let (r, _) = revisar(&d, crear(json!({ "Binds": [format!("{}/otra:/o", d.display()), "/etc/localtime:/etc/localtime:ro"] })));
        assert_eq!(r.especiales.len(), 1, "{r:?}");
        let (r, _) = revisar(&d, crear(json!({ "Mounts": [{ "Type": "bind", "Source": "/", "Target": "/h" }] })));
        assert!(!r.prohibidos.is_empty());
    }

    #[test]
    fn cuenta_del_agente_solo_en_su_contenedor() {
        let d = preparar();
        for x in ["datos/secretos/agentes/3", "datos/secretos/agentes/4"] {
            std::fs::create_dir_all(d.join(x)).unwrap();
        }
        assert_eq!(agente_de_nombre("/crewdeck-agente-3"), Some(3));
        assert_eq!(agente_de_nombre("crewdeck-agente-03"), None);
        assert_eq!(agente_de_nombre("crewdeck-agente-3x"), None);
        assert_eq!(agente_de_nombre("otro"), None);
        let datos = d.join("datos").to_string_lossy().to_string();
        let monta = |nombre: Option<&str>, src: String| {
            let mut v = crear(json!({ "Mounts": [{ "Type": "bind", "Source": src, "Target": "/home/agente/.crewdeck-cuenta" }] }));
            revisar_crear(&mut v, &ctx(&d).para(nombre), &Falso(HashMap::new()))
        };
        // Su cuenta, en su contenedor: pasa sin pedir nada.
        let r = monta(Some("crewdeck-agente-3"), format!("{datos}/secretos/agentes/3"));
        assert!(r.prohibidos.is_empty() && r.especiales.is_empty(), "{r:?}");
        // La de otro agente, la carpeta de todas, secretos entero o un truco con «..»: nunca.
        for src in [format!("{datos}/secretos/agentes/4"), format!("{datos}/secretos/agentes"), format!("{datos}/secretos"), format!("{datos}/secretos/agentes/3/../4")] {
            assert!(!monta(Some("crewdeck-agente-3"), src.clone()).prohibidos.is_empty(), "{src}");
        }
        // Otro contenedor (o sin nombre) no puede montar ninguna cuenta.
        assert!(!monta(Some("app-cualquiera"), format!("{datos}/secretos/agentes/3")).prohibidos.is_empty());
        assert!(!monta(None, format!("{datos}/secretos/agentes/3")).prohibidos.is_empty());
        // El proxy de salida de los agentes monta su carpeta salida/; nadie más, y él nada más de los datos.
        std::fs::create_dir_all(d.join("datos/salida")).unwrap();
        let r = monta(Some("/crewdeck-salida"), format!("{datos}/salida"));
        assert!(r.prohibidos.is_empty(), "{r:?}");
        for n in [Some("app-cualquiera"), Some("crewdeck-agente-3"), None] {
            assert!(!monta(n, format!("{datos}/salida")).prohibidos.is_empty(), "{n:?}");
        }
        assert!(!monta(Some("crewdeck-salida"), format!("{datos}/secretos")).prohibidos.is_empty());
    }

    #[test]
    fn volumenes() {
        let d = preparar();
        let c = ctx(&d);
        let r = revisar_volumen(&mut json!({ "Name": "v", "DriverOpts": { "type": "none", "o": "bind", "device": "/" } }), &c);
        assert!(!r.prohibidos.is_empty());
        let r = revisar_volumen(&mut json!({ "Name": "v", "DriverOpts": { "type": "ext4", "device": "/dev/sda1" } }), &c);
        assert!(!r.especiales.is_empty());
        let r = revisar_volumen(&mut json!({ "Name": "v", "Driver": "otro" }), &c);
        assert!(!r.especiales.is_empty());
        let r = revisar_volumen(&mut json!({ "Name": "v" }), &c);
        assert!(r.especiales.is_empty() && r.prohibidos.is_empty());
        let r = revisar_volumen(&mut json!({ "Name": "v", "DriverOpts": { "type": "nfs", "o": "addr=10.0.0.2,rw", "device": ":/exp" } }), &c);
        assert!(r.especiales.is_empty() && r.prohibidos.is_empty());
        // Volumen con nombre que ya existe y monta /: lo mismo que montar /.
        let q = Falso(HashMap::from([("/volumes/malo".to_string(), json!({ "Driver": "local", "Options": { "type": "none", "o": "bind", "device": "/usr/share" } }))]));
        let mut v = crear(json!({ "Binds": ["malo:/x"] }));
        let r = revisar_crear(&mut v, &c, &q);
        assert!(!r.especiales.is_empty());
        let mut v = crear(json!({ "Mounts": [{ "Type": "volume", "Source": "nuevo", "Target": "/x", "VolumeOptions": { "DriverConfig": { "Name": "local", "Options": { "type": "none", "o": "bind", "device": "/" } } } }] }));
        let r = revisar_crear(&mut v, &c, &q);
        assert!(!r.prohibidos.is_empty());
    }

    #[test]
    fn rutas_de_la_api() {
        let (t, q, o) = tramos("/v1.43/Containers/create?name=x%2Dy").unwrap();
        assert_eq!(t, vec!["containers", "create"]);
        assert_eq!(q["name"], "x-y");
        assert_eq!(clasificar("POST", &t, &q, &o), Que::Crear);
        let (t, q, o) = tramos("/containers/cre%61te").unwrap();
        assert_eq!(clasificar("POST", &t, &q, &o), Que::Crear);
        let (t, q, o) = tramos("/v1.47/containers/MiApp/exec").unwrap();
        assert_eq!(clasificar("POST", &t, &q, &o), Que::Exec("MiApp".into()));
        let (t, q, o) = tramos("/build?networkmode=host").unwrap();
        assert!(matches!(clasificar("POST", &t, &q, &o), Que::Bloquear(_)));
        let (t, q, o) = tramos("/build?cgroupparent=/x").unwrap();
        assert!(matches!(clasificar("POST", &t, &q, &o), Que::Bloquear(_)));
        // Varias etiquetas al construir (t repetido, igual): se admite.
        assert!(tramos("/build?t=a&t=b").is_some());
        assert!(tramos("/v1.43/containers/../create").is_none() && tramos("/a//b").is_none() && tramos("/a/%2e%2e/b").is_none() && tramos("/a%2fb").is_none());
        let (t, q, o) = tramos("/v1.47/plugins/pull?remote=x").unwrap();
        assert!(matches!(clasificar("POST", &t, &q, &o), Que::Bloquear(_)));
        let (t, q, o) = tramos("/swarm/init").unwrap();
        assert!(matches!(clasificar("POST", &t, &q, &o), Que::Bloquear(_)));
        let (t, q, o) = tramos("/containers/json?all=1").unwrap();
        assert_eq!(clasificar("GET", &t, &q, &o), Que::Pasar);
    }

    #[test]
    fn http_estricto() {
        let mut r = std::io::Cursor::new(b"POST /x HTTP/1.1\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec());
        let c = leer_cabecera(&mut r).unwrap().unwrap();
        assert!(cuerpo_de(&c, true).is_err());
        let mut r = std::io::Cursor::new(b"POST /x HTTP/1.1\r\nX: a\r\n b\r\n\r\n".to_vec());
        assert!(leer_cabecera(&mut r).is_err());
        let mut r = std::io::Cursor::new(b"POST /x HTTP/1.1\nX: a\n\n".to_vec());
        assert!(leer_cabecera(&mut r).is_err());
        let mut r = std::io::Cursor::new(b"4\r\nhola\r\n3;x=1\r\n123\r\n0\r\nT: 1\r\n\r\nRESTO".to_vec());
        assert_eq!(leer_cuerpo(&mut r, Cuerpo::Troceado).unwrap(), b"hola123");
        let mut resto = String::new();
        r.read_to_string(&mut resto).unwrap();
        assert_eq!(resto, "RESTO");
        let mut r = std::io::Cursor::new(b"4\r\nhola\r\n0\r\n\r\n".to_vec());
        let mut w = vec![];
        pasar_cuerpo(&mut r, &mut w, Cuerpo::Troceado).unwrap();
        assert_eq!(w, b"4\r\nhola\r\n0\r\n\r\n");
    }

    #[test]
    fn huellas_e_imagenes() {
        assert_eq!(repositorio("nginx:1.25"), "nginx");
        assert_eq!(repositorio("docker.io/library/nginx@sha256:abc"), "nginx");
        assert_eq!(repositorio("lscr.io/linuxserver/jellyfin:latest"), "lscr.io/linuxserver/jellyfin");
        assert_eq!(repositorio("registro:5000/a/b:2"), "registro:5000/a/b");
        let r = Revision { especiales: vec![Especial { texto: "dispositivo /dev/dri".into(), grave: false }], prohibidos: vec![] };
        let a = json!({ "Image": "jellyfin/jellyfin:10.9", "Env": ["B=2", "A=1"], "Labels": { "x": "1" } });
        let b = json!({ "Image": "jellyfin/jellyfin:10.10", "Env": ["A=1", "B=2"] });
        assert_eq!(huella(&a, &r), huella(&b, &r));
        let c = json!({ "Image": "jellyfin/jellyfin:10.10", "Env": ["A=1", "B=2"], "Cmd": ["sh", "-c", "x"] });
        assert_ne!(huella(&a, &r), huella(&c, &r));
        let g = json!({ "Image": "jellyfin/jellyfin:10.10", "Env": ["A=1", "B=2"], "HostConfig": { "GroupAdd": ["0"] } });
        assert_ne!(huella(&b, &r), huella(&g, &r), "GroupAdd entra en la huella");
        let m = json!({ "Image": "jellyfin/jellyfin:10.10", "Env": ["A=1", "B=2"], "HostConfig": { "Binds": ["/srv/x:/usr/bin"] } });
        assert_ne!(huella(&b, &r), huella(&m, &r));
        // Segunda auditoría: la imagen aprobada es su id exacto; el repositorio o los RepoDigests no bastan.
        let ap = json!({ "repo": "jellyfin/jellyfin", "registro": true, "id": "sha256:aaa" });
        assert!(imagen_coincide(&ap, &json!({ "Id": "sha256:aaa", "RepoDigests": ["jellyfin/jellyfin@sha256:1"] })));
        assert!(!imagen_coincide(&ap, &json!({ "Id": "sha256:otra", "RepoDigests": ["jellyfin/jellyfin@sha256:1"] })));
        assert!(!imagen_coincide(&json!({ "repo": "x", "registro": true }), &json!({ "Id": "", "RepoDigests": ["x@sha256:1"] })));
        // IA local: solo con la imagen del registro (su digest es el que da el registro) y GPU normal.
        let ollama = Revision { especiales: vec![Especial { texto: "GPU (todas)".into(), grave: false }], prohibidos: vec![] };
        let reg = Falso(HashMap::from([
            ("/distribution/ollama/ollama:0.5/json".to_string(), json!({ "Descriptor": { "digest": "sha256:bueno" } })),
            ("/images/ollama/ollama:0.5/json".to_string(), json!({ "Id": "sha256:i", "RepoDigests": ["ollama/ollama@sha256:bueno"] })),
            ("/distribution/ollama/ollama:0.6/json".to_string(), json!({ "Descriptor": { "digest": "sha256:bueno" } })),
            ("/images/ollama/ollama:0.6/json".to_string(), json!({ "Id": "sha256:local", "RepoDigests": ["ollama/ollama@sha256:hecha-en-casa"] })),
        ]));
        let gpu = |drv: &str| json!({ "DeviceRequests": [{ "Driver": drv, "Count": -1, "Capabilities": [["gpu"]] }] });
        assert!(integrado(Some("/crewdeck-ollama"), &json!({ "Image": "ollama/ollama:0.5", "HostConfig": gpu("") }), &ollama, &reg));
        assert!(integrado(Some("/crewdeck-ollama"), &json!({ "Image": "ollama/ollama:0.5", "HostConfig": gpu("nvidia") }), &ollama, &reg));
        assert!(!integrado(Some("crewdeck-ollama"), &json!({ "Image": "ollama/ollama:0.5", "HostConfig": gpu("cdi") }), &ollama, &reg), "CDI no es integrado");
        assert!(!integrado(Some("crewdeck-ollama"), &json!({ "Image": "ollama/ollama:0.6", "HostConfig": gpu("") }), &ollama, &reg), "imagen local con el mismo nombre");
        assert!(!integrado(Some("crewdeck-ollama"), &json!({ "Image": "ollama/ollama:0.7", "HostConfig": gpu("") }), &ollama, &reg), "sin registro, no");
        assert!(!integrado(Some("crewdeck-ollama"), &json!({ "Image": "malo/ollama" }), &ollama, &reg));
        let priv_ = Revision { especiales: vec![Especial { texto: "modo privilegiado".into(), grave: true }], prohibidos: vec![] };
        assert!(!integrado(Some("crewdeck-dlna"), &json!({ "Image": "crewdeck-dlna:1" }), &priv_, &reg));
        assert_eq!(rechazo("Error response from daemon: Crewdeck: x pide permisos especiales: red del equipo. Autorízalo. [crewdeck-portero]").unwrap().len(), 1);
    }

    /// Segunda auditoría: los parámetros de la URL se leen como Docker (BoolValue, mayúsculas, formularios).
    #[test]
    fn parametros_como_docker() {
        let attach = |u: &str| tramos(u).map(|(t, q, o)| clasificar("POST", &t, &q, &o));
        assert_eq!(attach("/containers/x/attach?stdin=on&stream=1"), Some(Que::SiNoGrave("x".into())));
        assert_eq!(attach("/containers/x/attach?stdin=2"), Some(Que::SiNoGrave("x".into())));
        assert_eq!(attach("/containers/x/attach?stdin=%201"), Some(Que::SiNoGrave("x".into())));
        assert_eq!(attach("/containers/x/attach?stdin=0&stream=1"), Some(Que::Pasar));
        assert_eq!(attach("/containers/x/attach?stdin=None"), Some(Que::Pasar));
        // Misma clave con otras mayúsculas (Go lee la de minúsculas), repetida o en mayúsculas: fuera.
        for u in ["/containers/x/attach?Stdin=0&stdin=1", "/containers/x/attach?stdin=0&stdin=1", "/containers/create?NAME=crewdeck-agente-3&name=otro", "/containers/create?NAME=crewdeck-agente-3", "/build?NetworkMode=bridge&networkmode=host", "/containers/x/attach?stdin=%ff", "/x?a=1&A=2"] {
            assert!(tramos(u).is_none(), "{u}");
        }
        // Un cuerpo de formulario (Go lo mezcla con prioridad en los parámetros): fuera.
        let cab = |ct: &str| Cabecera { primera: "POST /containers/x/attach HTTP/1.1".into(), campos: vec![("Content-Type".into(), ct.into())] };
        assert!(cuerpo_de_formulario(&cab("application/x-www-form-urlencoded")));
        assert!(cuerpo_de_formulario(&cab("Application/X-WWW-Form-Urlencoded; charset=utf-8")));
        assert!(cuerpo_de_formulario(&cab("multipart/form-data; boundary=x")));
        assert!(!cuerpo_de_formulario(&cab("application/json")));
        let dos = Cabecera { primera: "POST / HTTP/1.1".into(), campos: vec![("Content-Type".into(), "application/json".into()), ("content-type".into(), "application/json".into())] };
        assert!(cuerpo_de_formulario(&dos));
    }

    /// Segunda auditoría: volúmenes `local` con `o=bind` (los de CasaOS): se juzgan, se reescriben y no se usan si el
    /// núcleo puede cambiar su carpeta por un enlace sin ancla.
    #[test]
    fn volumenes_bind() {
        use std::os::unix::fs::MetadataExt;
        let d = preparar();
        let datos = d.join("datos").to_string_lossy().to_string();
        let mut c = ctx(&d);
        // volumes/create con una carpeta permitida: pasa y `device` queda con la ruta real.
        let mut v = json!({ "Name": "v", "Driver": "local", "DriverOpts": { "type": "none", "o": "bind", "device": format!("{datos}/compose/app/../app/config") } });
        let r = revisar_volumen(&mut v, &c);
        assert!(r.prohibidos.is_empty() && r.especiales.is_empty(), "{r:?}");
        assert_eq!(v["DriverOpts"]["device"], json!(format!("{datos}/compose/app/config")));
        // A secretos o a / (también por un enlace): nunca.
        for dev in [format!("{datos}/secretos"), "/".to_string(), format!("{}/registrada/datos/secretos", d.display())] {
            let mut v = json!({ "DriverOpts": { "type": "none", "o": "bind", "device": dev.clone() } });
            assert!(!revisar_volumen(&mut v, &c).prohibidos.is_empty(), "{dev}");
        }
        // Un volumen que ya existe y hace bind de una carpeta que el núcleo puede cambiar (sin ancla): no se usa.
        let yo = std::fs::metadata(&d).unwrap();
        c.quien = Some((yo.uid(), yo.gid()));
        let q = Falso(HashMap::from([
            ("/volumes/suelto".to_string(), json!({ "Driver": "local", "Options": { "type": "none", "o": "bind", "device": format!("{datos}/compose/app/config") } })),
            ("/volumes/anclado".to_string(), json!({ "Driver": "local", "Options": { "type": "none", "o": "bind", "device": format!("{ANCLAS}/abc") } })),
        ]));
        c.anclas.insert(Path::new(ANCLAS).join("abc"), d.join("datos/compose/app/config"));
        let mut cu = crear(json!({ "Binds": ["suelto:/c"] }));
        let r = revisar_crear(&mut cu, &c, &q);
        assert!(r.prohibidos.iter().any(|x| x.contains("no está anclada")), "{r:?}");
        let mut cu = crear(json!({ "Mounts": [{ "Type": "volume", "Source": "suelto", "Target": "/c" }] }));
        assert!(!revisar_crear(&mut cu, &c, &q).prohibidos.is_empty());
        let mut cu = crear(json!({ "Binds": ["anclado:/c"] }));
        let r = revisar_crear(&mut cu, &c, &q);
        assert!(r.prohibidos.is_empty() && r.especiales.is_empty(), "{r:?}");
        // Al arrancar: un volumen suelto no arranca; uno anclado sí (y devuelve su ancla para refrescarla).
        let cont = |n: &str| json!({ "Mounts": [{ "Type": "volume", "Name": n, "Source": format!("/var/lib/docker/volumes/{n}/_data") }] });
        assert!(revisar_arranque(&cont("suelto"), &c, &q).is_err());
        assert_eq!(revisar_arranque(&cont("anclado"), &c, &q).unwrap(), vec![format!("{ANCLAS}/abc")]);
        // Sin quien (sin ayudante) y la carpeta cambiada por un enlace que sale de lo permitido: tampoco arranca.
        let q2 = Falso(HashMap::from([("/volumes/enlace".to_string(), json!({ "Driver": "local", "Options": { "type": "none", "o": "bind", "device": format!("{datos}/compose/app/enlace") } }))]));
        c.quien = None;
        assert!(revisar_arranque(&cont("enlace"), &c, &q2).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn boveda_guardia_y_campos_raros() {
        let d = preparar();
        for b in ["/var/lib/crewdeck-boveda:/b:ro", "/var/lib/crewdeck-boveda/boveda.img:/b:ro", "/var/lib/crewdeck-guardia:/g:ro", "/run/crewdeck-guardia:/g:ro", "/dev/mapper/crewdeck-boveda:/dev/x"] {
            let (r, _) = revisar(&d, crear(json!({ "Binds": [b] })));
            assert!(!r.prohibidos.is_empty(), "{b}");
        }
        let (r, _) = revisar(&d, crear(json!({ "Devices": [{ "PathOnHost": "/dev/mapper/crewdeck-boveda", "PathInContainer": "/dev/x" }] })));
        assert!(!r.prohibidos.is_empty());
        // Registro con direcciones, sysctls del núcleo, driver de volúmenes: especiales.
        let (r, _) = revisar(&d, crear(json!({ "LogConfig": { "Type": "syslog", "Config": { "syslog-address": "unix:///run/x.sock" } } })));
        assert!(r.especiales.iter().any(|e| e.texto.contains("registro")), "{r:?}");
        let (r, _) = revisar(&d, crear(json!({ "LogConfig": { "Type": "json-file", "Config": { "max-size": "10m" } }, "Sysctls": { "net.ipv4.ip_unprivileged_port_start": "0" } })));
        assert!(r.especiales.is_empty(), "{r:?}");
        let (r, _) = revisar(&d, crear(json!({ "Sysctls": { "kernel.shmmax": "1" }, "VolumeDriver": "rexray" })));
        assert_eq!(r.especiales.len(), 2, "{r:?}");
        // Red del equipo por el id de su red, o a través de un contenedor que la toma de otro.
        let q = Falso(HashMap::from([
            ("/networks/abc123".to_string(), json!({ "Driver": "host" })),
            ("/networks/mired".to_string(), json!({ "Driver": "bridge" })),
            ("/containers/b/json".to_string(), json!({ "HostConfig": { "NetworkMode": "container:a" } })),
            ("/containers/a/json".to_string(), json!({ "HostConfig": { "NetworkMode": "abc123" } })),
        ]));
        for red in ["abc123", "container:b"] {
            let mut v = crear(json!({ "NetworkMode": red }));
            let r = revisar_crear(&mut v, &ctx(&d), &q);
            assert!(r.especiales.iter().any(|e| e.texto.starts_with("red del equipo")), "{red}: {r:?}");
        }
        let mut v = crear(json!({ "NetworkMode": "mired" }));
        assert!(revisar_crear(&mut v, &ctx(&d), &q).especiales.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Segunda auditoría: en un contenedor grave, escribir en una carpeta que el núcleo puede cambiar es otro especial
    /// grave (entra en la huella y en lo que ve el administrador).
    #[test]
    fn grave_con_carpeta_escribible() {
        use std::os::unix::fs::MetadataExt;
        let d = preparar();
        let mut c = ctx(&d);
        let yo = std::fs::metadata(&d).unwrap();
        c.quien = Some((yo.uid(), yo.gid()));
        let cfg = d.join("datos/compose/app/config").to_string_lossy().to_string();
        let mut v = crear(json!({ "Privileged": true, "Binds": [format!("{cfg}:/config")] }));
        let r = revisar_crear(&mut v, &c, &Falso(HashMap::new()));
        assert!(r.especiales.iter().any(|e| e.grave && e.texto.starts_with("escritura en")), "{r:?}");
        let mut v = crear(json!({ "Privileged": true, "Binds": [format!("{cfg}:/config:ro")] }));
        assert!(!revisar_crear(&mut v, &c, &Falso(HashMap::new())).especiales.iter().any(|e| e.texto.starts_with("escritura en")));
        let mut v = crear(json!({ "Binds": [format!("{cfg}:/config")] }));
        assert!(revisar_crear(&mut v, &c, &Falso(HashMap::new())).especiales.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Segunda auditoría (ALTA): la autorización aprueba exactamente lo que el portero rechazó y se enseñó, con su
    /// huella y su imagen; otra cosa (más privilegios, otra imagen) vuelve a pedirla.
    #[test]
    fn autorizacion_exacta() {
        let n = format!("prueba-exacta-{}", rand::random::<u32>());
        let q = Falso(HashMap::from([("/images/nginx:1/json".to_string(), json!({ "Id": "sha256:uno" })), ("/images/nginx:2/json".to_string(), json!({ "Id": "sha256:dos" }))]));
        let d = preparar();
        let red = |img: &str, priv_: bool| json!({ "Image": img, "HostConfig": { "NetworkMode": "host", "Privileged": priv_ } });
        let decidir = |v: &Value| {
            let mut v = v.clone();
            let r = revisar_crear(&mut v, &ctx(&d), &q);
            decidir_crear(&v, Some(&n), &r, &q)
        };
        // Sin aprobar: no pasa y queda pendiente.
        assert!(decidir(&red("nginx:1", false)).is_err());
        // Se aprueba lo pendiente de nombre:<n> (lo que vio el administrador).
        let hechos = aprobar_pendientes(&mut estado(), &format!("nombre:{n}"));
        assert_eq!(hechos.len(), 1, "{hechos:?}");
        assert!(decidir(&red("nginx:1", false)).is_ok());
        // Lo mismo con privileged, u otra imagen: no está aprobado, vuelve a pedirse.
        assert!(decidir(&red("nginx:1", true)).unwrap_err().contains("distintos"));
        assert!(decidir(&red("nginx:2", false)).is_err());
        // Y una autorización sin nada pendiente de ese contenedor no aprueba nada.
        assert!(aprobar_pendientes(&mut estado(), "nombre:otro-que-no-pidio-nada").is_empty());
        // Imagen sin descargar: ni pendiente ni aprobación (iría sin id); se contesta como Docker para que la descargue.
        let antes = estado().pendientes.len();
        assert!(decidir(&red("nginx:3", false)).unwrap_err().starts_with(SIN_IMAGEN));
        assert_eq!(estado().pendientes.len(), antes, "no deja nada pendiente");
        // Un volumen que usa con escritura un grave aprobado: nadie más lo monta con escritura.
        {
            let mut g = estado();
            if !g.datos["aprobados"].is_array() {
                g.datos["aprobados"] = json!([]);
            }
            g.datos["aprobados"].as_array_mut().unwrap().push(json!({ "clave": format!("nombre:{n}-grave"), "huella": "x", "graves": true, "volumenes": [format!("{n}-datos")] }));
        }
        let v = json!({ "Image": "nginx:1", "HostConfig": { "Binds": [format!("{n}-datos:/d")] } });
        assert!(decidir(&v).unwrap_err().contains("solo lectura"));
        let v = json!({ "Image": "nginx:1", "HostConfig": { "Binds": [format!("{n}-datos:/d:ro")] } });
        assert!(decidir(&v).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Segunda auditoría (ALTA): el código del portero es un TOTP propio del ayudante, de un solo uso; sin él no se
    /// autoriza, y con solo la contraseña no se añaden administradores.
    #[test]
    fn etiquetas_heredadas_de_la_imagen() {
        let f = Falso(HashMap::from([(
            "/images/local/toolbox/json".to_string(),
            json!({ "Config": { "Labels": { "com.docker.compose.project": "otro", "crewdeck.docker-de": "otro", "maintainer": "x" } } }),
        )]));
        // Por el Docker vigilado: lo heredado queda tapado y el contenedor es del proyecto que lo crea.
        let mut v = json!({ "Image": "local/toolbox" });
        vigilado::tapar_heredadas(&mut v, &f);
        assert_eq!(v["Labels"]["com.docker.compose.project"], "");
        assert!(v["Labels"].get("maintainer").is_none());
        assert!(vigilado::preparar_crear(&mut v, "mio").is_ok());
        assert_eq!(vigilado::proyecto_de(&v["Labels"]).as_deref(), Some("mio"));
        // Compose pone las suyas: esas no se tocan.
        let mut c = json!({ "Image": "local/toolbox", "Labels": { "com.docker.compose.project": "p" } });
        vigilado::tapar_heredadas(&mut c, &f);
        assert_eq!(vigilado::proyecto_de(&c["Labels"]).as_deref(), Some("p"));
        // Sin compose ni vigilado (p. ej. el contenedor de un agente): no pasa por ser de «otro».
        let mut a = json!({ "Image": "local/toolbox" });
        vigilado::tapar_heredadas(&mut a, &f);
        assert_eq!(vigilado::proyecto_de(&a["Labels"]), None);
        // Con valor, siguen prohibidas por el Docker vigilado.
        let mut x = json!({ "Image": "alpine", "Labels": { "com.docker.compose.project": "otro" } });
        assert!(vigilado::preparar_crear(&mut x, "mio").is_err());
    }

    #[test]
    fn codigo_sigue_para_el_mismo_proyecto() {
        let mut g = Estado { reciente: Some(("ana".into(), "p".into(), Instant::now())), ..Default::default() };
        assert!(sigue_valiendo(&g, "ana", Some("p")));
        assert!(!sigue_valiendo(&g, "ana", Some("q")), "otro proyecto pide su código");
        assert!(!sigue_valiendo(&g, "luis", Some("p")), "otro administrador pide su código");
        assert!(!sigue_valiendo(&g, "ana", None));
        if let Some(antes) = Instant::now().checked_sub(SEGUIR + Duration::from_secs(1)) {
            g.reciente = Some(("ana".into(), "p".into(), antes));
            assert!(!sigue_valiendo(&g, "ana", Some("p")), "pasados los 2 minutos pide otro");
        }
        assert_eq!(alcance_de(&g, &json!({ "proyecto": "p" })).as_deref(), Some("p"));
        assert_eq!(alcance_de(&g, &json!({ "clave": "compose:fgc" })).as_deref(), Some("fgc"));
        assert_eq!(alcance_de(&g, &json!({ "clave": "nombre:x" })), None);
        assert_eq!(alcance_de(&g, &json!({ "proyecto": "../x" })), None);
    }

    #[test]
    fn codigo_del_portero() {
        let mut g = Estado::default();
        g.datos = json!({});
        // Sin secreto: alta (QR); un código malo no lo confirma; el bueno, sí.
        let Factor::Alta(a) = comprobar_codigo(&mut g, "") else { panic!("debería pedir el alta") };
        let sec = a["secreto"].as_str().unwrap().to_string();
        assert!(a["uri"].as_str().unwrap().starts_with("otpauth://totp/"));
        assert!(matches!(comprobar_codigo(&mut g, "000000"), Factor::Alta(_)) || crate::totp::codigo_de_ahora(&sec) == "000000");
        assert_eq!(comprobar_codigo(&mut g, &crate::totp::codigo_de_ahora(&sec)), Factor::Vale);
        assert_eq!(g.datos["codigo"]["secreto"], json!(sec));
        // El mismo código no vale dos veces; sin código, falta.
        assert!(matches!(comprobar_codigo(&mut g, &crate::totp::codigo_de_ahora(&sec)), Factor::Falta(_)));
        assert!(matches!(comprobar_codigo(&mut g, ""), Factor::Falta(_)));
        // autorizar_root: con contraseña buena pero sin código, no.
        g.fallos.clear();
        aplicar_admins(&mut g, &json!({ "lucas": hash("clave-de-lucas-1") }));
        let r = autorizar_root(&mut g, &json!({ "usuario": "lucas", "contrasena": "clave-de-lucas-1", "codigo_portero": "" })).unwrap();
        assert_eq!(r.unwrap()["falta_codigo"], true);
        // Solo con la contraseña (portero_admins, blindado): no entra un administrador nuevo; el cambio propio y las bajas sí.
        aplicar_admins(&mut g, &json!({ "lucas": hash("clave-de-lucas-1"), "ana": hash("clave-de-ana-1") }));
        aplicar_admins_parcial(&mut g, "lucas", &json!({ "lucas": hash("clave-nueva-lucas"), "ana": hash("otra-de-ana"), "intruso": hash("del-nucleo") }));
        assert!(g.datos["claves"]["intruso"].is_null());
        assert!(comprobar_clave(&mut g, "ana", "clave-de-ana-1").is_ok(), "el hash de otro no cambia sin el código");
        assert!(comprobar_clave(&mut g, "lucas", "clave-nueva-lucas").is_ok());
        aplicar_admins_parcial(&mut g, "lucas", &json!({ "lucas": hash("clave-nueva-lucas") }));
        assert!(g.datos["claves"]["ana"].is_null(), "las bajas sí");
        // Olvidar (consola): fuera las claves y el código.
        olvidar(&mut g);
        assert!(g.datos["codigo"].is_null() && g.datos["claves"].is_null());
    }

    #[test]
    fn sistema_y_registro() {
        assert!(sistema(Path::new("/home/ana")) && sistema(Path::new("/home/ana/.ssh")) && sistema(Path::new("/etc/x")) && sistema(Path::new("/")));
        assert!(!sistema(Path::new("/home/ana/fotos")) && !sistema(Path::new("/mnt/x")));
    }

    fn hash(c: &str) -> String {
        use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
        argon2::Argon2::default().hash_password(c.as_bytes(), &SaltString::generate(&mut OsRng)).unwrap().to_string()
    }

    #[test]
    fn claves_de_varios_administradores() {
        let mut g = Estado::default();
        g.datos = json!({});
        // Primera vez: se guarda la de quien autoriza (ya validada por el núcleo).
        assert!(comprobar_clave(&mut g, "Lucas", "clave-de-lucas-1").is_ok());
        assert!(comprobar_clave(&mut g, "lucas", "clave-de-lucas-1").is_ok());
        assert!(comprobar_clave(&mut g, "lucas", "otra").is_err());
        // Otro administrador que el portero no conoce: no vale (ni se guarda solo).
        assert!(comprobar_clave(&mut g, "ana", "clave-de-ana-1").is_err());
        // Un administrador conocido trae la lista al día: ahora vale la de ana; los hashes que no son argon2 no.
        aplicar_admins(&mut g, &json!({ "lucas": hash("clave-de-lucas-1"), "ana": hash("clave-de-ana-1"), "malo": "texto" }));
        assert!(g.datos["claves"]["malo"].is_null());
        assert!(comprobar_clave(&mut g, "ana", "clave-de-ana-1").is_ok());
        // Cambio de contraseña: la lista nueva sustituye a la vieja.
        aplicar_admins(&mut g, &json!({ "lucas": hash("clave-nueva-lucas"), "ana": hash("clave-de-ana-1") }));
        g.fallos.clear();
        assert!(comprobar_clave(&mut g, "lucas", "clave-de-lucas-1").is_err());
        assert!(comprobar_clave(&mut g, "lucas", "clave-nueva-lucas").is_ok());
        // Una lista vacía no deja el portero sin claves (ni vuelve a la primera vez).
        aplicar_admins(&mut g, &json!({}));
        assert!(comprobar_clave(&mut g, "ana", "clave-de-ana-1").is_ok());
        g.datos["claves"] = json!({});
        g.fallos.clear();
        assert!(comprobar_clave(&mut g, "pepe", "lo-que-sea-123").is_err(), "sin claves pero ya iniciado: no se guarda la primera que llegue");
        // Clave única de antes: pasa al primer administrador que la usa.
        let mut v = Estado::default();
        v.datos = json!({ "clave": hash("clave-antigua") });
        assert!(comprobar_clave(&mut v, "ana", "mala").is_err());
        assert!(comprobar_clave(&mut v, "ana", "clave-antigua").is_ok());
        assert!(v.datos["clave"].is_null() && v.datos["claves"]["ana"].is_string());
        // Tras 5 fallos se bloquea.
        for _ in 0..5 {
            let _ = comprobar_clave(&mut v, "ana", "mala");
        }
        assert!(comprobar_clave(&mut v, "ana", "clave-antigua").unwrap_err().contains("Demasiados"));
    }

    #[test]
    fn anclas_y_enlaces() {
        let d = preparar();
        // Sin seguir enlaces: una ruta limpia se abre; una que pasa por un enlace, no.
        assert!(abrir_sin_enlaces(&d.join("datos/compose/app/config"), false).is_ok());
        assert!(abrir_sin_enlaces(&d.join("datos/compose/app/enlace"), false).is_err());
        assert!(abrir_sin_enlaces(&d.join("registrada/datos/memoria"), false).is_err());
        assert!(abrir_sin_enlaces(&d.join("datos/compose/app/enlace/x"), false).is_err());
        assert!(abrir_sin_enlaces(&d.join("datos/../datos"), false).is_err());
        assert!(abrir_sin_enlaces(&d.join("no/existe"), false).is_err());
        // Manipulable: alguna carpeta por encima es del usuario (o escribible por todos).
        use std::os::unix::fs::MetadataExt;
        let yo = std::fs::metadata(&d).unwrap();
        assert!(manipulable(&d.join("datos/memoria"), yo.uid(), yo.gid()));
        assert!(!manipulable(Path::new("/usr/share/zoneinfo"), 4_000_000, 4_000_000));
        assert_eq!(nombre_ancla(Path::new("/a")), nombre_ancla(Path::new("/a")));
        assert_ne!(nombre_ancla(Path::new("/a")), nombre_ancla(Path::new("/b")));
        // Un contenedor ya anclado se juzga por su carpeta real (no como «carpeta del sistema» en /var).
        let mut c = ctx(&d);
        let ancla = Path::new(ANCLAS).join("abc");
        c.anclas.insert(ancla.clone(), d.join("datos/memoria"));
        let mut r = Revision::default();
        let real = juzgar_carpeta(&ancla.to_string_lossy(), false, &c, &mut r);
        assert_eq!(real.as_deref(), Some(d.join("datos/memoria").to_str().unwrap()));
        assert!(r.especiales.is_empty() && r.prohibidos.is_empty(), "{r:?}");
        // Una ancla que el portero no conoce no se monta.
        let mut r = Revision::default();
        assert!(juzgar_carpeta(&Path::new(ANCLAS).join("otra").to_string_lossy(), false, &c, &mut r).is_none());
        assert!(!r.prohibidos.is_empty());
        // Sin uid de crewdeck (pruebas) no se ancla nada y el cuerpo no cambia.
        let mut v = json!({ "HostConfig": { "Binds": [format!("{}:/m", d.join("datos/memoria").display())] } });
        let antes = v.clone();
        assert!(anclar_montajes(&mut v).is_ok());
        assert_eq!(v, antes);
        let _ = std::fs::remove_dir_all(&d);
    }
}
