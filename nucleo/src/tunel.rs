//! Acceso desde fuera con Cloudflare Tunnel (Plan de la fase 5, X4). Guiado: el usuario crea el túnel en
//! Cloudflare Zero Trust (Networks → Tunnels), apunta su dominio a `http://localhost:<puerto>` y pega aquí el token.
//! Crewdeck instala `cloudflared` (repositorio oficial de Cloudflare), guarda el token solo para root
//! (`/etc/crewdeck-tunel/token`, 600) y lo corre como servicio propio sin privilegios (`crewdeck-tunel`).
//! Nunca devuelve el token. Recomienda (y comprueba) Cloudflare Access delante del dominio.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::Path as Ruta;
use std::time::Duration;

const DIR_ROOT: &str = "/etc/crewdeck-tunel";
const UNIDAD: &str = "/etc/systemd/system/crewdeck-tunel.service";
const METRICAS: &str = "127.0.0.1:20241";
const LLAVE: &str = "/usr/share/keyrings/cloudflare-main.gpg";
const LISTA: &str = "/etc/apt/sources.list.d/cloudflared.list";

// ---------- Lado root (ayudante) ----------

fn hay(prog: &str) -> bool {
    ["/usr/sbin/", "/usr/bin/", "/usr/local/bin/"].iter().any(|d| Ruta::new(&format!("{d}{prog}")).exists())
}

fn cloudflared() -> &'static str {
    if Ruta::new("/usr/local/bin/cloudflared").exists() { "/usr/local/bin/cloudflared" } else { "/usr/bin/cloudflared" }
}

/// El token de un túnel es base64 de `{"a": cuenta, "t": id del túnel, "s": secreto}`.
pub(crate) fn token_valido(t: &str) -> Result<String, String> {
    use base64::Engine;
    let t = t.trim();
    if t.len() < 80 || t.len() > 600 || !t.chars().all(|c| c.is_ascii_alphanumeric() || "+/=_-".contains(c)) {
        return Err("Eso no parece un token de túnel: cópialo entero desde Cloudflare (la parte larga tras «--token»)".into());
    }
    let b = base64::engine::general_purpose::STANDARD.decode(t).or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(t)).map_err(|_| "El token no se puede leer: cópialo de nuevo".to_string())?;
    let v: Value = serde_json::from_slice(&b).map_err(|_| "El token no se puede leer: cópialo de nuevo".to_string())?;
    let id = v["t"].as_str().filter(|x| x.len() == 36 && v["a"].is_string() && v["s"].is_string()).ok_or("El token no es de un túnel de Cloudflare")?;
    Ok(id.to_string())
}

fn escribir(f: &str, texto: &str, modo: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = format!("{f}.tmp");
    let mut a = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(modo).open(&tmp).map_err(|e| e.to_string())?;
    a.write_all(texto.as_bytes()).map_err(|e| e.to_string())?;
    drop(a);
    std::fs::rename(&tmp, f).map_err(|e| e.to_string())
}

fn activo_root() -> bool {
    crate::ayudante::orden("systemctl", &["is-active", "--quiet", "crewdeck-tunel"], None).is_ok()
}

