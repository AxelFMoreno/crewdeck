//! Docker del servidor (fase 2, §5.19): contenedores, consumo, registros, imágenes, volúmenes y redes.
//! Lo que sostiene a Crewdeck (contenedores y volúmenes de los agentes) se ve pero no se toca (principio 8).

use crate::api::{admin, error, Error, Estado, R};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

async fn docker(args: &[&str]) -> Result<String, String> {
    let s = tokio::time::timeout(Duration::from_secs(60), Command::new("docker").args(args).stdin(Stdio::null()).kill_on_drop(true).output())
        .await
        .map_err(|_| "Docker tardó demasiado en responder".to_string())?
        .map_err(|e| format!("No se pudo ejecutar docker: {e}"))?;
    if s.status.success() {
        Ok(String::from_utf8_lossy(&s.stdout).to_string())
    } else {
        Err(String::from_utf8_lossy(&s.stderr).trim().lines().last().unwrap_or("docker falló").chars().take(400).collect())
    }
}

/// Baja la imagen y devuelve su referencia fijada por digest (`repo:etiqueta@sha256:…`), para instalar siempre lo mismo
/// que se comprobó (tienda, auditoría 2026-12).
pub(crate) async fn fijar_digest(imagen: &str) -> Result<String, String> {
    if imagen.starts_with('-') || imagen.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Nombre de imagen no válido".into());
    }
    let s = tokio::time::timeout(Duration::from_secs(20 * 60), Command::new("docker").args(["image", "pull", "--quiet", imagen]).stdin(Stdio::null()).kill_on_drop(true).output())
        .await
        .map_err(|_| "la descarga tardó demasiado".to_string())?
        .map_err(|e| format!("No se pudo ejecutar docker: {e}"))?;
    if !s.status.success() {
        return Err(String::from_utf8_lossy(&s.stderr).trim().lines().last().unwrap_or("docker falló").chars().take(300).collect());
    }
    let v: Vec<String> = serde_json::from_str(docker(&["image", "inspect", "--format", "{{json .RepoDigests}}", imagen]).await?.trim()).unwrap_or_default();
    let repo = repo_de(imagen);
    let normal = |r: &str| r.trim_start_matches("docker.io/").trim_start_matches("library/").to_string();
    let d = v
        .iter()
        .filter_map(|x| x.split_once('@'))
        .find(|(r, _)| normal(r) == normal(&repo))
        .or_else(|| if v.len() == 1 { v[0].split_once('@') } else { None })
        .map(|(_, d)| d.to_string())
        .ok_or("la imagen no tiene digest del registro (¿es local?)")?;
    Ok(format!("{imagen}@{d}"))
}

/// `registro/repo:etiqueta` → `registro/repo` (sin confundir el puerto de un registro con una etiqueta).
pub(crate) fn repo_de(imagen: &str) -> String {
    let sin_digest = imagen.split('@').next().unwrap_or(imagen);
    match sin_digest.rsplit_once(':') {
        Some((r, t)) if !t.contains('/') => r.to_string(),
        _ => sin_digest.to_string(),
    }
}

fn hay_docker() -> R<()> {
    crate::sistema::docker_disponible().map(|_| ()).ok_or_else(|| error(StatusCode::SERVICE_UNAVAILABLE, "Docker no está instalado o Crewdeck no puede usarlo"))
}

/// Id o nombre de contenedor, imagen, volumen o red.
fn id_valido(s: &str) -> bool {
    (1..=200).contains(&s.len()) && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.-:/@".contains(c))
}

fn lineas_json(s: &str) -> Vec<Value> {
    s.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Contenedores que Crewdeck necesita: los de sus agentes.
fn protegido(nombre: &str, etiquetas: &Value) -> Option<&'static str> {
    if etiquetas["crewdeck.agente"].as_str() == Some("1") || nombre.starts_with("crewdeck-agente-") {
        return Some("Es un agente de Crewdeck: se gestiona desde Agentes");
    }
    None
}

fn volumen_protegido(nombre: &str) -> bool {
    nombre.starts_with("crewdeck-agente-")
}

async fn inspeccionar(ids: &[String]) -> Vec<Value> {
    if ids.is_empty() {
        return vec![];
    }
    let mut args = vec!["inspect"];
    args.extend(ids.iter().map(|s| s.as_str()));
    docker(&args).await.ok().and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()).unwrap_or_default()
}

fn vista_contenedor(c: &Value) -> Value {
    let nombre = c["Name"].as_str().unwrap_or("").trim_start_matches('/').to_string();
    let etiquetas = &c["Config"]["Labels"];
    let st = &c["State"];
    let mut puertos = vec![];
    if let Some(p) = c["NetworkSettings"]["Ports"].as_object() {
        for (interno, enlaces) in p {
            for e in enlaces.as_array().into_iter().flatten() {
                puertos.push(json!({ "interno": interno, "ip": e["HostIp"], "publico": e["HostPort"] }));
            }
            if enlaces.is_null() {
                puertos.push(json!({ "interno": interno, "ip": null, "publico": null }));
            }
        }
    }
    let montajes: Vec<Value> = c["Mounts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| json!({ "tipo": m["Type"], "nombre": m["Name"], "origen": m["Source"], "destino": m["Destination"], "escritura": m["RW"] }))
        .collect();
    json!({
        "id": c["Id"].as_str().unwrap_or("").chars().take(12).collect::<String>(),
        "nombre": nombre,
        "imagen": c["Config"]["Image"],
        "estado": st["Status"],
        "salud": st["Health"]["Status"],
        "iniciado": st["StartedAt"], "terminado": st["FinishedAt"], "codigo_salida": st["ExitCode"],
        "reinicios": c["RestartCount"],
        "politica_reinicio": c["HostConfig"]["RestartPolicy"]["Name"],
        "proyecto": etiquetas["com.docker.compose.project"],
        "servicio": etiquetas["com.docker.compose.service"],
        "puertos": puertos,
        "montajes": montajes,
        "redes": c["NetworkSettings"]["Networks"].as_object().map(|n| n.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
        "protegido": protegido(&nombre, etiquetas),
        "icono": icono_de_etiqueta(etiquetas).map(|_| format!("/api/docker/contenedores/{}/icono", c["Id"].as_str().unwrap_or("").chars().take(12).collect::<String>())),
    })
}

// ---------- Iconos ----------
/// Etiquetas con la dirección de un icono que usan otros paneles (la nuestra primero).
const ETIQUETAS_ICONO: [&str; 4] = ["crewdeck.icono", "net.unraid.docker.icon", "icon", "homepage.icon"];
const ICONO_MAX: usize = 512 * 1024;

fn icono_de_etiqueta(etiquetas: &Value) -> Option<String> {
    ETIQUETAS_ICONO.iter().find_map(|k| {
        let u = etiquetas[*k].as_str()?.trim();
        let ok = (u.starts_with("https://") || u.starts_with("http://")) && u.len() <= 1000 && !u.chars().any(|c| c.is_whitespace() || c.is_control());
        ok.then(|| u.to_string())
    })
}

/// Pone el icono de la tienda a los contenedores (o proyectos) de apps instaladas desde ella; tiene prioridad sobre la etiqueta.
fn iconos_tienda(e: &Estado, v: &mut [Value], campo: &str) {
    let m = crate::tienda::iconos_por_proyecto(e);
    if m.is_empty() {
        return;
    }
    for x in v.iter_mut() {
        if let Some(u) = x[campo].as_str().and_then(|p| m.get(p)) {
            x["icono"] = json!(u);
        }
    }
}

/// Tipo de imagen por sus primeros bytes (nunca por lo que diga el servidor de origen).
fn tipo_imagen(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else if b.starts_with(&[0, 0, 1, 0]) {
        Some("image/x-icon")
    } else {
        let t = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_ascii_lowercase();
        let t = t.trim_start_matches('\u{feff}').trim_start();
        ((t.starts_with("<?xml") || t.starts_with("<svg") || t.starts_with("<!--")) && t.contains("<svg")).then_some("image/svg+xml")
    }
}

/// IP a la que se deja pedir un icono ajeno: solo direcciones públicas (nada de loopback, red local, link-local, CGNAT,
/// multicast ni reservadas), para que nadie use Crewdeck para mirar dentro de la red (SSRF).
pub(crate) fn ip_publica(ip: std::net::IpAddr) -> bool {
    match ip.to_canonical() {
        std::net::IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_unspecified() || a.is_broadcast() || a.is_multicast() || a.is_documentation() || o[0] == 0 || o[0] >= 240 || (o[0] == 100 && (o[1] & 0xc0) == 64) || (o[0] == 192 && o[1] == 0 && o[2] == 0) || (o[0] == 198 && (o[1] & 0xfe) == 18))
        }
        std::net::IpAddr::V6(a) => {
            let s = a.segments();
            !(a.is_loopback() || a.is_unspecified() || a.is_multicast() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || (s[0] == 0x64 && s[1] == 0xff9b) || (s[0] == 0x2001 && s[1] == 0xdb8))
        }
    }
}

