//! «Instalar en…» de la tienda (DISENO §5.35, fase 2): una app de la tienda en otro equipo vinculado por SSH.
//!
//! El compose se adapta y se revisa con las mismas reglas que en este servidor (`adaptar`, `riesgos`, bloqueos), pero
//! con lo que dice **ese** equipo: su arquitectura, su zona horaria, su usuario, sus puertos en uso y, para cada ruta
//! que pide el compose, si existe y adónde lleva de verdad (`readlink -m`, así un enlace no esconde una carpeta).
//! Allí no hay portero: lo que aquí revisaría se comprueba antes de mandar nada y siempre se pide la contraseña.
//! El proyecto queda en `~/crewdeck-apps/<proyecto>` del usuario vinculado y se arranca con su `docker compose`.

use crate::api::{admin, error, Estado, R};
use crate::tienda::{Lugar, Remoto};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path as Ruta, PathBuf};

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS apps_equipos (
            equipo INTEGER NOT NULL, proyecto TEXT NOT NULL, tienda INTEGER NOT NULL, app TEXT NOT NULL,
            base_datos TEXT NOT NULL, carpeta TEXT NOT NULL, compose TEXT NOT NULL, imagenes TEXT, huella TEXT,
            instalada INTEGER NOT NULL, por TEXT NOT NULL, PRIMARY KEY (equipo, proyecto));",
    )?;
    // Actualizar y volver atrás en otros equipos: el origen de una app desde código, la versión nueva vista y lo de antes.
    for col in ["fuente TEXT", "nueva TEXT", "anterior TEXT"] {
        let _ = c.execute(&format!("ALTER TABLE apps_equipos ADD COLUMN {col}"), []);
    }
    Ok(())
}

/// Carpeta del agente de equipo (su token): ninguna app la puede montar.
const CARPETA_AGENTE: &str = "/etc/crewdeck-equipo";
/// Dónde quedan los proyectos, dentro del HOME del usuario vinculado.
pub(crate) const CARPETA_APPS: &str = "crewdeck-apps";