pub fn atender_root(accion: &str, a: &Value) -> Result<Value, String> {
    match accion {
        "tunel_estado" => {
            let version = hay("cloudflared").then(|| crate::ayudante::orden(cloudflared(), &["--version"], None).ok()).flatten().map(|s| s.split_whitespace().nth(2).unwrap_or("").to_string());
            Ok(json!({ "instalado": hay("cloudflared"), "version": version, "activo": activo_root(), "configurado": Ruta::new(DIR_ROOT).join("token").exists() }))
        }
        // Solo desde «sudo crewdeck instalar-cloudflared» (el ayudante no tiene red).
        "tunel_instalar" => {
            if hay("cloudflared") {
                return Ok(json!({ "ok": true }));
            }
            // Repositorio oficial de Cloudflare, firmado (https://pkg.cloudflare.com).
            crate::ayudante::orden("curl", &["-fsSL", "--max-time", "60", "--proto", "=https", "-o", LLAVE, "https://pkg.cloudflare.com/cloudflare-main.gpg"], None).map_err(|m| format!("No se pudo bajar la llave de Cloudflare: {m}"))?;
            escribir(LISTA, &format!("deb [signed-by={LLAVE}] https://pkg.cloudflare.com/cloudflared any main\n"), 0o644)?;
            crate::ayudante::orden("apt-get", &["-q", "update", "-o", &format!("Dir::Etc::sourcelist={LISTA}"), "-o", "Dir::Etc::sourceparts=-", "-o", "APT::Get::List-Cleanup=0"], None)
                .map_err(|m| format!("No se pudo leer el repositorio de Cloudflare: {m}"))?;
            crate::ayudante::orden("apt-get", &["-y", "-q", "install", "cloudflared"], None).map_err(|m| format!("No se pudo instalar cloudflared: {m}"))?;
            Ok(json!({ "ok": hay("cloudflared") }))
        }
        "tunel_activar" => {
            if !hay("cloudflared") {
                return Err("Falta cloudflared: instálalo con «sudo crewdeck instalar-cloudflared»".into());
            }
            let token = a["token"].as_str().unwrap_or("");
            token_valido(token)?;
            std::fs::create_dir_all(DIR_ROOT).map_err(|e| e.to_string())?;
            let _ = std::fs::set_permissions(DIR_ROOT, std::os::unix::fs::PermissionsExt::from_mode(0o700));
            escribir(&format!("{DIR_ROOT}/token"), token.trim(), 0o600)?;
            // Sin privilegios: systemd le pasa el token como credencial (no sale en la lista de procesos).
            let unidad = format!(
                "[Unit]\nDescription=Crewdeck: acceso desde fuera (Cloudflare Tunnel)\nAfter=network-online.target crewdeck.service\nWants=network-online.target\n\n\
                 [Service]\nDynamicUser=yes\nLoadCredential=token:{DIR_ROOT}/token\n\
                 ExecStart={} --no-autoupdate --metrics {METRICAS} tunnel run --token-file ${{CREDENTIALS_DIRECTORY}}/token\n\
                 Restart=always\nRestartSec=5\nNoNewPrivileges=true\nProtectSystem=strict\nProtectHome=true\nPrivateTmp=true\n\n\
                 [Install]\nWantedBy=multi-user.target\n",
                cloudflared()
            );
            escribir(UNIDAD, &unidad, 0o644)?;
            crate::ayudante::orden("systemctl", &["daemon-reload"], None)?;
            crate::ayudante::orden("systemctl", &["enable", "crewdeck-tunel"], None)?;
            crate::ayudante::orden("systemctl", &["restart", "crewdeck-tunel"], None)?;
            Ok(json!({ "activo": activo_root() }))
        }
        "tunel_reanudar" => {
            if !(Ruta::new(UNIDAD).exists() && Ruta::new(DIR_ROOT).join("token").exists()) {
                return Err("El túnel no está configurado: pega su token".into());
            }
            crate::ayudante::orden("systemctl", &["restart", "crewdeck-tunel"], None)?;
            Ok(json!({ "activo": activo_root() }))
        }
        "tunel_desactivar" => {
            let _ = crate::ayudante::orden("systemctl", &["disable", "--now", "crewdeck-tunel"], None);
            let _ = std::fs::remove_file(UNIDAD);
            let _ = std::fs::remove_file(format!("{DIR_ROOT}/token"));
            let _ = crate::ayudante::orden("systemctl", &["daemon-reload"], None);
            Ok(json!({ "activo": false }))
        }
        _ => Err("Acción desconocida".into()),
    }
}

// ---------- Lado del panel ----------

async fn pedir(accion: &str, args: Value, segundos: u64) -> R<Value> {
    crate::ayudante::pedir(accion, args, Duration::from_secs(segundos)).await.map_err(|m| {
        let cod = if m.contains("no está en marcha") { StatusCode::SERVICE_UNAVAILABLE } else if m.starts_with("No se pudo") { StatusCode::BAD_GATEWAY } else { StatusCode::BAD_REQUEST };
        error(cod, &m)
    })
}