/// (anfitrión, puerto, IP) de una dirección http(s) si **todas** sus IPs son públicas.
async fn destino_publico(url: &str) -> Option<(String, u16, std::net::IpAddr)> {
    let defecto = if url.starts_with("https://") { 443 } else { 80 };
    let resto = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"))?;
    let autoridad = resto.split(['/', '?', '#']).next()?;
    if autoridad.is_empty() || autoridad.contains('@') {
        return None;
    }
    let (host, puerto) = if let Some(r) = autoridad.strip_prefix('[') {
        let (h, tras) = r.split_once(']')?;
        (h.to_string(), match tras.strip_prefix(':') { Some(p) => p.parse().ok()?, None => defecto })
    } else {
        match autoridad.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().ok()?),
            None => (autoridad.to_string(), defecto),
        }
    };
    let ips: Vec<std::net::IpAddr> = tokio::net::lookup_host((host.as_str(), puerto)).await.ok()?.map(|a| a.ip()).collect();
    (!ips.is_empty() && ips.iter().all(|ip| ip_publica(*ip))).then(|| (host, puerto, ips[0]))
}

/// Baja un icono. Con `solo_publicas`, solo de direcciones públicas: se resuelve aquí, se fija la IP en curl (sin que
/// pueda cambiar entre la comprobación y la petición) y sin redirecciones.
async fn bajar_icono(url: &str, solo_publicas: bool) -> Option<Vec<u8>> {
    let mut c = Command::new("curl");
    if solo_publicas {
        let (host, puerto, ip) = destino_publico(url).await?;
        if host.parse::<std::net::IpAddr>().is_err() {
            let ip = if ip.is_ipv6() { format!("[{ip}]") } else { ip.to_string() };
            c.args(["--resolve", &format!("{host}:{puerto}:{ip}")]);
        }
    }
    let redirs = if solo_publicas { "0" } else { "3" };
    c.args(["-fsSL", "--max-time", "10", "--max-redirs", redirs, "--max-filesize", &ICONO_MAX.to_string(), "--proto", "=http,https", "--proto-redir", "=http,https", "-A", "Crewdeck", "--url", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let o = tokio::time::timeout(Duration::from_secs(15), c.output()).await.ok()?.ok()?;
    (o.status.success() && !o.stdout.is_empty() && o.stdout.len() <= ICONO_MAX).then_some(o.stdout)
}

/// Icono de un contenedor según su etiqueta: se baja una vez y se guarda; si falla, no se reintenta en 6 h.
pub async fn icono(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Response> {
    admin(&e, &h)?;
    hay_docker()?;
    let c = contenedor(&id).await?;
    let url = icono_de_etiqueta(&c["Config"]["Labels"]).ok_or_else(|| error(StatusCode::NOT_FOUND, "Sin icono"))?;
    // La etiqueta la escribe quien hizo la imagen o el compose (p. ej. una app de la tienda): solo direcciones públicas.
    servir_icono(&e, &url, true).await
}

/// Sirve un icono de una dirección http(s): se baja una vez y se guarda; si falla, no se reintenta en 6 h.
/// `solo_publicas`: la dirección no la eligió un administrador (ver `bajar_icono`).
pub(crate) async fn servir_icono(e: &Estado, url: &str, solo_publicas: bool) -> R<Response> {
    let dir = e.0.config.datos.join("cache").join("iconos");
    // Caché aparte para lo que solo puede ser público: no se sirve lo que bajó un administrador de la red local.
    let clave = if solo_publicas { format!("publica|{url}") } else { url.to_string() };
    let base = dir.join(hex::encode(&<sha2::Sha256 as sha2::Digest>::digest(clave.as_bytes())[..16]));
    let fallo = base.with_extension("fallo");
    let mut b = std::fs::read(&base).ok();
    if b.is_none() {
        let reciente = std::fs::metadata(&fallo).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d < Duration::from_secs(6 * 3600));
        if reciente {
            return Err(error(StatusCode::NOT_FOUND, "Sin icono"));
        }
        let _ = std::fs::create_dir_all(&dir);
        match bajar_icono(url, solo_publicas).await.filter(|x| tipo_imagen(x).is_some()) {
            Some(x) => {
                let tmp = base.with_extension(format!("tmp-{:016x}", rand::random::<u64>()));
                if std::fs::write(&tmp, &x).and_then(|_| std::fs::rename(&tmp, &base)).is_ok() {
                    let _ = std::fs::remove_file(&fallo);
                }
                b = Some(x);
            }
            None => {
                let _ = std::fs::write(&fallo, b"");
                return Err(error(StatusCode::NOT_FOUND, "Sin icono"));
            }
        }
    }
    let b = b.unwrap_or_default();
    let tipo = tipo_imagen(&b).ok_or_else(|| error(StatusCode::NOT_FOUND, "Sin icono"))?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, tipo),
            (axum::http::header::CACHE_CONTROL, "private, max-age=86400"),
            (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            // Un SVG abierto aparte no puede ejecutar nada
            (axum::http::header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        ],
        b,
    )
        .into_response())
}

/// Para «Fijar en el menú»: nombre para mostrar, puertos publicados (TCP) e icono (tienda o etiqueta).
pub(crate) async fn datos_para_acceso(e: &Estado, id: &str) -> R<(String, String, Vec<u16>, Option<String>)> {
    hay_docker()?;
    let c = contenedor(id).await?;
    let mut v = vista_contenedor(&c);
    if red_del_equipo(&c) {
        completar_puertos(&c, &mut v, &escuchas().await);
    }
    let nombre = v["nombre"].as_str().unwrap_or("").to_string();
    let mostrar = v["servicio"].as_str().or(v["proyecto"].as_str()).unwrap_or(&nombre).to_string();
    let mut puertos: Vec<u16> = v["puertos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["interno"].as_str().is_some_and(|i| i.ends_with("/tcp")))
        .filter_map(|p| p["publico"].as_str()?.parse().ok())
        .collect();
    puertos.sort_unstable();
    puertos.dedup();
    let tienda = v["proyecto"].as_str().and_then(|p| crate::tienda::iconos_por_proyecto(e).get(p).cloned());
    let icono = tienda.or_else(|| icono_de_etiqueta(&c["Config"]["Labels"]));
    Ok((nombre, mostrar, puertos, icono))
}

/// Puerto del equipo → nombre del contenedor que lo publica (para la vista de Red).
pub(crate) async fn puertos_publicados() -> HashMap<u16, String> {
    let mut m = HashMap::new();
    if !std::path::Path::new("/var/run/docker.sock").exists() {
        return m;
    }
    for c in todos().await.unwrap_or_default() {
        let v = vista_contenedor(&c);
        for p in v["puertos"].as_array().into_iter().flatten() {
            if let Some(n) = p["publico"].as_str().and_then(|x| x.parse::<u16>().ok()) {
                m.insert(n, v["nombre"].as_str().unwrap_or("").to_string());
            }
        }
    }
    m
}

/// Contenedores con la red del equipo (`network_mode: host`): Docker no sabe qué puertos usan. Se buscan los
/// puertos TCP en escucha (del ayudante, que puede ver los procesos) cuyo proceso es de ese contenedor: los procesos
/// de un contenedor son los de su grupo de control (`/proc/<pid>/cgroup` → `cgroup.procs`).
fn pids_del_contenedor(c: &Value) -> std::collections::HashSet<u32> {
    let mut v = std::collections::HashSet::new();
    let Some(pid) = c["State"]["Pid"].as_u64().filter(|p| *p > 0) else { return v };
    v.insert(pid as u32);
    let grupo = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    if let Some(ruta) = grupo.lines().find_map(|l| l.strip_prefix("0::")) {
        let procs = std::fs::read_to_string(format!("/sys/fs/cgroup{}/cgroup.procs", ruta.trim())).unwrap_or_default();
        v.extend(procs.lines().filter_map(|x| x.trim().parse::<u32>().ok()));
    }
    v
}

fn red_del_equipo(c: &Value) -> bool {
    c["HostConfig"]["NetworkMode"].as_str() == Some("host")
}

/// Puertos en escucha del equipo con sus procesos (vacío si el ayudante no responde).
async fn escuchas() -> Vec<Value> {
    crate::ayudante::pedir("puertos", json!({}), std::time::Duration::from_secs(10)).await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

/// Añade a la vista de un contenedor con red del equipo sus puertos TCP en escucha (`"red_equipo": true`).
fn completar_puertos(c: &Value, v: &mut Value, escuchas: &[Value]) {
    if !red_del_equipo(c) || c["State"]["Running"] != true {
        return;
    }
    let pids = pids_del_contenedor(c);
    let mut vistos = std::collections::BTreeMap::new();
    for e in escuchas.iter().filter(|e| e["proto"] == "tcp") {
        let suyo = e["pids"].as_array().into_iter().flatten().filter_map(|p| p.as_u64()).any(|p| pids.contains(&(p as u32)));
        if let (true, Some(n)) = (suyo, e["puerto"].as_u64()) {
            let dir = e["direccion"].as_str().unwrap_or("").to_string();
            // Uno por puerto; si escucha en todas las direcciones y además en una concreta, gana «todas».
            let todas = dir == "0.0.0.0" || dir == "*" || dir == "::";
            let ent = vistos.entry(n).or_insert((dir.clone(), todas));
            if todas && !ent.1 {
                *ent = (dir, true);
            }
        }
    }
    let l = vistos.into_iter().map(|(n, (dir, todas))| {
        let ip = if todas { "0.0.0.0".to_string() } else { dir };
        json!({ "interno": format!("{n}/tcp"), "ip": ip, "publico": n.to_string(), "red_equipo": true })
    });
    if let Some(a) = v["puertos"].as_array_mut() {
        a.extend(l);
    }
    v["red_equipo"] = json!(true);
}

async fn todos() -> Result<Vec<Value>, String> {
    let ids: Vec<String> = docker(&["ps", "-aq", "--no-trunc"]).await?.lines().map(String::from).collect();
    Ok(inspeccionar(&ids).await)
}

pub async fn contenedores(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let crudos = todos().await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let es = if crudos.iter().any(red_del_equipo) { escuchas().await } else { vec![] };
    let mut v: Vec<Value> = crudos.iter().map(|c| { let mut x = vista_contenedor(c); completar_puertos(c, &mut x, &es); x }).collect();
    iconos_tienda(&e, &mut v, "proyecto");
    v.sort_by(|a, b| (a["proyecto"].as_str().unwrap_or("~"), a["nombre"].as_str()).cmp(&(b["proyecto"].as_str().unwrap_or("~"), b["nombre"].as_str())));
    Ok(Json(json!(v)))
}

/// Consumo de cada contenedor encendido (tarda un par de segundos: Docker mide un intervalo).
pub async fn estadisticas(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let s = docker(&["stats", "--no-stream", "--no-trunc", "--format", "{{json .}}"]).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let num = |x: &Value| x.as_str().unwrap_or("").trim_end_matches('%').trim().parse::<f64>().ok();
    Ok(Json(json!(lineas_json(&s)
        .iter()
        .map(|x| json!({
            "id": x["ID"].as_str().unwrap_or("").chars().take(12).collect::<String>(),
            "nombre": x["Name"], "cpu": num(&x["CPUPerc"]), "memoria_pct": num(&x["MemPerc"]),
            "memoria": x["MemUsage"], "red": x["NetIO"], "disco": x["BlockIO"], "procesos": x["PIDs"],
        }))
        .collect::<Vec<_>>())))
}

async fn contenedor(id: &str) -> R<Value> {
    if !id_valido(id) {
        return Err(error(StatusCode::BAD_REQUEST, "Contenedor no válido"));
    }
    inspeccionar(&[id.to_string()]).await.into_iter().next().ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese contenedor no existe"))
}

pub async fn ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let c = contenedor(&id).await?;
    let mut v = vista_contenedor(&c);
    if red_del_equipo(&c) {
        completar_puertos(&c, &mut v, &escuchas().await);
    }
    iconos_tienda(&e, std::slice::from_mut(&mut v), "proyecto");
    v["comando"] = c["Config"]["Cmd"].clone();
    v["variables"] = json!(c["Config"]["Env"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).map(|x| x.split('=').next().unwrap_or("")).collect::<Vec<_>>()).unwrap_or_default());
    Ok(Json(v))
}