pub(crate) fn cs(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Lo que se pregunta al equipo. Las rutas van como argumentos (`$@`), nunca dentro del guion.
const GUION: &str = r#"echo "ARQ=$(uname -m)"; echo "UID=$(id -u)"; echo "GID=$(id -g)"; printf 'HOME=%s\n' "$HOME"
z=$(cat /etc/timezone 2>/dev/null || readlink /etc/localtime 2>/dev/null | sed 's|.*zoneinfo/||'); printf 'TZ=%s\n' "$z"
if docker info >/dev/null 2>&1; then echo "DOCKER=si"; elif command -v docker >/dev/null 2>&1; then echo "DOCKER=sin-permiso"; else echo "DOCKER=no"; fi
v=$(docker compose version --short 2>/dev/null) && echo "COMPOSE=$v"
command -v rsync >/dev/null 2>&1 && echo "RSYNC=si"
(ss -Htln 2>/dev/null || netstat -tln 2>/dev/null | tail -n +3) | awk '{print "PUERTO=" $4}'
for p in "$@"; do r=$(readlink -m -- "$p"); if [ -e "$p" ]; then printf 'RUTA=1\t%s\t%s\n' "$p" "$r"; else printf 'RUTA=0\t%s\t%s\n' "$p" "$r"; fi; done
true"#;

#[derive(Default, Debug)]
pub(crate) struct Datos {
    pub arquitectura: String,
    pub ids: (u32, u32),
    pub home: String,
    pub zona: String,
    pub docker: String,
    pub compose: Option<String>,
    pub rsync: bool,
    pub puertos: HashSet<u16>,
    pub rutas: HashMap<String, (PathBuf, bool)>,
}

/// `x86_64` → `amd64`, como las arquitecturas de las apps de la tienda.
fn arquitectura(uname: &str) -> String {
    match uname {
        "x86_64" | "amd64" => "amd64",
        "aarch64" | "arm64" => "arm64",
        x if x.starts_with("armv") => "arm",
        x => x,
    }
    .to_string()
}

pub(crate) fn leer_datos(salida: &str) -> Datos {
    let mut d = Datos::default();
    for l in salida.lines() {
        let Some((k, v)) = l.split_once('=') else { continue };
        match k {
            "ARQ" => d.arquitectura = arquitectura(v.trim()),
            "UID" => d.ids.0 = v.trim().parse().unwrap_or(1000),
            "GID" => d.ids.1 = v.trim().parse().unwrap_or(1000),
            "HOME" => d.home = v.to_string(),
            "TZ" => d.zona = v.trim().to_string(),
            "DOCKER" => d.docker = v.trim().to_string(),
            "RSYNC" => d.rsync = v.trim() == "si",
            "COMPOSE" => d.compose = Some(v.trim().to_string()).filter(|x| !x.is_empty()),
            "PUERTO" => {
                if let Some(p) = v.trim().rsplit(':').next().and_then(|x| x.parse::<u16>().ok()) {
                    d.puertos.insert(p);
                }
            }
            "RUTA" => {
                let mut c = v.splitn(3, '\t');
                if let (Some(e), Some(p), Some(r)) = (c.next(), c.next(), c.next()) {
                    let real = if r.starts_with('/') { PathBuf::from(r) } else { PathBuf::from(p) };
                    d.rutas.insert(p.to_string(), (real, e == "1"));
                }
            }
            _ => {}
        }
    }
    // Una zona con algo raro no entra en el compose.
    if d.zona.is_empty() || !d.zona.chars().all(|c| c.is_ascii_alphanumeric() || "/_-+".contains(c)) {
        d.zona = "UTC".into();
    }
    d
}

/// Una ruta que se puede pasar al equipo (sin caracteres de control: la respuesta va por líneas y tabuladores).
fn ruta_valida(p: &str) -> bool {
    p.starts_with('/') && p.len() <= 400 && !p.chars().any(|c| c.is_control())
}

/// HOME razonable: absoluto, sin nada raro, y no la raíz.
fn home_valido(h: &str) -> bool {
    ruta_valida(h) && h != "/" && !h.contains("..") && !h.chars().any(|c| "'\"$`\\".contains(c))
}

pub(crate) fn equipo_ssh(e: &Estado, id: i64) -> R<String> {
    let (nombre, local): (String, i64) = e.0.datos.c().query_row("SELECT nombre, local FROM equipos WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| error(StatusCode::NOT_FOUND, "Ese equipo no existe"))?;
    if local == 1 {
        return Err(error(StatusCode::BAD_REQUEST, "Ese equipo es este servidor: instálala aquí"));
    }
    if crate::equipo_agente::es_agente(e, id) {
        return Err(error(StatusCode::CONFLICT, "Ese equipo usa el agente de equipo: por ahora las apps se instalan en equipos vinculados por SSH"));
    }
    Ok(nombre)
}

pub(crate) async fn preguntar(e: &Estado, id: i64, rutas: &[String]) -> R<Datos> {
    if rutas.len() > 200 || rutas.iter().any(|r| !ruta_valida(r)) {
        return Err(error(StatusCode::BAD_REQUEST, "El compose pide rutas que no son válidas"));
    }
    let args: Vec<String> = rutas.iter().map(|r| cs(r)).collect();
    let (codigo, salida) = crate::equipos::ejecutar(e, id, &format!("sh -c {} crewdeck {}", cs(GUION), args.join(" ")), 60).await;
    if codigo != 0 {
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo hablar con ese equipo: {}", salida.trim().lines().last().unwrap_or(""))));
    }
    let d = leer_datos(&salida);
    if !home_valido(&d.home) {
        return Err(error(StatusCode::BAD_GATEWAY, "El usuario vinculado de ese equipo no tiene una carpeta personal válida"));
    }
    Ok(d)
}

pub(crate) fn docker_listo(d: &Datos, usuario: &str) -> R<()> {
    match (d.docker.as_str(), &d.compose) {
        ("si", Some(_)) => Ok(()),
        ("si", None) => Err(error(StatusCode::CONFLICT, "Ese equipo tiene Docker pero no «docker compose» (instala docker-compose-v2 o el plugin compose)")),
        ("sin-permiso", _) => Err(error(StatusCode::CONFLICT, &format!("El usuario {usuario} no puede usar Docker en ese equipo. Crewdeck puede añadirlo al grupo docker con «Arreglar» en Equipos."))),
        _ => Err(error(StatusCode::CONFLICT, "Ese equipo no tiene Docker: instálalo desde Equipos (Instalar Docker)")),
    }
}

pub(crate) fn usuario_de(e: &Estado, id: i64) -> String {
    e.0.datos.c().query_row("SELECT usuario FROM equipos WHERE id=?1", [id], |r| r.get(0)).unwrap_or_default()
}

pub(crate) fn lugar(d: &Datos, nombre: &str) -> Lugar {
    let home = PathBuf::from(&d.home);
    Lugar { datos: PathBuf::from(CARPETA_AGENTE), proyecto: home.join(CARPETA_APPS).join(nombre), remoto: Some(Remoto { home, rutas: d.rutas.clone() }) }
}

/// `GET /api/tienda/equipo/{id}`: lo que la ventana de instalar necesita de ese equipo (y si puede instalar allí).
pub async fn ver(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let nombre = equipo_ssh(&e, id)?;
    let d = preguntar(&e, id, &[]).await?;
    let u = usuario_de(&e, id);
    let listo = docker_listo(&d, &u).err().map(|x| x.1);
    let mut ocupados: Vec<u16> = d.puertos.iter().copied().collect();
    ocupados.sort();
    let base = format!("{}/crewdeck-datos", d.home.trim_end_matches('/'));
    Ok(Json(json!({
        "equipo": id, "nombre": nombre, "usuario": u, "arquitectura": d.arquitectura, "zona": d.zona,
        "docker": listo.is_none(), "falta": listo, "compose": d.compose, "ocupados": ocupados,
        "bases": [{ "ruta": base, "nombre": format!("Carpeta personal de {u} ({base})") }],
    })))
}

/// Imágenes por su digest, bajándolas **en ese equipo** (su arquitectura; el digest de la lista es el mismo para todas).
pub(crate) async fn fijar_imagenes(e: &Estado, id: i64, compose: &mut Value) -> R<Value> {
    let mut m = serde_json::Map::new();
    let Some(servicios) = compose["services"].as_object_mut() else { return Ok(Value::Object(m)) };
    for (n, s) in servicios.iter_mut() {
        // Las que se construyen allí (`build:`) no están en ningún registro: se quedan con su nombre.
        if !s["build"].is_null() {
            continue;
        }
        let Some(img) = s["image"].as_str().map(String::from) else { continue };
        let fija = if crate::tienda::digest_de(&img).is_some() {
            img
        } else {
            if img.starts_with('-') || img.len() > 300 || img.chars().any(|c| c.is_whitespace() || c.is_control() || "'\"$`\\;|&<>(){}".contains(c)) {
                return Err(error(StatusCode::BAD_REQUEST, &format!("Nombre de imagen no válido: {img}")));
            }
            let (c, salida) = crate::equipos::ejecutar(e, id, &format!("docker image pull --quiet {q} >/dev/null && docker image inspect --format '{{{{json .RepoDigests}}}}' {q}", q = cs(&img)), 20 * 60).await;
            if c != 0 {
                return Err(error(StatusCode::BAD_GATEWAY, &format!("Ese equipo no pudo bajar la imagen {img}: {}", salida.trim().lines().last().unwrap_or("").chars().take(300).collect::<String>())));
            }
            let v: Vec<String> = salida.lines().rev().find_map(|l| serde_json::from_str(l.trim()).ok()).unwrap_or_default();
            let repo = crate::docker::repo_de(&img);
            let normal = |r: &str| r.trim_start_matches("docker.io/").trim_start_matches("library/").to_string();
            let d = v
                .iter()
                .filter_map(|x| x.split_once('@'))
                .find(|(r, _)| normal(r) == normal(&repo))
                .or_else(|| if v.len() == 1 { v[0].split_once('@') } else { None })
                .map(|(_, d)| d.to_string())
                .filter(|d| crate::tienda::digest_de(&format!("x@{d}")).is_some())
                .ok_or_else(|| error(StatusCode::BAD_GATEWAY, &format!("La imagen {img} no tiene digest del registro en ese equipo")))?;
            format!("{img}@{d}")
        };
        s["image"] = json!(fija);
        m.insert(n.clone(), json!(fija));
    }
    Ok(Value::Object(m))
}

/// La carpeta del proyecto en el equipo: nueva (si ya hay algo, no se toca) y solo para su usuario.
pub(crate) async fn crear_carpeta(e: &Estado, id: i64, carpeta: &str, nombre: &str, equipo: &str) -> R<()> {
    let q = cs(carpeta);
    let (c1, s1) = crate::equipos::ejecutar(e, id, &format!("if [ -e {q} ] && [ -n \"$(ls -A {q} 2>/dev/null)\" ]; then echo YA-EXISTE; exit 3; fi; mkdir -p {q} && chmod 700 {q}"), 30).await;
    if c1 != 0 {
        return Err(if s1.contains("YA-EXISTE") { error(StatusCode::CONFLICT, &format!("Ya hay un proyecto «{nombre}» en {equipo} (~/{CARPETA_APPS}/{nombre})")) } else { error(StatusCode::BAD_GATEWAY, &format!("No se pudo preparar la carpeta en {equipo}: {}", s1.trim())) });
    }
    Ok(())
}

/// `compose.yaml` y el archivo de datos de Crewdeck, solo legibles por su usuario.
pub(crate) async fn escribir(e: &Estado, id: i64, carpeta: &str, compose: &str, extra: &str, equipo: &str) -> R<()> {
    for (archivo, contenido) in [("compose.yaml", compose), (crate::tienda::ARCHIVO_EXTRA, extra)] {
        let destino = cs(&format!("{carpeta}/{archivo}"));
        if let Err((_, m)) = crate::equipos::ejecutar_con_entrada(e, id, &format!("umask 077; cat > {destino}"), contenido, 60).await {
            return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo copiar la app a {equipo}: {m}")));
        }
    }
    Ok(())
}

/// Quita lo que se creó (contenedores, los dos archivos y, si se pasó, el código); los datos de la app se quedan.
async fn deshacer(e: &Estado, id: i64, carpeta: &str, nombre: &str, con_codigo: bool) {
    let q = cs(carpeta);
    let codigo = if con_codigo { format!("rm -rf {q}/codigo; ") } else { String::new() };
    let _ = crate::equipos::ejecutar(e, id, &format!("cd {q} 2>/dev/null && docker compose -p {} down --remove-orphans >/dev/null 2>&1; {codigo}rm -f {q}/compose.yaml {q}/{}; rmdir {q} 2>/dev/null; true", cs(nombre), crate::tienda::ARCHIVO_EXTRA), 300).await;
}

/// `docker compose up -d` (con `--build` si se construye allí). Si falla, se deshace y se dice qué salió.
async fn arrancar(e: &Estado, id: i64, carpeta: &str, nombre: &str, equipo: &str, por: &str, construir: bool) -> R<String> {
    let q = cs(carpeta);
    let (c2, salida) = crate::equipos::ejecutar(e, id, &format!("cd {q} && docker compose -p {} up -d --remove-orphans{} 2>&1", cs(nombre), if construir { " --build" } else { "" }), 45 * 60).await;
    let salida: String = salida.lines().rev().take(80).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    if c2 != 0 {
        deshacer(e, id, carpeta, nombre, construir).await;
        crate::bitacora::anotar(e, "sistema", &format!("{por} intentó instalar «{nombre}» en {equipo}: falló"), json!({ "ruta": "tienda" }));
        return Err(crate::api::Error(StatusCode::BAD_GATEWAY, format!("No arrancó en {equipo}"), Some(json!({ "salida": salida }))));
    }
    Ok(salida)
}

/// Instala la app de la tienda en el equipo `p.equipo` (llamado desde `tienda::instalar`).
pub(crate) async fn instalar(e: &Estado, ip: std::net::IpAddr, yo: &crate::datos::Usuario, tid: i64, app: &str, p: &crate::tienda::Instalar) -> R<(StatusCode, Json<Value>)> {
    let id = p.equipo;
    let equipo = equipo_ssh(e, id)?;
    let usuario = usuario_de(e, id);
    let t = crate::tienda::leer_compose_app(e, tid, app)?;
    let c = crate::tienda::leer_compose(&t).map_err(|m| error(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    if !c["x-crewdeck"]["fuente"].is_null() {
        return Err(crate::api::Error(StatusCode::CONFLICT, "Esta app se construye desde su código: analízala primero («Construir desde el código»)".into(), Some(json!({ "codigo": true }))));
    }
    let nombre = crate::tienda::nombre_proyecto(&c, app);
    if !crate::docker::proyecto_valido(&nombre) {
        return Err(error(StatusCode::BAD_REQUEST, &format!("La app tiene un nombre que Crewdeck no admite: {nombre}")));
    }
    // 1. Lo general del equipo.
    let d = preguntar(e, id, &[]).await?;
    docker_listo(&d, &usuario)?;
    let resumen = crate::tienda::resumen_app(app, &c, false);
    if resumen["arquitecturas"].as_array().is_some_and(|l| !l.is_empty() && !l.iter().any(|x| x.as_str() == Some(&d.arquitectura))) {
        return Err(error(StatusCode::CONFLICT, &format!("Esta app no funciona en {equipo} ({})", d.arquitectura)));
    }
    // 2. Las rutas que pide (con las variables ya puestas), preguntadas a ese equipo: si existen y adónde llevan.
    let provisional = lugar(&d, &nombre);
    let (previo, _) = crate::tienda::adaptar_en(&c, &nombre, tid, app, p, d.ids, &d.zona, &|_| true);
    let d = preguntar(e, id, &crate::tienda::rutas_pedidas(&previo, &provisional)).await?;
    let l = lugar(&d, &nombre);
    let (mut compose, mut avisos) = crate::tienda::adaptar_en(&c, &nombre, tid, app, p, d.ids, &d.zona, &|o| l.existe(o));
    // 3. Las mismas reglas que aquí. Lo que bloquea, antes de pedir que se acepte nada.
    crate::tienda::rechazar_bloqueos(&compose, &l)?;
    // Como en este servidor: lo que se acepta, sobre el compose de la tienda (su /DATA no es «una carpeta del equipo»).
    let r = crate::tienda::riesgos(&c, &l);
    if !r.is_empty() && !p.acepto_riesgos {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Esta app pide permisos delicados: revísalos y acéptalos para instalarla".into(), Some(json!({ "riesgos": r }))));
    }
    if let Some((i, n)) = p.puertos.iter().find(|(_, n)| d.puertos.contains(n) || **n == 0) {
        return Err(error(StatusCode::CONFLICT, &format!("El puerto {n} (para el {i} de la app) ya está en uso en {equipo} o no es válido")));
    }
    let base = p.base_datos.trim_end_matches('/');
    if Ruta::new(base).starts_with(CARPETA_AGENTE) {
        return Err(error(StatusCode::BAD_REQUEST, "Carpeta de datos no válida"));
    }
    // 4. Siempre la contraseña (y el código): se manda a otro equipo, donde no hay portero que lo vuelva a revisar.
    let mut especiales = crate::tienda::delicados(&crate::tienda::riesgos(&compose, &l));
    especiales.push(format!("Instala «{nombre}» en {equipo} (allí no hay portero que lo revise)"));
    crate::tienda::reautenticar(e, ip, yo, &nombre, &especiales, &p.mi_contrasena, &p.codigo, "", "app de la tienda en otro equipo").await?;
    // 5. Imágenes fijas por digest, bajadas allí.
    let imagenes = fijar_imagenes(e, id, &mut compose).await?;
    let texto = serde_json::to_string_pretty(&compose).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo preparar la app"))?;
    let extra = json!({ "tienda": tid, "app": app, "url_tienda": crate::tienda::tienda(e, tid)?["url"], "base_datos": p.base_datos, "instalada": crate::datos::ahora(), "huella": crate::tienda::huella(&t), "imagenes": imagenes, "por": yo.usuario }).to_string();
    // 6. La carpeta del proyecto (nueva), los archivos y arrancar.
    let carpeta = l.proyecto.to_string_lossy().to_string();
    crear_carpeta(e, id, &carpeta, &nombre, &equipo).await?;
    if let Err(x) = escribir(e, id, &carpeta, &texto, &extra, &equipo).await {
        deshacer(e, id, &carpeta, &nombre, false).await;
        return Err(x);
    }
    let salida = arrancar(e, id, &carpeta, &nombre, &equipo, &yo.usuario, false).await?;
    let _ = e.0.datos.c().execute(
        "INSERT OR REPLACE INTO apps_equipos (equipo,proyecto,tienda,app,base_datos,carpeta,compose,imagenes,huella,instalada,por) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![id, nombre, tid, app, p.base_datos, carpeta, texto, imagenes.to_string(), crate::tienda::huella(&t), crate::datos::ahora(), yo.usuario],
    );
    crate::bitacora::anotar(e, "sistema", &format!("{} instaló «{nombre}» (tienda) en {equipo}", yo.usuario), json!({ "ruta": "tienda" }));
    avisos.insert(0, format!("Quedó en {equipo}, en ~/{CARPETA_APPS}/{nombre} del usuario {usuario}. Sus contenedores se ven en Docker → otros equipos."));
    Ok((StatusCode::CREATED, Json(json!({ "proyecto": nombre, "equipo": id, "equipo_nombre": equipo, "avisos": avisos, "salida": salida, "imagenes": imagenes }))))
}

// ---------- Agentes: `crewdeck-docker equipos` y `crear … --equipo` (§5.35, fase 4) ----------

/// Equipos vinculados por SSH (no este servidor, no los del agente de equipo): (nombre, usuario, dirección).
pub(crate) fn equipos_para_agente(e: &Estado) -> Vec<(String, String, String)> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT nombre, usuario, host FROM equipos WHERE local=0 AND via='ssh' AND este_telefono=0 ORDER BY nombre") else { return vec![] };
    q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|f| f.flatten().collect()).unwrap_or_default()
}

/// Lo que deja listo `preparar_para_agente` para instalar tras la aprobación.
pub(crate) struct PrepAgente {
    pub equipo: i64,
    pub equipo_nombre: String,
    pub nombre: String,
    pub base: String,
    pub carpeta: String,
    compose: Value,
}

/// Como `tienda::preparar_para_agente`, en otro equipo: solo apps que no piden nada delicado allí, con sus puertos
/// libres allí y su carpeta por crear. Los textos van al agente: sin rutas ni datos que no necesite.
pub(crate) async fn preparar_para_agente(e: &Estado, equipo: &str, tid: i64, app: &str) -> Result<PrepAgente, String> {
    let id: i64 = e
        .0
        .datos
        .c()
        .query_row("SELECT id FROM equipos WHERE nombre=?1 COLLATE NOCASE AND local=0 AND via='ssh' AND este_telefono=0", [equipo], |r| r.get(0))
        .map_err(|_| format!("No hay ningún equipo vinculado por SSH que se llame «{equipo}». Míralos con: crewdeck-docker equipos"))?;
    let equipo_nombre = equipo_ssh(e, id).map_err(|x| x.1)?;
    let usuario = usuario_de(e, id);
    let t = crate::tienda::leer_compose_app(e, tid, app).map_err(|x| x.1)?;
    let c = crate::tienda::leer_compose(&t)?;
    if !c["x-crewdeck"]["fuente"].is_null() {
        return Err("Esta app se construye desde su código: que la instale el usuario desde la tienda (Construir desde el código)".into());
    }
    let nombre = crate::tienda::nombre_proyecto(&c, app);
    if !crate::docker::proyecto_valido(&nombre) {
        return Err(format!("La app tiene un nombre que Crewdeck no admite: {nombre}"));
    }
    let d = preguntar(e, id, &[]).await.map_err(|x| x.1)?;
    docker_listo(&d, &usuario).map_err(|x| x.1)?;
    let resumen = crate::tienda::resumen_app(app, &c, false);
    if resumen["arquitecturas"].as_array().is_some_and(|l| !l.is_empty() && !l.iter().any(|x| x.as_str() == Some(&d.arquitectura))) {
        return Err(format!("Esta app no funciona en {equipo_nombre} ({})", d.arquitectura));
    }
    let base = format!("{}/crewdeck-datos", d.home.trim_end_matches('/'));
    let p = crate::tienda::Instalar { base_datos: base.clone(), puertos: HashMap::new(), acepto_riesgos: false, mi_contrasena: String::new(), codigo: String::new(), codigo_portero: String::new(), equipo: id };
    let provisional = lugar(&d, &nombre);
    let (previo, _) = crate::tienda::adaptar_en(&c, &nombre, tid, app, &p, d.ids, &d.zona, &|_| true);
    let d = preguntar(e, id, &crate::tienda::rutas_pedidas(&previo, &provisional)).await.map_err(|x| x.1)?;
    let l = lugar(&d, &nombre);
    if l.existe(&l.proyecto.to_string_lossy()) {
        return Err(format!("Ya hay un proyecto «{nombre}» en {equipo_nombre}"));
    }
    let r = crate::tienda::riesgos(&c, &l);
    if !r.is_empty() {
        let que: Vec<String> = r.iter().filter_map(|x| x["texto"].as_str().map(String::from)).collect();
        return Err(format!("Esta app pide permisos delicados ({}): que la instale el usuario desde la tienda", que.join("; ")));
    }
    let (compose, _) = crate::tienda::adaptar_en(&c, &nombre, tid, app, &p, d.ids, &d.zona, &|o| l.existe(o));
    crate::tienda::rechazar_bloqueos(&compose, &l).map_err(|x| x.1)?;
    if !crate::tienda::riesgos(&compose, &l).iter().all(|x| x["tipo"] == "carpeta" && x["texto"].as_str().is_some_and(|t| t.contains(&base))) {
        return Err("Esta app pide permisos delicados: que la instale el usuario desde la tienda".into());
    }
    for (_, s) in compose["services"].as_object().into_iter().flatten() {
        for x in s["ports"].as_array().into_iter().flatten() {
            if let Some((Some(pub_), interno, _)) = crate::tienda::puerto(x) {
                if pub_.rsplit(':').next().and_then(|x| x.parse::<u16>().ok()).is_some_and(|n| d.puertos.contains(&n)) {
                    return Err(format!("El puerto {pub_} (para el {interno} de la app) ya está en uso en {equipo_nombre}: que la instale el usuario eligiendo otro"));
                }
            }
        }
    }
    Ok(PrepAgente { equipo: id, equipo_nombre, nombre, base, carpeta: l.proyecto.to_string_lossy().to_string(), compose })
}

/// Instala lo que dejó listo `preparar_para_agente` (después de la aprobación con PIN). Devuelve la salida de compose.
pub(crate) async fn instalar_de_agente(e: &Estado, tid: i64, app: &str, mut k: PrepAgente, por: &str) -> Result<String, String> {
    let t = crate::tienda::leer_compose_app(e, tid, app).map_err(|x| x.1)?;
    let imagenes = fijar_imagenes(e, k.equipo, &mut k.compose).await.map_err(|x| x.1)?;
    let texto = serde_json::to_string_pretty(&k.compose).map_err(|_| "No se pudo preparar la app".to_string())?;
    let extra = json!({ "tienda": tid, "app": app, "url_tienda": crate::tienda::tienda(e, tid).map_err(|x| x.1)?["url"], "base_datos": k.base, "instalada": crate::datos::ahora(), "huella": crate::tienda::huella(&t), "imagenes": imagenes, "por": por }).to_string();
    crear_carpeta(e, k.equipo, &k.carpeta, &k.nombre, &k.equipo_nombre).await.map_err(|x| x.1)?;
    if let Err(x) = escribir(e, k.equipo, &k.carpeta, &texto, &extra, &k.equipo_nombre).await {
        deshacer(e, k.equipo, &k.carpeta, &k.nombre, false).await;
        return Err(x.1);
    }
    let salida = arrancar(e, k.equipo, &k.carpeta, &k.nombre, &k.equipo_nombre, por, false).await.map_err(|x| x.1)?;
    let _ = e.0.datos.c().execute(
        "INSERT OR REPLACE INTO apps_equipos (equipo,proyecto,tienda,app,base_datos,carpeta,compose,imagenes,huella,instalada,por) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![k.equipo, k.nombre, tid, app, k.base, k.carpeta, texto, imagenes.to_string(), crate::tienda::huella(&t), crate::datos::ahora(), por],
    );
    Ok(salida)
}

// ---------- Apps desde su código (§5.34) construidas en otro equipo (§5.35, fase 3) ----------

/// Lo que `codigo::instalar` ya revisó (análisis, licencia, avisos altos, builds fijados al commit).
pub(crate) struct Codigo {
    pub compose: Value,
    pub nombre: String,
    pub titulo: String,
    pub repo: String,
    pub referencia: String,
    pub commit: String,
    pub licencia: Option<String>,
    pub dir: PathBuf,
    pub base_datos: String,
    pub acepto_riesgos: bool,
    pub mi_contrasena: String,
    pub codigo: String,
    pub informe: Value,
    pub imagenes: Vec<String>,
    /// La fuente (`Fuente::a_json`), para buscar versiones nuevas después.
    pub fuente: Value,
    /// Ya aprobado con el PIN en una sala (lo pidió un agente): no se vuelve a pedir la contraseña.
    pub aprobado: bool,
}

/// El código (sin `.git` ni enlaces) a `<carpeta>/codigo` del equipo, por rsync sobre la misma conexión SSH.
pub(crate) async fn copiar_codigo(e: &Estado, id: i64, origen: &Ruta, carpeta: &str, equipo: &str) -> R<()> {
    let (host, puerto, usuario): (String, i64, String) = e.0.datos.c().query_row("SELECT host,puerto,usuario FROM equipos WHERE id=?1", [id], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?))).map_err(|_| error(StatusCode::NOT_FOUND, "Ese equipo no existe"))?;
    let mut opc = crate::equipos::opciones(&e.0.config.datos, puerto as u16, false);
    opc.extend(["-o".into(), "BatchMode=yes".into()]);
    let ssh = format!("ssh {}", opc.iter().map(|x| cs(x)).collect::<Vec<_>>().join(" "));
    let mut rs = tokio::process::Command::new("rsync");
    // -r sin -l: los enlaces no viajan (el código se bajó sin ellos); --protect-args: la ruta no la interpreta el shell.
    rs.args(["-rptz", "--protect-args", "--delete", "--chmod=Du=rwx,Dgo=,Fu=rwX,Fgo=", "--exclude", ".git", "-e"]).arg(&ssh);
    rs.arg(format!("{}/", origen.display())).arg(format!("{usuario}@{host}:{carpeta}/codigo/"));
    rs.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(1800), rs.output())
        .await
        .map_err(|_| error(StatusCode::GATEWAY_TIMEOUT, &format!("Copiar el código a {equipo} tardó demasiado")))?
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "Falta rsync en este servidor"))?;
    if !out.status.success() {
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo copiar el código a {equipo}: {}", String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("").chars().take(300).collect::<String>())));
    }
    Ok(())
}