/// Conexiones de cloudflared con Cloudflare (su página de métricas `/ready`).
async fn conexiones() -> Option<u64> {
    let o = tokio::process::Command::new("curl").args(["-s", "--max-time", "3", &format!("http://{METRICAS}/ready")]).output().await.ok()?;
    serde_json::from_slice::<Value>(&o.stdout).ok()?["readyConnections"].as_u64()
}

pub(crate) fn dominio_valido(d: &str) -> bool {
    let d = d.trim();
    d.len() <= 253 && d.contains('.') && d.split('.').all(|p| !p.is_empty() && p.len() <= 63 && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') && !p.starts_with('-') && !p.ends_with('-'))
}

pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let mut v = pedir("tunel_estado", json!({}), 20).await?;
    if v["instalado"] != true {
        v["instalar"] = json!("sudo crewdeck instalar-cloudflared");
    }
    let conn = if v["activo"] == true { conexiones().await } else { None };
    v["conexiones"] = json!(conn);
    v["conectado"] = json!(conn.is_some_and(|c| c > 0));
    v["dominio"] = json!(e.0.datos.ajuste("tunel_dominio"));
    v["dominio_apps"] = json!(e.0.datos.ajuste("tunel_dominio_apps"));
    v["dominio_chat"] = json!(e.0.datos.ajuste("tunel_dominio_chat"));
    v["destino"] = json!(format!("http://localhost:{}", e.0.config.puerto));
    v["destino_apps"] = json!(format!("http://localhost:{}", crate::intermediario::puerto(&e)));
    v["access"] = e.0.datos.ajuste("tunel_access").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct ConContrasena {
    mi_contrasena: String,
}

#[derive(Deserialize)]
pub struct Activar {
    /// Vacío = conservar el del túnel ya configurado (para cambiar solo los dominios).
    #[serde(default)]
    token: String,
    /// El del panel. Opcional si hay dominio del chat (publicar solo el chat, encargo 52).
    #[serde(default)]
    dominio: String,
    #[serde(default)]
    dominio_apps: Option<String>,
    #[serde(default)]
    dominio_chat: Option<String>,
    mi_contrasena: String,
}

pub async fn activar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Activar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    activar_con(&e, &yo.usuario, &p.token, &p.dominio, p.dominio_apps.as_deref(), p.dominio_chat.as_deref()).await
}

pub(crate) fn limpio(d: &str) -> String {
    d.trim().trim_start_matches("https://").trim_end_matches('/').to_lowercase()
}

/// Comprueba los dominios: (panel, apps, chat). Al menos el panel o el chat; todos distintos.
pub(crate) fn dominios(dominio: &str, apps: Option<&str>, chat: Option<&str>) -> Result<(String, Option<String>, Option<String>), String> {
    let dominio = limpio(dominio);
    let chat = chat.map(limpio).filter(|d| !d.is_empty());
    if let Some(c) = &chat {
        if !dominio_valido(c) || *c == dominio {
            return Err("El dominio del chat debe ser otro, tal cual lo pusiste en Cloudflare (por ejemplo chat.midominio.com)".into());
        }
    }
    if !(dominio.is_empty() && chat.is_some()) && !dominio_valido(&dominio) {
        return Err("Escribe el dominio tal cual lo pusiste en Cloudflare (por ejemplo crewdeck.midominio.com), o solo el del chat".into());
    }
    let apps = match apps.map(limpio).filter(|d| !d.is_empty()) {
        Some(_) if dominio.is_empty() => return Err("«Mis apps» por dominio se abre desde el panel: publica también el panel, o deja vacío el dominio de las apps".into()),
        Some(d) if !dominio_valido(&d) || d == dominio || Some(&d) == chat.as_ref() => return Err("El dominio de «Mis apps» debe ser otro (por ejemplo apps.midominio.com)".into()),
        x => x,
    };
    Ok((dominio, apps, chat))
}