pub async fn accion(State(e): State<Estado>, h: HeaderMap, Path((id, que)): Path<(String, String)>) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let c = contenedor(&id).await?;
    let v = vista_contenedor(&c);
    if let Some(m) = v["protegido"].as_str() {
        return Err(error(StatusCode::FORBIDDEN, m));
    }
    let completo = c["Id"].as_str().unwrap_or("").to_string();
    let args: Vec<&str> = match que.as_str() {
        "iniciar" => vec!["start", &completo],
        "detener" => vec!["stop", "-t", "15", &completo],
        "reiniciar" => vec!["restart", "-t", "15", &completo],
        "pausar" => vec!["pause", &completo],
        "reanudar" => vec!["unpause", &completo],
        _ => return Err(error(StatusCode::NOT_FOUND, "Acción no válida")),
    };
    docker(&args).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    let c = contenedor(&completo).await?;
    Ok(Json(vista_contenedor(&c)))
}

// ---------- Para los agentes (`crewdeck-docker`, 2026-12-24) ----------

/// ¿Lo puede ver o tocar un agente? Nunca los de Crewdeck (agentes, proxy, complementos) ni los protegidos.
fn ajeno_a_crewdeck(v: &Value) -> bool {
    v["protegido"].is_null() && !v["nombre"].as_str().unwrap_or("crewdeck-").starts_with("crewdeck-")
}

/// Los contenedores que ve un agente, como en el panel.
pub(crate) async fn para_agentes() -> Result<Vec<Value>, String> {
    let mut v: Vec<Value> = todos().await?.iter().map(vista_contenedor).filter(ajeno_a_crewdeck).collect();
    v.sort_by(|a, b| a["nombre"].as_str().cmp(&b["nombre"].as_str()));
    Ok(v)
}

/// Un contenedor por su nombre exacto (o su id corto), si un agente lo puede ver.
pub(crate) async fn de_agente(nombre: &str) -> Result<Value, String> {
    para_agentes().await?.into_iter().find(|c| c["nombre"] == nombre || c["id"] == nombre).ok_or_else(|| format!("No hay ningún contenedor «{nombre}» que puedas ver. Míralos con: crewdeck-docker lista"))
}

/// iniciar, detener o reiniciar (con el id que da `de_agente`).
pub(crate) async fn accion_de_agente(id: &str, que: &str) -> Result<(), String> {
    if !id_valido(id) {
        return Err("Contenedor no válido".into());
    }
    let args: Vec<&str> = match que {
        "iniciar" => vec!["start", id],
        "detener" => vec!["stop", "-t", "15", id],
        "reiniciar" => vec!["restart", "-t", "15", id],
        _ => return Err("Acción no válida".into()),
    };
    docker(&args).await.map(|_| ())
}

/// Sus últimas líneas de registro, con lo que parece una clave tapado.
pub(crate) async fn registros_de_agente(id: &str, n: u32) -> Result<Vec<String>, String> {
    if !id_valido(id) {
        return Err("Contenedor no válido".into());
    }
    ultimas_lineas(id, n).await.map(|v| v.iter().map(|l| tapar_claves(l)).collect()).map_err(|x| x.1)
}

/// Para la terminal: el contenedor debe existir, estar en marcha y no ser de un agente. Devuelve su id completo.
pub async fn contenedor_para_terminal(id: &str) -> R<String> {
    hay_docker()?;
    if !id_valido(id) {
        return Err(error(StatusCode::BAD_REQUEST, "Id no válido"));
    }
    let c = contenedor(id).await?;
    let v = vista_contenedor(&c);
    if let Some(m) = v["protegido"].as_str() {
        return Err(error(StatusCode::FORBIDDEN, m));
    }
    if c["State"]["Running"] != true || c["State"]["Paused"] == true {
        return Err(error(StatusCode::CONFLICT, "El contenedor no está funcionando: inícialo primero"));
    }
    Ok(c["Id"].as_str().unwrap_or("").to_string())
}

/// Borra el contenedor (no sus volúmenes). Si está encendido hay que detenerlo antes.
pub async fn borrar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let c = contenedor(&id).await?;
    if let Some(m) = vista_contenedor(&c)["protegido"].as_str() {
        return Err(error(StatusCode::FORBIDDEN, m));
    }
    if c["State"]["Running"].as_bool() == Some(true) {
        return Err(error(StatusCode::CONFLICT, "Detén el contenedor antes de borrarlo"));
    }
    docker(&["rm", c["Id"].as_str().unwrap_or("")]).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Lineas {
    lineas: Option<u32>,
}

/// Últimas líneas del registro (salida y errores juntos, con hora).
pub async fn registros(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Query(q): Query<Lineas>) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let c = contenedor(&id).await?;
    // docker logs manda la salida del contenedor por stdout y sus errores por stderr: se juntan por la hora.
    let v = ultimas_lineas(c["Id"].as_str().unwrap_or(""), q.lineas.unwrap_or(200)).await?;
    Ok(Json(json!({ "lineas": v })))
}