/// Construye e instala en el equipo `id` una app desde su código (llamado desde `codigo::instalar`).
pub(crate) async fn instalar_codigo(e: &Estado, ip: std::net::IpAddr, yo: &crate::datos::Usuario, id: i64, k: Codigo) -> R<(StatusCode, Json<Value>)> {
    let equipo = equipo_ssh(e, id)?;
    let usuario = usuario_de(e, id);
    let d = preguntar(e, id, &[]).await?;
    docker_listo(&d, &usuario)?;
    if !d.rsync {
        return Err(error(StatusCode::CONFLICT, &format!("Falta rsync en {equipo} para pasarle el código (sudo apt install rsync)")));
    }
    let nombre = k.nombre.as_str();
    let provisional = lugar(&d, nombre);
    let (previo, _) = crate::tienda::adaptar_codigo_en(&k.compose, nombre, &k.titulo, &k.base_datos, d.ids, &d.zona, &|_| true);
    let d = preguntar(e, id, &crate::tienda::rutas_pedidas(&previo, &provisional)).await?;
    let l = lugar(&d, nombre);
    let (mut compose, mut avisos) = crate::tienda::adaptar_codigo_en(&k.compose, nombre, &k.titulo, &k.base_datos, d.ids, &d.zona, &|o| l.existe(o));
    crate::tienda::rechazar_bloqueos(&compose, &l)?;
    let r = crate::tienda::riesgos(&compose, &l);
    let r_sin_build: Vec<Value> = r.iter().filter(|x| x["tipo"] != "build").cloned().collect();
    if !r_sin_build.is_empty() && !k.acepto_riesgos {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Esta app pide permisos delicados: revísalos y acéptalos para instalarla".into(), Some(json!({ "riesgos": r_sin_build }))));
    }
    for (_, s) in compose["services"].as_object().into_iter().flatten() {
        for x in s["ports"].as_array().into_iter().flatten() {
            if let Some((Some(pub_), _, _)) = crate::tienda::puerto(x) {
                let n: u16 = pub_.rsplit(':').next().unwrap_or("").parse().unwrap_or(0);
                if n == 0 || d.puertos.contains(&n) {
                    return Err(error(StatusCode::CONFLICT, &format!("El puerto {pub_} ya está en uso en {equipo} o no es válido: cámbialo en el compose")));
                }
            }
        }
    }
    if Ruta::new(k.base_datos.trim_end_matches('/')).starts_with(CARPETA_AGENTE) {
        return Err(error(StatusCode::BAD_REQUEST, "Carpeta de datos no válida"));
    }
    // Siempre la contraseña: construir ejecuta el código del repositorio en ese equipo, y allí no hay portero.
    let corto = &k.commit[..k.commit.len().min(12)];
    let mut especiales = vec![format!("Construye y ejecuta el código de {} @ {corto} en {equipo} (allí no hay portero que lo revise)", k.repo)];
    especiales.extend(crate::tienda::delicados(&r));
    if !k.aprobado {
        crate::tienda::reautenticar(e, ip, yo, nombre, &especiales, &k.mi_contrasena, &k.codigo, "", "app desde su código en otro equipo").await?;
    }
    let datos_codigo = json!({ "repo": k.repo, "referencia": k.referencia, "commit": k.commit, "licencia": k.licencia });
    if let Some(x) = compose.as_object_mut().and_then(|m| m.get_mut("x-crewdeck")) {
        x["titulo"] = json!(k.titulo);
        x["codigo"] = datos_codigo.clone();
    }
    let fijadas = fijar_imagenes(e, id, &mut compose).await?;
    let texto = serde_json::to_string_pretty(&compose).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo preparar la app"))?;
    let extra = json!({ "codigo": datos_codigo, "base_datos": k.base_datos, "instalada": crate::datos::ahora(), "imagenes": fijadas, "por": yo.usuario }).to_string();
    let carpeta = l.proyecto.to_string_lossy().to_string();
    crear_carpeta(e, id, &carpeta, nombre, &equipo).await?;
    if let Err(x) = copiar_codigo(e, id, &k.dir, &carpeta, &equipo).await {
        deshacer(e, id, &carpeta, nombre, true).await;
        return Err(x);
    }
    if let Err(x) = escribir(e, id, &carpeta, &texto, &extra, &equipo).await {
        deshacer(e, id, &carpeta, nombre, true).await;
        return Err(x);
    }
    crate::bitacora::anotar(e, "docker", &format!("{} construye e instala {} @ {corto} como «{nombre}» en {equipo}", yo.usuario, k.repo), json!({ "proyecto": nombre, "repo": k.repo, "commit": k.commit, "equipo": id }));
    let salida = arrancar(e, id, &carpeta, nombre, &equipo, &yo.usuario, true).await?;
    let _ = e.0.datos.c().execute(
        "INSERT OR REPLACE INTO apps_equipos (equipo,proyecto,tienda,app,base_datos,carpeta,compose,imagenes,huella,instalada,por,fuente) VALUES (?1,?2,0,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![id, nombre, k.repo, k.base_datos, carpeta, texto, json!({ "construidas": k.imagenes, "fijadas": fijadas, "informe": k.informe }).to_string(), k.commit, crate::datos::ahora(), yo.usuario, k.fuente.to_string()],
    );
    avisos.insert(0, format!("Quedó en {equipo}, en ~/{CARPETA_APPS}/{nombre} del usuario {usuario}. Sus contenedores se ven en Docker → otros equipos."));
    Ok((StatusCode::CREATED, Json(json!({ "proyecto": nombre, "equipo": id, "equipo_nombre": equipo, "avisos": avisos, "salida": salida, "imagenes": k.imagenes }))))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn datos_del_equipo() {
        let s = "ARQ=aarch64\nUID=1001\nGID=1002\nHOME=/home/ana\nTZ=America/Mexico_City\nDOCKER=si\nCOMPOSE=2.40.3\nPUERTO=0.0.0.0:22\nPUERTO=[::]:8080\nPUERTO=*:53\nPUERTO=127.0.0.1:631\nRUTA=1\t/home/ana/fotos\t/mnt/disco/fotos\nRUTA=0\t/dev/dri\t/dev/dri\n";
        let d = leer_datos(s);
        assert_eq!(d.arquitectura, "arm64");
        assert_eq!(d.ids, (1001, 1002));
        assert_eq!(d.home, "/home/ana");
        assert_eq!(d.zona, "America/Mexico_City");
        assert_eq!(d.compose.as_deref(), Some("2.40.3"));
        assert!([22, 8080, 53, 631].iter().all(|p| d.puertos.contains(p)));
        assert_eq!(d.rutas["/home/ana/fotos"], (PathBuf::from("/mnt/disco/fotos"), true));
        assert!(!d.rutas["/dev/dri"].1);
        assert_eq!(leer_datos("TZ=$(rm -rf /)\n").zona, "UTC");
        assert!(!home_valido("/"));
        assert!(!home_valido("/home/a'b"));
        assert!(home_valido("/home/ana"));
        assert!(!ruta_valida("/a\nb"));
    }

    /// Con lo que dice el otro equipo: un enlace en su HOME que lleva a la carpeta del agente bloquea; la carpeta de
    /// datos en su HOME se acepta; `~` es su HOME.
    #[test]
    fn reglas_con_rutas_de_otro_equipo() {
        let d = leer_datos("HOME=/home/ana\nRUTA=1\t/home/ana/atajo\t/etc/crewdeck-equipo\nRUTA=1\t/srv/fotos\t/srv/fotos\n");
        let l = lugar(&d, "app");
        let c = |v: &str| crate::tienda::leer_compose(&format!("services:\n  a:\n    image: x\n    volumes:\n      - {v}\n")).unwrap();
        assert!(!crate::tienda::bloqueos(&c("/home/ana/atajo:/x"), &l).is_empty(), "enlace a la carpeta del agente");
        assert!(!crate::tienda::bloqueos(&c("/etc:/x"), &l).is_empty(), "una carpeta que contiene la del agente");
        assert!(crate::tienda::bloqueos(&c("/home/ana/crewdeck-datos/app:/x"), &l).is_empty());
        assert!(crate::tienda::bloqueos(&c("./config:/x"), &l).is_empty());
        let r = crate::tienda::riesgos(&c("/srv/fotos:/x"), &l);
        assert!(r.iter().any(|x| x["texto"].as_str().unwrap_or("").contains("/srv/fotos")), "{r:?}");
        let r = crate::tienda::riesgos(&c("/no-existe-alli:/x"), &l);
        assert!(r.is_empty(), "lo que no existe allí no se enseña como carpeta del equipo: {r:?}");
        // En este servidor, `~` es la carpeta de datos de Crewdeck: bloquea.
        let aqui = Lugar { datos: "/var/lib/crewdeck".into(), proyecto: "/var/lib/crewdeck/compose/app".into(), remoto: None };
        assert!(!crate::tienda::bloqueos(&c("~/:/x"), &aqui).is_empty(), "~ en este servidor");
        assert!(!crate::tienda::bloqueos(&c("~/.ssh:/x"), &aqui).is_empty());
        let rutas = crate::tienda::rutas_pedidas(&c("~/notas:/x"), &l);
        assert!(rutas.contains(&"/home/ana/notas".to_string()), "{rutas:?}");
    }
}