/// Activa el túnel con su token (pegado, o el que acaba de crear el modo automático) y guarda los dominios.
pub(crate) async fn activar_con(e: &Estado, usuario: &str, token: &str, dominio: &str, apps: Option<&str>, chat: Option<&str>) -> R<Json<Value>> {
    let (dominio, apps, chat) = dominios(dominio, apps, chat).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    let v = if token.trim().is_empty() {
        let est = pedir("tunel_estado", json!({}), 30).await?;
        if est["configurado"] != true {
            return Err(error(StatusCode::BAD_REQUEST, "Pega el token del túnel (en Cloudflare: Networks → Tunnels → tu túnel)"));
        }
        if est["activo"] != true {
            pedir("tunel_reanudar", json!({}), 60).await?
        } else {
            json!({ "activo": true })
        }
    } else {
        token_valido(token).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
        pedir("tunel_activar", json!({ "token": token.trim() }), 60).await?
    };
    // La comprobación de Cloudflare Access era de los dominios de antes.
    if e.0.datos.ajuste("tunel_dominio").unwrap_or_default() != dominio
        || e.0.datos.ajuste("tunel_dominio_apps").unwrap_or_default() != apps.clone().unwrap_or_default()
        || e.0.datos.ajuste("tunel_dominio_chat").unwrap_or_default() != chat.clone().unwrap_or_default()
    {
        let _ = e.0.datos.c().execute("DELETE FROM ajustes WHERE clave='tunel_access'", []);
    }
    let _ = e.0.datos.poner_ajuste("tunel_dominio", &dominio);
    let _ = e.0.datos.poner_ajuste("tunel_dominio_apps", apps.as_deref().unwrap_or(""));
    let _ = e.0.datos.poner_ajuste("tunel_dominio_chat", chat.as_deref().unwrap_or(""));
    let por = [(!dominio.is_empty()).then(|| format!("el panel por {dominio}")), chat.as_ref().map(|c| format!("el chat por {c}"))].into_iter().flatten().collect::<Vec<_>>().join(" y ");
    crate::bitacora::anotar(e, "sistema", &format!("{usuario} activó el acceso desde fuera: {por}"), json!({ "ruta": "ajustes" }));
    // Que se vea enseguida si conectó.
    let mut conn = None;
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        conn = conexiones().await;
        if conn.is_some_and(|c| c > 0) {
            break;
        }
    }
    Ok(Json(json!({ "activo": v["activo"], "conectado": conn.is_some_and(|c| c > 0), "conexiones": conn })))
}

pub async fn desactivar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    pedir("tunel_desactivar", json!({}), 60).await?;
    let _ = e.0.datos.c().execute("DELETE FROM ajustes WHERE clave='tunel_access'", []);
    crate::bitacora::anotar(&e, "sistema", &format!("{} apagó el acceso desde fuera", yo.usuario), json!({ "ruta": "ajustes" }));
    Ok(Json(json!({ "activo": false })))
}

/// ¿Está Cloudflare Access delante del dominio? Sin sesión de Access, Cloudflare redirige a `*.cloudflareaccess.com`.
pub async fn comprobar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let mut doms: Vec<(&str, String)> = vec![];
    if let Some(d) = e.0.datos.ajuste("tunel_dominio").filter(|d| !d.is_empty()) {
        doms.push(("panel", d));
    }
    if let Some(d) = e.0.datos.ajuste("tunel_dominio_chat").filter(|d| !d.is_empty()) {
        doms.push(("chat", d));
    }
    if doms.is_empty() {
        return Err(error(StatusCode::CONFLICT, "Primero activa el acceso desde fuera"));
    }
    let mut res = serde_json::Map::new();
    if let Some(a) = e.0.datos.ajuste("tunel_dominio_apps").filter(|d| !d.is_empty()) {
        doms.push(("apps", a));
    }
    for (k, d) in doms {
        let o = tokio::process::Command::new("curl")
            .args(["-s", "-o", "/dev/null", "--max-time", "15", "--max-redirs", "0", "--proto", "=https", "-w", "%{http_code} %{redirect_url}", &format!("https://{d}/")])
            .output()
            .await
            .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Falta curl"))?;
        res.insert(k.into(), analizar_access(&d, &String::from_utf8_lossy(&o.stdout)));
    }
    let v = Value::Object(res);
    let mut guardado = v.clone();
    guardado["comprobado"] = json!(crate::datos::ahora());
    let _ = e.0.datos.poner_ajuste("tunel_access", &guardado.to_string());
    Ok(Json(guardado))
}