async fn ultimas_lineas(id_completo: &str, n: u32) -> R<Vec<String>> {
    let n = n.clamp(1, 5000).to_string();
    let s = tokio::time::timeout(
        Duration::from_secs(30),
        Command::new("docker").args(["logs", "--timestamps", "--tail", &n, id_completo]).stdin(Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| error(StatusCode::GATEWAY_TIMEOUT, "Docker tardó demasiado"))?
    .map_err(|e| error(StatusCode::BAD_GATEWAY, &e.to_string()))?;
    let mut v: Vec<String> = String::from_utf8_lossy(&s.stdout).lines().chain(String::from_utf8_lossy(&s.stderr).lines()).map(String::from).collect();
    v.sort();
    Ok(v)
}

/// Tapa lo que parece una clave en una línea de registro (`password=…`, `token: …`, `Bearer …`, `user:pass@`).
pub fn tapar_claves(l: &str) -> String {
    const CLAVES: [&str; 9] = ["password", "passwd", "contrasena", "contraseña", "secret", "token", "api_key", "apikey", "authorization"];
    let mut out = String::with_capacity(l.len());
    let bajo = l.to_lowercase();
    let b = l.as_bytes();
    let mut i = 0;
    while i < l.len() {
        let hallada = CLAVES.iter().find(|k| bajo[i..].starts_with(*k));
        if let Some(k) = hallada {
            let mut j = i + k.len();
            // Resto de la palabra (p. ej. «_hash», «s»), luego separador (= : espacios comillas).
            while j < l.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let ini_sep = j;
            while j < l.len() && matches!(b[j], b'=' | b':' | b' ' | b'"' | b'\'') {
                j += 1;
            }
            if j > ini_sep && l[ini_sep..j].contains(['=', ':']) {
                // «Bearer» o «Basic» delante del valor se conservan.
                for pre in ["bearer ", "basic "] {
                    if bajo[j..].starts_with(pre) {
                        j += pre.len();
                    }
                }
                let mut f = j;
                while f < l.len() && !matches!(b[f], b' ' | b'"' | b'\'' | b',' | b';' | b'&' | b'}') {
                    f += 1;
                }
                if f > j {
                    out.push_str(&l[i..j]);
                    out.push_str("[oculto]");
                    i = f;
                    continue;
                }
            }
            out.push_str(&l[i..ini_sep]);
            i = ini_sep;
            continue;
        }
        if bajo[i..].starts_with("bearer ") {
            let j = i + 7;
            let mut f = j;
            while f < l.len() && !matches!(b[f], b' ' | b'"' | b'\'' | b',') {
                f += 1;
            }
            out.push_str(&l[i..j]);
            if f > j {
                out.push_str("[oculto]");
            }
            i = f;
            continue;
        }
        // usuario:clave@ en direcciones (postgres://u:clave@host).
        if bajo[i..].starts_with("://") {
            let j = i + 3;
            let fin = l[j..].find(|c: char| c.is_whitespace() || c == '/' || c == '"').map(|x| j + x).unwrap_or(l.len());
            if let Some(arroba) = l[j..fin].rfind('@') {
                let cred = &l[j..j + arroba];
                if let Some(dos) = cred.find(':') {
                    out.push_str(&l[i..j + dos + 1]);
                    out.push_str("[oculto]");
                    i = j + arroba;
                    continue;
                }
            }
        }
        let c = l[i..].chars().next().unwrap_or(' ');
        out.push(c);
        i += c.len_utf8();
    }
    out
}

#[derive(Deserialize)]
pub struct PedirRevision {
    sala: i64,
    agente: Option<i64>,
    #[serde(default)]
    nota: String,
    lineas: Option<u32>,
}

/// «Pedir a un agente que lo revise» (DISENO §5.18): manda a una sala el estado del contenedor y sus últimos registros
/// (adjuntos, con lo que parece una clave tapado). El agente diagnostica en la sala; si propone cambios, pasan por la aprobación normal.
pub async fn pedir_revision(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>, Json(p): Json<PedirRevision>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    hay_docker()?;
    if !id_valido(&id) {
        return Err(error(StatusCode::BAD_REQUEST, "Id no válido"));
    }
    let agentes = crate::chat::agentes_sala(&e, p.sala)?;
    if agentes.is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Esa sala no tiene agentes"));
    }
    let agente = match p.agente {
        Some(a) => agentes.iter().find(|x| x.0 == a).cloned().ok_or_else(|| error(StatusCode::BAD_REQUEST, "Ese agente no está en la sala"))?,
        None => agentes[0].clone(),
    };
    if p.nota.len() > 4000 {
        return Err(error(StatusCode::BAD_REQUEST, "La nota es demasiado larga"));
    }
    let c = contenedor(&id).await?;
    let v = vista_contenedor(&c);
    let completo = c["Id"].as_str().unwrap_or("").to_string();
    let lineas = ultimas_lineas(&completo, p.lineas.unwrap_or(300)).await?;
    let nombre = v["nombre"].as_str().unwrap_or("contenedor").to_string();
    let st = &c["State"];
    let mut ficha = format!(
        "Contenedor: {nombre}\nImagen: {}\nEstado: {}{}\nCódigo de salida: {}\nReinicios: {}\nPolítica de reinicio: {}\nIniciado: {}\nTerminado: {}\n",
        v["imagen"].as_str().unwrap_or("?"),
        st["Status"].as_str().unwrap_or("?"),
        st["Health"]["Status"].as_str().map(|s| format!(" (salud: {s})")).unwrap_or_default(),
        st["ExitCode"],
        c["RestartCount"],
        c["HostConfig"]["RestartPolicy"]["Name"].as_str().unwrap_or("no"),
        st["StartedAt"].as_str().unwrap_or("?"),
        st["FinishedAt"].as_str().unwrap_or("?"),
    );
    if let Some(err) = st["Error"].as_str().filter(|x| !x.is_empty()) {
        ficha.push_str(&format!("Error de Docker: {}\n", tapar_claves(err)));
    }
    if let Some(pr) = v["proyecto"].as_str() {
        ficha.push_str(&format!("Proyecto compose: {pr} (servicio {})\n", v["servicio"].as_str().unwrap_or("?")));
    }
    for pu in v["puertos"].as_array().into_iter().flatten() {
        ficha.push_str(&format!("Puerto: {} → {}\n", pu["interno"].as_str().unwrap_or(""), pu["publico"].as_str().unwrap_or("sin publicar")));
    }
    for m in v["montajes"].as_array().into_iter().flatten() {
        ficha.push_str(&format!("Montaje: {} → {}{}\n", m["origen"].as_str().or(m["nombre"].as_str()).unwrap_or(""), m["destino"].as_str().unwrap_or(""), if m["escritura"] == false { " (solo lectura)" } else { "" }));
    }
    let vars: Vec<&str> = c["Config"]["Env"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).map(|x| x.split('=').next().unwrap_or("")).collect();
    if !vars.is_empty() {
        ficha.push_str(&format!("Variables (solo nombres; los valores no se mandan): {}\n", vars.join(", ")));
    }
    let registro: String = lineas.iter().map(|l| tapar_claves(l) + "\n").collect();
    let archivo = format!("{ficha}\n--- Últimas {} líneas del registro (lo que parecía una clave va como [oculto]) ---\n{registro}", lineas.len());
    let adj = crate::chat::adjunto_interno(&e, &format!("revision-{nombre}.txt"), archivo.as_bytes())?;
    let nota = p.nota.trim();
    let texto = format!(
        "@{} ¿Puedes revisar el contenedor «{nombre}»? Está {}. Te adjunto su estado y las últimas {} líneas del registro.{}\n\nDime qué crees que pasa. Si propones cambiar algo, explícame qué y por qué antes de hacerlo.",
        agente.1,
        match st["Status"].as_str().unwrap_or("?") {
            "running" => "encendido".to_string(),
            "exited" => match st["ExitCode"].as_i64() {
                Some(c) if c != 0 => format!("detenido (código de salida {c})"),
                _ => "detenido".to_string(),
            },
            "restarting" => "reiniciándose una y otra vez".to_string(),
            "paused" => "en pausa".to_string(),
            "created" => "creado pero sin arrancar".to_string(),
            "dead" => "muerto (Docker no pudo pararlo bien)".to_string(),
            otro => otro.to_string(),
        },
        lineas.len(),
        if nota.is_empty() { String::new() } else { format!("\n\n{nota}") }
    );
    let r = crate::chat::escribir_como(&e, p.sala, &u, &texto, vec![agente.0], &[adj])?;
    Ok(Json(json!({ "sala": p.sala, "agente": agente.0, "mensaje": r["mensaje"] })))
}

#[cfg(test)]
mod pruebas_tapar {
    use super::tapar_claves;

    #[test]
    fn tapa() {
        assert_eq!(tapar_claves("DB_PASSWORD=hunter2 listo"), "DB_PASSWORD=[oculto] listo");
        assert_eq!(tapar_claves("token: abc.def"), "token: [oculto]");
        assert_eq!(tapar_claves("Authorization: Bearer xyz123"), "Authorization: Bearer [oculto]");
        assert_eq!(tapar_claves("conectando a postgres://app:s3cr3t@db:5432/x"), "conectando a postgres://app:[oculto]@db:5432/x");
        assert_eq!(tapar_claves("{\"password\":\"x1\",\"u\":1}"), "{\"password\":\"[oculto]\",\"u\":1}");
        assert_eq!(tapar_claves("Arrancando en el puerto 80, sin tokens"), "Arrancando en el puerto 80, sin tokens");
        assert_eq!(tapar_claves("contraseña incorrecta para ana"), "contraseña incorrecta para ana");
    }
}