fn analizar_access(dominio: &str, salida: &str) -> Value {
    let mut p = salida.split_whitespace();
    let codigo: u16 = p.next().and_then(|c| c.parse().ok()).unwrap_or(0);
    let destino = p.next().unwrap_or("");
    let anfitrion = destino.split("://").nth(1).and_then(|r| r.split(['/', '?']).next()).unwrap_or("");
    let access = (300..400).contains(&codigo) && (anfitrion.ends_with(".cloudflareaccess.com") || (anfitrion.eq_ignore_ascii_case(dominio) && destino.contains("/cdn-cgi/access/login")));
    let (estado, texto) = if codigo == 0 {
        ("sin_respuesta", format!("{dominio} no responde desde aquí: revisa que el túnel esté conectado y que el dominio apunte a él en Cloudflare"))
    } else if access {
        ("protegido", format!("{dominio} está protegido por Cloudflare Access: solo entran los correos que permitiste"))
    } else if codigo == 530 || codigo == 502 || codigo == 1033 {
        ("sin_destino", format!("Cloudflare responde pero no llega a Crewdeck ({codigo}): revisa que el dominio apunte a la dirección que indica Crewdeck"))
    } else {
        ("abierto", format!("{dominio} se abre sin Cloudflare Access: cualquiera en internet llega a la pantalla de inicio de sesión. Recomendado: crea una aplicación de Access para este dominio"))
    };
    json!({ "dominio": dominio, "codigo": codigo, "estado": estado, "texto": texto })
}

/// Detrás del túnel todas las peticiones llegan de 127.0.0.1: para los intentos fallidos y la bitácora vale la IP
/// real que pasa Cloudflare (solo si llega de este mismo equipo, donde corre cloudflared).
pub async fn ip_real(mut req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let real = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .filter(|c| c.0.ip().is_loopback())
        .and_then(|c| req.headers().get("cf-connecting-ip").and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<std::net::IpAddr>().ok()).map(|ip| SocketAddr::new(ip, c.0.port())));
    if let Some(d) = real {
        req.extensions_mut().insert(ConnectInfo(d));
    }
    next.run(req).await
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn token_y_access() {
        use base64::Engine;
        let t = base64::engine::general_purpose::STANDARD.encode(br#"{"a":"0123456789abcdef0123456789abcdef","t":"01234567-89ab-cdef-0123-456789abcdef","s":"c2VjcmV0by1kZS1wcnVlYmEtbXV5LWxhcmdv"}"#);
        assert_eq!(token_valido(&t).unwrap(), "01234567-89ab-cdef-0123-456789abcdef");
        assert!(token_valido("cloudflared tunnel run --token abc").is_err());
        assert!(token_valido(&base64::engine::general_purpose::STANDARD.encode([b'x'; 90])).is_err());
        assert_eq!(analizar_access("a.b.com", "302 https://casa.cloudflareaccess.com/cdn-cgi/access/login/a.b.com?x=1")["estado"], "protegido");
        assert_eq!(analizar_access("a.b.com", "302 https://evil.com/?x=.cloudflareaccess.com")["estado"], "abierto");
        assert_eq!(analizar_access("a.b.com", "200 ")["estado"], "abierto");
        assert_eq!(analizar_access("a.b.com", "000 ")["estado"], "sin_respuesta");
        assert_eq!(analizar_access("a.b.com", "530 ")["estado"], "sin_destino");
        assert!(dominio_valido("crew.casa.com") && !dominio_valido("x") && !dominio_valido("a..b") && !dominio_valido("-a.com"));
    }
}