/// Registro en vivo (SSE `linea`). El `docker logs -f` se termina cuando la página se va.
pub async fn registros_vivo(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> Result<Response, Error> {
    admin(&e, &h)?;
    hay_docker()?;
    let c = contenedor(&id).await?;
    let mut hijo = Command::new("docker")
        .args(["logs", "--timestamps", "--follow", "--tail", "0", c["Id"].as_str().unwrap_or("")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| error(StatusCode::BAD_GATEWAY, &e.to_string()))?;
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(512);
    for flujo in [hijo.stdout.take().map(|x| Box::new(x) as Box<dyn tokio::io::AsyncRead + Unpin + Send>), hijo.stderr.take().map(|x| Box::new(x) as _)].into_iter().flatten() {
        let tx = tx.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncBufReadExt;
            let mut l = tokio::io::BufReader::new(flujo).lines();
            while let Ok(Some(x)) = l.next_line().await {
                if tx.send(x).await.is_err() {
                    break;
                }
            }
        });
    }
    // El proceso vive mientras alguien escuche; al cerrarse el canal, se mata.
    tokio::spawn(async move {
        tx.closed().await;
        let _ = hijo.kill().await;
    });
    use tokio_stream::StreamExt;
    let flujo = tokio_stream::wrappers::ReceiverStream::new(rx).map(|l| Ok::<Event, std::convert::Infallible>(Event::default().event("linea").data(l)));
    Ok(Sse::new(flujo).keep_alive(KeepAlive::default()).into_response())
}

// ---------- imágenes, volúmenes y redes ----------

async fn en_uso() -> (HashSet<String>, HashMap<String, Vec<String>>) {
    let mut imagenes = HashSet::new();
    let mut volumenes: HashMap<String, Vec<String>> = HashMap::new();
    for c in todos().await.unwrap_or_default() {
        if let Some(i) = c["Image"].as_str() {
            imagenes.insert(i.to_string());
        }
        let nombre = c["Name"].as_str().unwrap_or("").trim_start_matches('/').to_string();
        for m in c["Mounts"].as_array().into_iter().flatten() {
            if let Some(v) = m["Name"].as_str() {
                volumenes.entry(v.to_string()).or_default().push(nombre.clone());
            }
        }
    }
    (imagenes, volumenes)
}

pub async fn imagenes(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let s = docker(&["image", "ls", "--no-trunc", "--format", "{{json .}}"]).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let (usadas, _) = en_uso().await;
    Ok(Json(json!(lineas_json(&s)
        .iter()
        .map(|x| {
            let id = x["ID"].as_str().unwrap_or("").to_string();
            json!({
                "id": id.trim_start_matches("sha256:").chars().take(12).collect::<String>(),
                "repositorio": x["Repository"], "etiqueta": x["Tag"], "tamano": x["Size"], "creada": x["CreatedSince"],
                "en_uso": usadas.contains(&id),
                "de_crewdeck": x["Repository"].as_str().is_some_and(|r| r.starts_with("crewdeck/")),
            })
        })
        .collect::<Vec<_>>())))
}

pub async fn borrar_imagen(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    if !id_valido(&id) {
        return Err(error(StatusCode::BAD_REQUEST, "Imagen no válida"));
    }
    let info = docker(&["image", "inspect", "--format", "{{.Id}} {{json .RepoTags}}", &id]).await.map_err(|_| error(StatusCode::NOT_FOUND, "Esa imagen no existe"))?;
    let (completo, etiquetas) = info.trim().split_once(' ').unwrap_or((info.trim(), "[]"));
    let etiquetas: Vec<String> = serde_json::from_str(etiquetas).unwrap_or_default();
    if etiquetas.iter().any(|t| t.starts_with("crewdeck/")) {
        return Err(error(StatusCode::FORBIDDEN, "Es una imagen de los agentes de Crewdeck"));
    }
    if en_uso().await.0.contains(completo) {
        return Err(error(StatusCode::CONFLICT, "La usa algún contenedor: bórralo antes"));
    }
    // Sin -f: si otra etiqueta o un contenedor la usa, Docker se niega.
    docker(&["image", "rm", &id]).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn volumenes(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let s = docker(&["volume", "ls", "--format", "{{json .}}"]).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let (_, usados) = en_uso().await;
    Ok(Json(json!(lineas_json(&s)
        .iter()
        .map(|x| {
            let n = x["Name"].as_str().unwrap_or("");
            json!({ "nombre": n, "driver": x["Driver"], "usado_por": usados.get(n).cloned().unwrap_or_default(), "protegido": volumen_protegido(n) })
        })
        .collect::<Vec<_>>())))
}

pub async fn borrar_volumen(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    if !id_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Volumen no válido"));
    }
    if volumen_protegido(&nombre) {
        return Err(error(StatusCode::FORBIDDEN, "Es el volumen de un agente: se borra al borrar el agente"));
    }
    if let Some(u) = en_uso().await.1.get(&nombre) {
        return Err(error(StatusCode::CONFLICT, &format!("Lo usa: {}", u.join(", "))));
    }
    docker(&["volume", "rm", &nombre]).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn redes(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let s = docker(&["network", "ls", "--format", "{{json .}}"]).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    Ok(Json(json!(lineas_json(&s).iter().map(|x| json!({ "id": x["ID"], "nombre": x["Name"], "driver": x["Driver"], "alcance": x["Scope"] })).collect::<Vec<_>>())))
}

/// Limpieza segura: imágenes sin etiqueta y sin uso, y la caché de construcción. Nunca volúmenes.
pub async fn limpiar(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_docker()?;
    let a = docker(&["image", "prune", "-f"]).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let b = docker(&["builder", "prune", "-f"]).await.unwrap_or_default();
    let liberado = |s: &str| s.lines().find(|l| l.contains("reclaimed")).and_then(|l| l.split(':').nth(1)).map(|x| x.trim().to_string()).unwrap_or_else(|| "0B".into());
    Ok(Json(json!({ "imagenes": liberado(&a), "cache": liberado(&b) })))
}

// ---------- proyectos compose ----------
// Cada proyecto gestionado vive en <datos>/compose/<nombre>/compose.yaml; las versiones anteriores, en versiones/.
// Los proyectos que Docker conoce pero no creó Crewdeck se listan (solo lectura del estado).

const MAX_VERSIONES: usize = 30;
const MAX_ARCHIVO: usize = 256 * 1024;

fn dir_compose(e: &Estado) -> std::path::PathBuf {
    e.0.config.datos.join("compose")
}

fn nombre_proyecto_valido(n: &str) -> bool {
    (1..=63).contains(&n.len())
        && n.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !n.starts_with("crewdeck")
}

async fn compose(dir: &std::path::Path, nombre: &str, archivo: &str, args: &[&str], segundos: u64) -> Result<String, String> {
    let mut todos = vec!["compose", "--project-name", nombre, "--project-directory", dir.to_str().unwrap_or(""), "--file", archivo];
    todos.extend_from_slice(args);
    let s = tokio::time::timeout(
        Duration::from_secs(segundos),
        Command::new("docker").args(&todos).current_dir(dir).stdin(Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| "docker compose tardó demasiado".to_string())?
    .map_err(|e| format!("No se pudo ejecutar docker compose: {e}"))?;
    // compose escribe su progreso por stderr incluso cuando todo va bien.
    let salida = format!("{}{}", String::from_utf8_lossy(&s.stdout), String::from_utf8_lossy(&s.stderr));
    let cola: String = salida.lines().rev().take(60).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    if s.status.success() { Ok(cola) } else { Err(if cola.trim().is_empty() { "docker compose falló".into() } else { cola }) }
}

/// Contraseña (y código) opcionales al aplicar o actualizar: hacen falta si el portero de Docker pide autorización.
#[derive(Deserialize, Default)]
pub struct Reautenticar {
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    /// El código del portero (TOTP propio del ayudante): ver `portero::conceder`.
    #[serde(default)]
    codigo_portero: String,
    /// El proyecto monta el socket de Docker: activar antes su Docker vigilado (con el mismo código del portero).
    #[serde(default)]
    activar_vigilado: bool,
}

fn reautenticar_de(b: &[u8]) -> Reautenticar {
    serde_json::from_slice(b).unwrap_or_default()
}

/// Un fallo de docker/compose. Si fue el portero de Docker (permisos especiales sin autorizar), 403 con `pide` y
/// `delicado`: la web pide la contraseña y vuelve a mandar lo mismo con `mi_contrasena`/`codigo`.
pub(crate) fn fallo_compose(m: String, codigo: StatusCode) -> Error {
    match crate::portero::rechazo(&m) {
        // El socket de Docker no se aprueba: lo que se ofrece es activar el Docker vigilado del proyecto.
        Some(d) if d.iter().any(|x| es_socket(x)) => Error(
            StatusCode::FORBIDDEN,
            "Este proyecto monta el socket de Docker. Al confirmar se activa su «Docker vigilado»: sus contenedores reciben un Docker propio, solo para sus propios contenedores, volúmenes y redes".into(),
            Some(json!({ "pide": "contrasena", "delicado": d, "portero": true, "vigilado": true })),
        ),
        // Lo prohibido (no se permite) no se arregla con la contraseña: se cambia el compose.
        Some(d) if d.iter().all(|x| x.starts_with("no se permite")) => error(StatusCode::FORBIDDEN, &format!("Docker no lo permite: {}", d.join("; "))),
        Some(d) => Error(
            StatusCode::FORBIDDEN,
            format!("Docker necesita tu autorización: {}", d.join("; ")),
            Some(json!({ "pide": "contrasena", "delicado": d, "portero": true })),
        ),
        None => error(codigo, &m),
    }
}

fn es_socket(x: &str) -> bool {
    x.contains("socket de Docker") && x.contains("Docker vigilado")
}

/// Con contraseña: la comprueba el núcleo (y el código), y el ayudante comprueba el código del portero (su propio TOTP)
/// y aprueba exactamente lo que acaba de rechazar para `clave` (`compose:<proyecto>`), lo que se enseñó en el 403.
/// Sin el código del portero (o la primera vez, para darlo de alta), 403 con `portero: true` (ver `portero::falta_codigo`).
pub(crate) async fn autorizar(e: &Estado, ip: std::net::IpAddr, yo: &crate::datos::Usuario, clave: &str, contrasena: &str, codigo: &str, codigo_portero: &str, motivo: &str) -> R<bool> {
    if contrasena.is_empty() || !crate::ayudante::disponible() {
        return Ok(false);
    }
    crate::api::exigir_reautenticacion(e, ip, yo, contrasena, codigo)?;
    let v = crate::portero::conceder(e, &yo.usuario, contrasena, codigo_portero, clave, motivo).await.map_err(|m| error(StatusCode::FORBIDDEN, &m))?;
    if let Some(x) = crate::portero::falta_codigo(&v, if yo.totp_activo { "contrasena_y_codigo" } else { "contrasena" }, None) {
        return Err(x);
    }
    Ok(true)
}

async fn hay_compose() -> R<()> {
    hay_docker()?;
    docker(&["compose", "version", "--short"]).await.map(|_| ()).map_err(|_| error(StatusCode::SERVICE_UNAVAILABLE, "Falta el complemento docker compose (paquete docker-compose-v2 o docker-compose)"))
}

/// Comprueba el archivo con `docker compose config` antes de guardarlo.
async fn validar_compose(dir: &std::path::Path, nombre: &str, texto: &str) -> R<()> {
    if texto.len() > MAX_ARCHIVO {
        return Err(error(StatusCode::PAYLOAD_TOO_LARGE, "El archivo compose es demasiado grande"));
    }
    std::fs::create_dir_all(dir).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    let tmp = dir.join(".compose-revisar.yaml");
    std::fs::write(&tmp, texto).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    let r = compose(dir, nombre, ".compose-revisar.yaml", &["config", "--quiet"], 30).await;
    let _ = std::fs::remove_file(&tmp);
    r.map(|_| ()).map_err(|m| error(StatusCode::BAD_REQUEST, &format!("El archivo compose no es válido: {m}")))
}

fn guardar_compose(dir: &std::path::Path, texto: &str) -> Result<(), String> {
    let actual = dir.join("compose.yaml");
    if actual.exists() {
        let v = dir.join("versiones");
        std::fs::create_dir_all(&v).map_err(|e| e.to_string())?;
        let marca = marca_tiempo();
        std::fs::copy(&actual, v.join(format!("{marca}.yaml"))).map_err(|e| e.to_string())?;
        let mut viejas = versiones(dir);
        while viejas.len() > MAX_VERSIONES {
            if let Some(x) = viejas.pop() {
                let _ = std::fs::remove_file(v.join(format!("{x}.yaml")));
            }
        }
    }
    let tmp = dir.join(".compose-nuevo.yaml");
    std::fs::write(&tmp, texto).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &actual).map_err(|e| e.to_string())
}

/// Marca de tiempo UTC AAAAMMDD-HHMMSS-mmm (ordenable).
pub fn marca_tiempo() -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let (s, milis) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (dias, resto) = (s.div_euclid(86400), s.rem_euclid(86400));
    // Días desde 1970 a fecha civil (algoritmo de Howard Hinnant).
    let z = dias + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}-{milis:03}", resto / 3600, resto % 3600 / 60, resto % 60)
}

/// Versiones anteriores, de la más nueva a la más vieja.
fn versiones(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join("versiones"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|x| x.file_name().to_str().and_then(|n| n.strip_suffix(".yaml")).map(String::from))
        .collect();
    v.sort_by(|a, b| b.cmp(a));
    v
}

/// Para la tienda: crea un proyecto nuevo con este compose (y un archivo de datos extra), lo valida y lo arranca.
/// Si no arranca, el proyecto queda creado (detenido) para que se vea el error y se pueda corregir o quitar.
/// Marca de un proyecto de la tienda que se creó pero aún no arrancó.
pub(crate) const SIN_ARRANCAR: &str = ".sin-arrancar";

pub(crate) async fn instalar_proyecto(e: &Estado, nombre: &str, texto: &str, extra: (&str, &str)) -> R<String> {
    hay_compose().await?;
    if !nombre_proyecto_valido(nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre de proyecto no válido"));
    }
    let d = dir_compose(e).join(nombre);
    let ya_en_docker = docker(&["compose", "ls", "--all", "--format", "json"]).await.ok().and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()).unwrap_or_default().iter().any(|p| p["Name"].as_str() == Some(nombre));
    // Segunda auditoría: si el portero pidió autorización, la web vuelve a mandar la misma instalación con el código del
    // portero. Si el proyecto lo dejó a medias esta misma app (mismo archivo extra de la tienda) y no tiene nada en
    // marcha, se sigue donde se quedó en vez de decir que ya existe.
    let misma_app = |a: &str, b: &str| {
        let (a, b) = (serde_json::from_str::<Value>(a).unwrap_or_default(), serde_json::from_str::<Value>(b).unwrap_or_default());
        a["tienda"] == b["tienda"] && a["app"] == b["app"] && !a["app"].is_null()
    };
    let a_medias = d.join("compose.yaml").exists()
        && std::fs::read_to_string(d.join(extra.0)).is_ok_and(|x| misma_app(&x, extra.1))
        && !contenedores_de(&todos().await.unwrap_or_default(), nombre).iter().any(|c| c["State"]["Running"] == true);
    if (d.join("compose.yaml").exists() || ya_en_docker) && !a_medias {
        return Err(error(StatusCode::CONFLICT, "Ya hay un proyecto con ese nombre (¿ya está instalada?)"));
    }
    if let Err(x) = validar_compose(&d, nombre, texto).await {
        if !a_medias {
            let _ = std::fs::remove_dir(&d);
        }
        return Err(x);
    }
    guardar_compose(&d, texto).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    let _ = std::fs::write(d.join(extra.0), extra.1);
    // Hasta que arranque, la tienda no la da por instalada (ver `tienda::instaladas_con_datos`): si el portero la
    // rechaza, el botón sigue siendo «Instalar» y al volver se sigue donde se quedó.
    let marca = d.join(SIN_ARRANCAR);
    let _ = std::fs::write(&marca, "");
    let r = compose(&d, nombre, "compose.yaml", &["up", "--detach", "--remove-orphans", "--quiet-pull"], 20 * 60).await;
    if r.is_ok() {
        let _ = std::fs::remove_file(&marca);
    }
    r.map_err(|m| match fallo_compose(m, StatusCode::BAD_GATEWAY) {
        Error(StatusCode::BAD_GATEWAY, m, x) => Error(StatusCode::BAD_GATEWAY, format!("Se creó el proyecto pero no arrancó: {m}"), x),
        Error(c, m, x) => Error(c, format!("Se creó el proyecto pero no arrancó. {m} (Docker → Proyectos → Aplicar)"), x),
    })
}

pub(crate) fn dir_proyectos(e: &Estado) -> std::path::PathBuf {
    dir_compose(e)
}

pub(crate) fn proyecto_valido(n: &str) -> bool {
    nombre_proyecto_valido(n)
}

pub(crate) fn proyecto_gestionado(e: &Estado, nombre: &str) -> R<std::path::PathBuf> {
    if !nombre_proyecto_valido(nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre de proyecto no válido"));
    }
    let d = dir_compose(e).join(nombre);
    if !d.join("compose.yaml").is_file() {
        return Err(error(StatusCode::NOT_FOUND, "Ese proyecto no lo gestiona Crewdeck"));
    }
    Ok(d)
}

pub async fn proyectos(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_compose().await?;
    let s = docker(&["compose", "ls", "--all", "--format", "json"]).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    let docker_ls: Vec<Value> = serde_json::from_str(&s).unwrap_or_default();
    let mut v: Vec<Value> = vec![];
    let mut vistos = HashSet::new();
    for x in std::fs::read_dir(dir_compose(&e)).into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        if !nombre_proyecto_valido(&n) || !x.path().join("compose.yaml").is_file() {
            continue;
        }
        let d = docker_ls.iter().find(|p| p["Name"].as_str() == Some(&n));
        v.push(json!({ "nombre": n, "gestionado": true, "estado": d.map(|p| p["Status"].clone()).unwrap_or(json!("sin crear")), "versiones": versiones(&x.path()).len() }));
        vistos.insert(n);
    }
    for p in &docker_ls {
        let n = p["Name"].as_str().unwrap_or("").to_string();
        if !vistos.contains(&n) {
            v.push(json!({ "nombre": n, "gestionado": false, "estado": p["Status"], "archivo": p["ConfigFiles"] }));
        }
    }
    iconos_tienda(&e, &mut v, "nombre");
    v.sort_by(|a, b| a["nombre"].as_str().cmp(&b["nombre"].as_str()));
    Ok(Json(json!(v)))
}

#[derive(Deserialize)]
pub struct NuevoProyecto {
    nombre: Option<String>,
    archivo: String,
    /// Solo si el compose pide algo que da root (ver `tienda::delicado_para_admin`): contraseña y código TOTP.
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
}

/// Un compose con permisos de root en la práctica vuelve a pedir la contraseña y el segundo factor (como la terminal):
/// con una cookie robada no se consigue root por aquí.
/// Devuelve si hubo que pedirla (entonces el portero de Docker abre la ventana del proyecto: ver `autorizar`).
fn exigir_si_delicado(e: &Estado, ip: std::net::IpAddr, u: &crate::datos::Usuario, nombre: &str, archivo: &str, contrasena: &str, codigo: &str) -> R<bool> {
    let d = crate::tienda::delicado_para_admin(archivo, &crate::tienda::Lugar::de(e, nombre));
    if d.is_empty() {
        return Ok(false);
    }
    crate::api::exigir_reautenticacion(e, ip, u, contrasena, codigo).map_err(|mut x| {
        if let Some(v) = x.2.as_mut() {
            v["delicado"] = json!(d);
        }
        x
    })?;
    Ok(true)
}

pub async fn crear_proyecto(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(b): Json<NuevoProyecto>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    hay_compose().await?;
    let nombre = b.nombre.unwrap_or_default().trim().to_string();
    if !nombre_proyecto_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre no válido: minúsculas, números, - y _ (máx. 63), sin empezar por «crewdeck»"));
    }
    // Segunda auditoría: el portero ya no abre aquí una ventana para el proyecto; lo especial se autoriza al aplicarlo,
    // con el código del portero y tal cual lo rechazó.
    exigir_si_delicado(&e, dir.ip(), &yo, &nombre, &b.archivo, &b.mi_contrasena, &b.codigo)?;
    let d = dir_compose(&e).join(&nombre);
    let ya_en_docker = docker(&["compose", "ls", "--all", "--format", "json"]).await.ok().and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()).unwrap_or_default().iter().any(|p| p["Name"].as_str() == Some(&nombre));
    if d.join("compose.yaml").exists() || ya_en_docker {
        return Err(error(StatusCode::CONFLICT, "Ya existe un proyecto con ese nombre"));
    }
    if let Err(x) = validar_compose(&d, &nombre, &b.archivo).await {
        let _ = std::fs::remove_dir(&d); // la carpeta recién creada, vacía
        return Err(x);
    }
    guardar_compose(&d, &b.archivo).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok((StatusCode::CREATED, Json(json!({ "nombre": nombre }))))
}

pub async fn ver_proyecto(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let d = proyecto_gestionado(&e, &nombre)?;
    let archivo = std::fs::read_to_string(d.join("compose.yaml")).unwrap_or_default();
    let mut contenedores: Vec<Value> = contenedores_de(&todos().await.unwrap_or_default(), &nombre).iter().map(vista_contenedor).collect();
    iconos_tienda(&e, &mut contenedores, "proyecto");
    let puede_volver = d.join("anterior.json").is_file();
    let icono = crate::tienda::iconos_por_proyecto(&e).remove(&nombre);
    Ok(Json(json!({ "nombre": nombre, "icono": icono, "archivo": archivo, "versiones": versiones(&d), "contenedores": contenedores, "puede_volver": puede_volver })))
}

#[derive(Deserialize)]
pub struct CambioProyecto {
    archivo: String,
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
}

/// Guarda una nueva versión del archivo (no la aplica: para eso, `aplicar`).
pub async fn cambiar_proyecto(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(nombre): Path<String>, Json(b): Json<CambioProyecto>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    hay_compose().await?;
    let d = proyecto_gestionado(&e, &nombre)?;
    let actual = std::fs::read_to_string(d.join("compose.yaml")).unwrap_or_default();
    if actual == b.archivo {
        return Ok(Json(json!({ "ok": true, "sin_cambios": true })));
    }
    // Solo si el cambio añade algo delicado que no estaba (las apps de la tienda ya aceptadas no lo vuelven a pedir).
    let lugar = crate::tienda::Lugar::de(&e, &nombre);
    let antes = crate::tienda::delicado_para_admin(&actual, &lugar);
    if crate::tienda::delicado_para_admin(&b.archivo, &lugar).iter().any(|x| !antes.contains(x)) {
        exigir_si_delicado(&e, dir.ip(), &yo, &nombre, &b.archivo, &b.mi_contrasena, &b.codigo)?;
    }
    validar_compose(&d, &nombre, &b.archivo).await?;
    guardar_compose(&d, &b.archivo).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(json!({ "ok": true, "versiones": versiones(&d) })))
}

pub async fn ver_version(State(e): State<Estado>, h: HeaderMap, Path((nombre, version)): Path<(String, String)>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let d = proyecto_gestionado(&e, &nombre)?;
    if !versiones(&d).contains(&version) {
        return Err(error(StatusCode::NOT_FOUND, "Esa versión no existe"));
    }
    let archivo = std::fs::read_to_string(d.join("versiones").join(format!("{version}.yaml"))).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    Ok(Json(json!({ "version": version, "archivo": archivo })))
}

/// aplicar = `up -d --remove-orphans` (puede tardar: descarga imágenes); detener; reiniciar.
/// Con `mi_contrasena`/`codigo` en el cuerpo (si el portero pidió autorización) se autoriza antes de aplicar.
pub async fn accion_proyecto(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path((nombre, que)): Path<(String, String)>, cuerpo: axum::body::Bytes) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    hay_compose().await?;
    let d = proyecto_gestionado(&e, &nombre)?;
    let b = reautenticar_de(&cuerpo);
    if que == "aplicar" && b.activar_vigilado && !b.mi_contrasena.is_empty() {
        // Un solo paso con un solo código: la contraseña se comprueba aquí una vez; el ayudante activa el Docker
        // vigilado con el código del portero y, para este proyecto, lo da por bueno unos minutos (ver `portero::SEGUIR`).
        if !crate::portero::proyecto_vigilable(&nombre) {
            return Err(error(StatusCode::BAD_REQUEST, "El nombre del proyecto no vale para el Docker vigilado (solo minúsculas, números, - y _)"));
        }
        crate::api::exigir_reautenticacion(&e, dir.ip(), &yo, &b.mi_contrasena, &b.codigo)?;
        let delicado = json!([format!("Los contenedores del proyecto {nombre} podrán manejar Docker, solo para sus propios contenedores, volúmenes y redes, con las mismas reglas del portero")]);
        crate::docker_vigilado::cambiar_ya(&e, &yo, &nombre, true, &b.mi_contrasena, &b.codigo_portero, &delicado).await?;
        // Lo especial que pida después (red del equipo, dispositivos…) se enseña y se aprueba aparte: el portero solo
        // aprueba lo que el administrador ha visto. Ese segundo paso no pide otro código (ver `portero::SEGUIR`).
    } else if que == "aplicar" {
        autorizar(&e, dir.ip(), &yo, &format!("compose:{nombre}"), &b.mi_contrasena, &b.codigo, &b.codigo_portero, "aplicar proyecto").await?;
    }
    let (args, segundos): (&[&str], u64) = match que.as_str() {
        "aplicar" => (&["up", "--detach", "--remove-orphans", "--quiet-pull"], 15 * 60),
        "detener" => (&["stop", "--timeout", "15"], 120),
        "reiniciar" => (&["restart", "--timeout", "15"], 180),
        _ => return Err(error(StatusCode::NOT_FOUND, "Acción no válida")),
    };
    let salida = compose(&d, &nombre, "compose.yaml", args, segundos).await.map_err(|m| fallo_compose(m, StatusCode::CONFLICT))?;
    if que == "aplicar" {
        let _ = std::fs::remove_file(d.join(SIN_ARRANCAR));
    }
    Ok(Json(json!({ "ok": true, "salida": salida })))
}

fn contenedores_de(v: &[Value], proyecto: &str) -> Vec<Value> {
    v.iter().filter(|c| c["Config"]["Labels"]["com.docker.compose.project"].as_str() == Some(proyecto)).cloned().collect()
}

/// actualizar: guarda las imágenes actuales (etiqueta `crewdeck-anterior/<proyecto>:<servicio>`, para que la limpieza
/// no las borre), descarga las nuevas y recrea. `volver` devuelve cada etiqueta a la imagen guardada y recrea.
pub async fn actualizar_proyecto(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(nombre): Path<String>, cuerpo: axum::body::Bytes) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let b = reautenticar_de(&cuerpo);
    autorizar(&e, dir.ip(), &yo, &format!("compose:{nombre}"), &b.mi_contrasena, &b.codigo, &b.codigo_portero, "actualizar proyecto").await?;
    actualizar_interno(&e, &nombre, None).await.map(Json)
}

/// Actualiza un proyecto: aparta las imágenes actuales (para volver), baja las nuevas y lo aplica.
/// Con `nuevo_compose` (actualización desde la tienda) también cambia el compose y recuerda cuál había, para que
/// «volver» deshaga las dos cosas.
pub(crate) async fn actualizar_interno(e: &Estado, nombre: &str, nuevo_compose: Option<&str>) -> R<Value> {
    hay_compose().await?;
    let d = proyecto_gestionado(e, nombre)?;
    let nombre = nombre.to_string();
    let antes = contenedores_de(&todos().await.unwrap_or_default(), &nombre);
    if antes.is_empty() {
        return Err(error(StatusCode::CONFLICT, "El proyecto no tiene contenedores: aplícalo primero"));
    }
    let mut guardadas = vec![];
    for c in &antes {
        let (Some(servicio), Some(referencia), Some(id)) = (c["Config"]["Labels"]["com.docker.compose.service"].as_str(), c["Config"]["Image"].as_str(), c["Image"].as_str()) else { continue };
        if !id_valido(servicio) {
            continue;
        }
        let respaldo = format!("crewdeck-anterior/{nombre}:{servicio}");
        docker(&["tag", id, &respaldo]).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
        guardadas.push(json!({ "servicio": servicio, "referencia": referencia, "id": id }));
    }
    let mut compose_anterior = None;
    if let Some(t) = nuevo_compose {
        validar_compose(&d, &nombre, t).await?;
        compose_anterior = std::fs::read_to_string(d.join("compose.yaml")).ok();
        guardar_compose(&d, t).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    }
    let anterior = json!({ "imagenes": guardadas, "compose": compose_anterior });
    std::fs::write(d.join("anterior.json"), serde_json::to_vec_pretty(&anterior).unwrap_or_default()).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    // Si no se pudo aplicar (p. ej. el portero pide autorización), vuelve el compose de antes: el proyecto no se queda
    // con uno nuevo sin aplicar (segunda auditoría 2026-12).
    let deshacer = |x: Error| {
        if let Some(t) = &compose_anterior {
            let _ = std::fs::write(d.join("compose.yaml"), t);
            let _ = std::fs::write(d.join("anterior.json"), serde_json::to_vec_pretty(&json!({ "imagenes": guardadas, "compose": null })).unwrap_or_default());
        }
        x
    };
    let mut salida = compose(&d, &nombre, "compose.yaml", &["pull", "--quiet", "--ignore-buildable"], 15 * 60).await.map_err(|m| deshacer(error(StatusCode::BAD_GATEWAY, &m)))?;
    salida += "\n";
    // Lo que se construye (apps desde su código), con su tiempo: `up` solo espera cinco minutos.
    if nuevo_compose.is_some_and(|t| t.contains("\"build\"") || t.contains("build:")) {
        salida += &compose(&d, &nombre, "compose.yaml", &["build"], 30 * 60).await.map_err(|m| deshacer(fallo_compose(m, StatusCode::BAD_GATEWAY)))?;
        salida += "\n";
    }
    salida += &compose(&d, &nombre, "compose.yaml", &["up", "--detach", "--remove-orphans"], 5 * 60).await.map_err(|m| deshacer(fallo_compose(m, StatusCode::CONFLICT)))?;
    let despues = contenedores_de(&todos().await.unwrap_or_default(), &nombre);
    let cambiados: Vec<String> = guardadas
        .iter()
        .filter(|g| despues.iter().any(|c| c["Config"]["Labels"]["com.docker.compose.service"] == g["servicio"] && c["Image"] != g["id"]))
        .filter_map(|g| g["servicio"].as_str().map(String::from))
        .collect();
    Ok(json!({ "ok": true, "actualizados": cambiados, "compose_cambiado": nuevo_compose.is_some(), "salida": salida }))
}

pub async fn volver_proyecto(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_compose().await?;
    let d = proyecto_gestionado(&e, &nombre)?;
    let anterior: Value = std::fs::read(d.join("anterior.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| error(StatusCode::NOT_FOUND, "No hay una actualización anterior a la que volver"))?;
    // Formato antiguo: solo la lista de imágenes.
    let guardadas: Vec<Value> = if anterior.is_array() { anterior.as_array().cloned().unwrap_or_default() } else { anterior["imagenes"].as_array().cloned().unwrap_or_default() };
    if let Some(t) = anterior["compose"].as_str() {
        guardar_compose(&d, t).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    }
    for g in &guardadas {
        let (Some(referencia), Some(id)) = (g["referencia"].as_str(), g["id"].as_str()) else { continue };
        if !id_valido(referencia) || !id_valido(id) {
            return Err(error(StatusCode::INTERNAL_SERVER_ERROR, "anterior.json no es válido"));
        }
        docker(&["tag", id, referencia]).await.map_err(|m| error(StatusCode::CONFLICT, &format!("La imagen anterior ya no existe: {m}")))?;
    }
    // --pull never: que compose no vuelva a descargar la nueva.
    let salida = compose(&d, &nombre, "compose.yaml", &["up", "--detach", "--remove-orphans", "--pull", "never"], 5 * 60).await.map_err(|m| fallo_compose(m, StatusCode::CONFLICT))?;
    // Ya se volvió: no se puede «volver» dos veces a lo mismo.
    let _ = std::fs::remove_file(d.join("anterior.json"));
    crate::codigo_versiones::al_volver(&e, &nombre);
    Ok(Json(json!({ "ok": true, "compose_restaurado": anterior["compose"].is_string(), "salida": salida })))
}

/// Quita los contenedores y redes del proyecto (`down`, sin volúmenes) y aparta sus archivos a compose/.borrados/.
pub async fn borrar_proyecto(State(e): State<Estado>, h: HeaderMap, Path(nombre): Path<String>) -> R<Json<Value>> {
    admin(&e, &h)?;
    hay_compose().await?;
    let d = proyecto_gestionado(&e, &nombre)?;
    compose(&d, &nombre, "compose.yaml", &["down", "--remove-orphans", "--timeout", "15"], 180).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    let papelera = dir_compose(&e).join(".borrados");
    std::fs::create_dir_all(&papelera).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    std::fs::rename(&d, papelera.join(format!("{nombre}-{}", marca_tiempo()))).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod pruebas_digest {
    #[test]
    fn repositorio_de_una_imagen() {
        assert_eq!(super::repo_de("linuxserver/jellyfin:10.9"), "linuxserver/jellyfin");
        assert_eq!(super::repo_de("registro.casa:5000/app"), "registro.casa:5000/app");
        assert_eq!(super::repo_de("registro.casa:5000/app:1@sha256:ab"), "registro.casa:5000/app");
        assert_eq!(super::repo_de("nginx"), "nginx");
    }
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn iconos_solo_de_ips_publicas() {
        for ip in ["127.0.0.1", "192.168.0.50", "10.1.2.3", "172.16.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fe80::1", "fd00::1", "::ffff:192.168.0.1"] {
            assert!(!super::ip_publica(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "140.82.112.3", "2606:4700::1111"] {
            assert!(super::ip_publica(ip.parse().unwrap()), "{ip}");
        }
    }

    use super::*;

    #[test]
    fn iconos() {
        assert_eq!(tipo_imagen(b"\x89PNG\r\n\x1a\nresto"), Some("image/png"));
        assert_eq!(tipo_imagen(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(tipo_imagen(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(tipo_imagen(b"  <?xml version=\"1.0\"?><svg xmlns=\"x\"></svg>"), Some("image/svg+xml"));
        assert_eq!(tipo_imagen(b"<!doctype html><html><svg></svg></html>"), None);
        assert_eq!(tipo_imagen(b"hola"), None);
        let l = json!({ "icon": "https://cdn.example/app.png", "net.unraid.docker.icon": "https://otro/u.png" });
        assert_eq!(icono_de_etiqueta(&l).as_deref(), Some("https://otro/u.png"));
        assert_eq!(icono_de_etiqueta(&json!({ "crewdeck.icono": "http://x/i.svg", "icon": "https://y" })).as_deref(), Some("http://x/i.svg"));
        for malo in ["file:///etc/passwd", "javascript:alert(1)", "https://a b", "ftp://x/i.png", "-https://x"] {
            assert_eq!(icono_de_etiqueta(&json!({ "icon": malo })), None, "{malo}");
        }
        assert_eq!(icono_de_etiqueta(&json!({ "homepage.icon": "jellyfin.png" })), None);
    }

    #[test]
    fn ids() {
        for x in ["mooi", "3f2a9c1b0d4e", "casa-forgejo-1", "codeberg.org/forgejo/forgejo:11", "img@sha256:abc"] {
            assert!(id_valido(x), "{x}");
        }
        for x in ["", "-f", "--all", "a b", "a;b", "$(id)"] {
            assert!(!id_valido(x), "{x}");
        }
        assert!(protegido("crewdeck-agente-3", &json!({})).is_some());
        assert!(protegido("x", &json!({ "crewdeck.agente": "1" })).is_some());
        assert!(protegido("mooi", &json!({})).is_none());
        assert!(volumen_protegido("crewdeck-agente-1") && !volumen_protegido("mooi_datos"));
        for x in ["mooi", "casa-web", "app_2"] {
            assert!(nombre_proyecto_valido(x), "{x}");
        }
        for x in ["", "Mooi", "-x", "_x", "a/b", "..", "crewdeck", "crewdeck-x", "a b"] {
            assert!(!nombre_proyecto_valido(x), "{x}");
        }
        let m = marca_tiempo();
        assert_eq!(m.len(), 19, "{m}");
        assert!(m.starts_with("20"), "{m}");
    }
}
