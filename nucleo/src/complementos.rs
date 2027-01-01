//! Complementos para los agentes (DISENO §5.9, encargo 56). La lista es cerrada y vive aquí.
//! Se instalan la caja de pruebas (Playwright y Chromium en un contenedor, aquí o en un equipo vinculado) y, desde el
//! 2026-12-24, Modelado 3D, Buscador y Multimedia (solo en este servidor; ver `herramientas.rs`). Los demás salen en
//! la lista con lo que harán y «Aún no se puede instalar».
//! Las órdenes son fijas: nada de lo que escribe la persona o el agente entra en ellas. La dirección a probar viaja
//! en base64 (letras, números, + / =) como argumento de `probar.js`.

use crate::api::{admin, error, Estado, R};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use base64::Engine;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::time::Duration;

pub(crate) const CAJA: &str = "pruebas";
pub(crate) const IMAGEN: &str = "mcr.microsoft.com/playwright:v1.49.1-noble";
const PLAYWRIGHT: &str = "playwright@1.49.1";
const CONTENEDOR: &str = "crewdeck-pruebas";
const DIR: &str = "/home/pwuser/caja";
const MAX_URL: usize = 2000;
const MAX_SALIDA: usize = 12 * 1024 * 1024;

/// (id, nombre, para qué, se puede instalar ya, nota)
pub(crate) const CATALOGO: &[(&str, &str, &str, bool, &str)] = &[
    (CAJA, "Caja de pruebas", "Playwright y Chromium en un contenedor: tus agentes abren tus webs, sacan capturas y ven los errores sin tocar tu equipo.", true, ""),
    ("ia-local", "IA local", "Ollama (y Open WebUI) para tareas baratas o privadas, con tu GPU si la hay. Sus modelos se usan como agentes en las salas.", false, "Se instala en Ajustes → IA local."),
    ("git-local", "Git local", "Forgejo: el historial de todo, sin depender de GitHub.", false, "Se instala desde Repositorios, con «Instalar Forgejo»."),
    (crate::herramientas::MODELADO, "Modelado 3D", "Tus agentes hacen modelos 3D escribiéndolos en código: 3dbuildllm para formas orgánicas; Sculta, OpenSCAD, CadQuery y build123d para piezas en milímetros. Devuelven la imagen, las mallas (GLB, STL, 3MF; STEP con CadQuery y build123d) y una revisión para imprimir, y pueden publicarlas en la sala.", true, "Usa 3dbuildllm (o-bin, MIT), Sculta (wrong-nebula, GPL-3.0), OpenSCAD (GPL-2.0), CadQuery y build123d (Apache-2.0): la imagen se construye en tu servidor desde su código."),
    (crate::herramientas::BUSCADOR, "Buscador", "SearXNG: tus agentes buscan en internet y reciben títulos, direcciones y resúmenes, sin abrir su salida a todos los sitios.", true, "SearXNG (AGPL-3.0)."),
    ("compilador", "Compilador", "Apps Android y otros proyectos, compilados fuera de tu equipo.", false, ""),
    (crate::herramientas::MULTIMEDIA, "Multimedia", "Quitar fondos (rembg), convertir y recortar video y audio (ffmpeg) y trabajar con PDF (texto, imágenes, unir).", true, "rembg (MIT), ffmpeg, poppler y qpdf."),
    ("dlna", "Televisores y bocinas (DLNA)", "Que la tele, la consola o las bocinas de la casa vean tus carpetas de películas, música y fotos sin instalar nada.", false, "Se enciende en Ajustes → Televisores y bocinas."),
];

/// Los que se instalan solo en este servidor (sus trabajos van por la entrada y salida estándar de Docker).
pub(crate) const SOLO_AQUI: [&str; 3] = [crate::herramientas::MODELADO, crate::herramientas::BUSCADOR, crate::herramientas::MULTIMEDIA];

/// (tamaño aproximado que se baja, qué hacen los agentes con él) para la web.
fn detalles(que: &str) -> (&'static str, &'static str) {
    match que {
        CAJA => ("Se bajan unos 2 GB.", "Abre las direcciones que le pidan, también las de tu red. Cada prueba queda en la bitácora."),
        crate::herramientas::MODELADO => ("La imagen ocupa unos 7 GB (con OpenSCAD, CadQuery y build123d) y se compila Sculta: puede tardar más de media hora.", "Cada modelo se procesa sin red en un contenedor desechable. Queda en la bitácora."),
        crate::herramientas::BUSCADOR => ("Se baja unos 300 MB.", "Las búsquedas salen a internet desde el buscador y quedan en la bitácora. No abre páginas."),
        crate::herramientas::MULTIMEDIA => ("Se bajan unos 2 GB (con el modelo para quitar fondos).", "Cada trabajo se hace sin red en un contenedor desechable, hasta 100 MB. Queda en la bitácora."),
        _ => ("", ""),
    }
}

fn nombre_de(que: &str) -> &'static str {
    CATALOGO.iter().find(|c| c.0 == que).map(|c| c.1).unwrap_or("el complemento")
}

/// Complementos que tienen su propia sección (no se instalan desde esta lista): (id, enlace).
pub(crate) const CON_SECCION: &[(&str, &str)] = &[("ia-local", "#/ajustes/ia-local"), ("git-local", "#/repos"), ("dlna", "#/ajustes/dlna")];

/// El programa que corre dentro de la caja: abre la página y devuelve un JSON en una sola línea. Chromium sale por un
/// proxy propio que no deja entrar en la red de casa salvo a la dirección pedida (ver el principio de `probar.js`).
pub(crate) const PROBAR_JS: &str = include_str!("probar.js");

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS complementos (
           id INTEGER PRIMARY KEY, complemento TEXT NOT NULL, equipo INTEGER NOT NULL, estado TEXT NOT NULL,
           fase TEXT, error TEXT, agentes INTEGER NOT NULL DEFAULT 1, creado INTEGER NOT NULL,
           UNIQUE(complemento, equipo));",
    )?;
    // Lo que quedó a medias al apagarse Crewdeck no sigue solo.
    c.execute("UPDATE complementos SET estado='error', error='La instalación se interrumpió al reiniciar Crewdeck. Vuelve a intentarlo.' WHERE estado='preparando'", [])?;
    Ok(())
}

/// Solo http y https, sin espacios, comillas ni caracteres de control. Devuelve la dirección recortada.
pub(crate) fn url_valida(u: &str) -> Result<String, &'static str> {
    let u = u.trim();
    if u.is_empty() || u.len() > MAX_URL {
        return Err("La dirección está vacía o es demasiado larga");
    }
    let bajo = u.to_ascii_lowercase();
    let resto = bajo.strip_prefix("http://").or_else(|| bajo.strip_prefix("https://")).ok_or("Solo se prueban direcciones http:// o https://")?;
    if resto.is_empty() || resto.starts_with('/') || u.chars().any(|c| c.is_whitespace() || c.is_control() || "\"'`\\<>".contains(c)) {
        return Err("La dirección no es válida");
    }
    Ok(u.to_string())
}

/// Los argumentos de probar.js: JSON en base64 (sin nada que un shell pueda interpretar).
pub(crate) fn argumento(url: &str, movil: bool, completa: bool) -> String {
    base64::engine::general_purpose::STANDARD.encode(json!({ "url": url, "movil": movil, "completa": completa }).to_string())
}

/// Las órdenes de instalación, en orden: (qué se ve, argumentos de docker, segundos como máximo).
pub(crate) fn pasos_instalar() -> Vec<(&'static str, Vec<String>, u64)> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    vec![
        ("Bajando la imagen de Playwright (unos 2 GB)…", s(&["pull", IMAGEN]), 3600),
        ("Preparando el contenedor…", s(&["rm", "-f", CONTENEDOR]), 60),
        ("Preparando el contenedor…", s(&["run", "-d", "--name", CONTENEDOR, "--restart", "unless-stopped", "--init", "--shm-size", "1g", "--memory", "2g", "--pids-limit", "512", "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--user", "pwuser", IMAGEN, "sleep", "infinity"]), 120),
        ("Instalando Playwright…", vec!["exec".into(), CONTENEDOR.into(), "sh".into(), "-c".into(), format!("mkdir -p {DIR} && cd {DIR} && npm install --no-audit --no-fund --silent {PLAYWRIGHT}")], 900),
        ("Instalando Playwright…", vec!["exec".into(), CONTENEDOR.into(), "sh".into(), "-c".into(), escribir_probar()], 60),
        ("Comprobando el navegador…", vec!["exec".into(), CONTENEDOR.into(), "node".into(), format!("{DIR}/probar.js"), argumento("about:blank", false, false)], 120),
    ]
}

/// Escribe `probar.js` en la caja (base64: nada que el shell interprete). Por un temporal y `mv`, para que una prueba que
/// esté empezando a la vez nunca lea el archivo a medias.
fn escribir_probar() -> String {
    let js = base64::engine::general_purpose::STANDARD.encode(PROBAR_JS);
    format!("t=$(mktemp {DIR}/.probar.XXXXXX) && echo {js} | base64 -d > \"$t\" && mv -f \"$t\" {DIR}/probar.js")
}

/// La orden de una prueba: antes de abrir la página vuelve a escribir `probar.js`, así las cajas instaladas antes de un
/// cambio (por ejemplo, el bloqueo de la red de casa) usan siempre el de este núcleo.
pub(crate) fn orden_probar(url: &str, movil: bool, completa: bool) -> Vec<String> {
    let s = format!("{} && exec node {DIR}/probar.js {}", escribir_probar(), argumento(url, movil, completa));
    vec!["exec".into(), CONTENEDOR.into(), "sh".into(), "-c".into(), s]
}

/// Para un equipo por SSH: cada argumento entre comillas simples (todos son nuestros y no llevan comillas).
pub(crate) fn como_shell(args: &[String]) -> String {
    std::iter::once("docker".to_string()).chain(args.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''")))).collect::<Vec<_>>().join(" ")
}

/// Docker aquí (equipo 0) o en un equipo vinculado por SSH: (código, salida).
pub(crate) async fn docker(e: &Estado, equipo: i64, args: &[String], segundos: u64) -> (i32, String) {
    if equipo != 0 {
        return crate::equipos::ejecutar(e, equipo, &como_shell(args), segundos).await;
    }
    docker_local(args, segundos).await
}

/// `docker` en este servidor: (código, salida y errores).
pub(crate) async fn docker_local(args: &[String], segundos: u64) -> (i32, String) {
    let mut c = tokio::process::Command::new("docker");
    c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let h = match c.spawn() {
        Ok(h) => h,
        Err(_) => return (-1, "Docker no está instalado en este servidor".into()),
    };
    match tokio::time::timeout(Duration::from_secs(segundos), h.wait_with_output()).await {
        Err(_) => (-1, format!("Tardó más de {segundos} s y se cortó")),
        Ok(Err(x)) => (-1, x.to_string()),
        Ok(Ok(o)) => {
            let mut t = String::from_utf8_lossy(&o.stdout).to_string();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                t.push('\n');
                t.push_str(&err);
            }
            (o.status.code().unwrap_or(-1), t)
        }
    }
}

/// La última línea JSON de la salida de probar.js (antes puede haber avisos).
pub(crate) fn leer_resultado(salida: &str) -> Option<Value> {
    if salida.len() > MAX_SALIDA {
        return None;
    }
    salida.lines().rev().find(|l| l.trim_start().starts_with('{')).and_then(|l| serde_json::from_str::<Value>(l.trim()).ok()).filter(|v| v.is_object())
}

/// Un motivo corto para la persona, a partir de la salida de una orden que falló.
pub(crate) fn motivo(salida: &str) -> String {
    let l = salida.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("sin detalle");
    let l: String = l.chars().take(300).collect();
    if l.contains("permission denied") && l.contains("docker") {
        "El usuario de ese equipo no puede usar Docker (añádelo al grupo docker)".into()
    } else {
        l
    }
}

// ---------- Datos ----------

fn filas(e: &Estado) -> Vec<Value> {
    let c = e.0.datos.c();
    let Ok(mut q) = c.prepare("SELECT id,complemento,equipo,estado,fase,error,agentes,creado FROM complementos ORDER BY id") else { return vec![] };
    q.query_map([], |r| {
        Ok(json!({ "id": r.get::<_, i64>(0)?, "complemento": r.get::<_, String>(1)?, "equipo": r.get::<_, i64>(2)?, "estado": r.get::<_, String>(3)?,
            "fase": r.get::<_, Option<String>>(4)?, "error": r.get::<_, Option<String>>(5)?, "agentes": r.get::<_, i64>(6)? != 0, "creado": r.get::<_, i64>(7)? }))
    })
    .map(|f| f.flatten().collect())
    .unwrap_or_default()
}

/// La caja que usan los agentes: la primera lista con el interruptor encendido.
pub(crate) fn caja_para_agentes(e: &Estado) -> Option<i64> {
    para_agentes(e, CAJA)
}

/// El equipo de un complemento listo y abierto a los agentes (None si no hay).
pub(crate) fn para_agentes(e: &Estado, que: &str) -> Option<i64> {
    filas(e).into_iter().find(|f| f["complemento"] == que && f["estado"] == "lista" && f["agentes"] == true).and_then(|f| f["equipo"].as_i64())
}

/// Todas las secciones de las reglas de los agentes que tocan a los complementos.
pub(crate) fn instrucciones_todas(e: &Estado) -> String {
    use crate::herramientas as h;
    let mut s = instrucciones(caja_para_agentes(e).is_some()).to_string();
    s.push_str(&h::instrucciones(para_agentes(e, h::MODELADO).is_some(), para_agentes(e, h::BUSCADOR).is_some(), para_agentes(e, h::MULTIMEDIA).is_some()));
    s
}

/// La sección del CLAUDE.md de los agentes (vacía si no hay caja para ellos).
pub(crate) fn instrucciones(hay_caja: bool) -> &'static str {
    if !hay_caja {
        return "";
    }
    "\n# Caja de pruebas\n\nPara ver cómo queda una web (la que estás haciendo o una de la casa) usa la caja de pruebas: `/run/crewdeck/crewdeck-probar \"<url>\" [--movil] [--completa] [--salida <archivo.png>]`. La abre en Chromium en otro contenedor, guarda la captura en tu carpeta y te dice el código HTTP, el título y los errores de consola y de red. Úsala después de cambiar algo visible y antes de decir que está listo; mira la captura. Solo direcciones http(s); cada prueba queda en la bitácora. No la uses para entrar en paneles de administración ni en páginas con datos personales sin que te lo pidan.\n"
}

pub(crate) fn nombre_equipo(e: &Estado, id: i64) -> Option<String> {
    if id == 0 {
        return Some(crate::sistema::nombre_equipo());
    }
    crate::equipos::todos(e).into_iter().find(|x| x.0 == id).map(|x| x.1)
}

/// Equipos donde se puede instalar: este servidor y los vinculados por SSH (no los del agente de equipo).
pub(crate) fn destinos(e: &Estado) -> Vec<Value> {
    let mut v = vec![json!({ "id": 0, "nombre": crate::sistema::nombre_equipo(), "este_servidor": true })];
    for (id, nombre, local) in crate::equipos::todos(e) {
        if !local && !crate::equipo_agente::es_agente(e, id) {
            v.push(json!({ "id": id, "nombre": nombre, "este_servidor": false }));
        }
    }
    v
}

fn poner_estado(e: &Estado, id: i64, estado: &str, fase: Option<&str>, err: Option<&str>) {
    let _ = e.0.datos.c().execute("UPDATE complementos SET estado=?2, fase=?3, error=?4 WHERE id=?1", params![id, estado, fase, err]);
}

async fn instalar_trabajo(e: Estado, id: i64, equipo: i64, nombre: String, que: String) {
    if que != CAJA {
        let n = nombre_de(&que);
        for (fase, paso, seg) in crate::herramientas::pasos(&que) {
            poner_estado(&e, id, "preparando", Some(fase), None);
            if let Err(m) = crate::herramientas::ejecutar_paso(&e, &paso, seg).await {
                poner_estado(&e, id, "error", None, Some(&m));
                crate::bitacora::anotar(&e, "sistema", &format!("No se pudo instalar {n} en {nombre}: {m}"), json!({ "complemento": que, "equipo": equipo }));
                return;
            }
        }
        poner_estado(&e, id, "lista", None, None);
        crate::bitacora::anotar(&e, "sistema", &format!("{n} listo en {nombre}"), json!({ "complemento": que, "equipo": equipo }));
        refrescar_agentes(&e).await;
        return;
    }
    for (fase, args, seg) in pasos_instalar() {
        poner_estado(&e, id, "preparando", Some(fase), None);
        let (codigo, salida) = docker(&e, equipo, &args, seg).await;
        // «rm -f» de un contenedor que no existe falla y no importa.
        if codigo != 0 && args.first().map(String::as_str) != Some("rm") {
            let m = motivo(&salida);
            poner_estado(&e, id, "error", None, Some(&m));
            crate::bitacora::anotar(&e, "sistema", &format!("No se pudo instalar la caja de pruebas en {nombre}: {m}"), json!({ "complemento": CAJA, "equipo": equipo }));
            return;
        }
    }
    poner_estado(&e, id, "lista", None, None);
    crate::bitacora::anotar(&e, "sistema", &format!("Caja de pruebas lista en {nombre}"), json!({ "complemento": CAJA, "equipo": equipo }));
    refrescar_agentes(&e).await;
}

/// Las instrucciones de los agentes cambian cuando hay (o deja de haber) caja.
async fn refrescar_agentes(e: &Estado) {
    let ids: Vec<i64> = e.0.datos.agentes().iter().map(|a| a.id).collect();
    crate::api::refrescar_reglas(e, &ids).await;
}

/// Prueba una dirección en la caja de un equipo. El resultado lleva la captura en base64.
pub(crate) async fn probar(e: &Estado, equipo: i64, url: &str, movil: bool, completa: bool) -> Result<Value, String> {
    let url = url_valida(url)?;
    let args = orden_probar(&url, movil, completa);
    let (_, salida) = docker(e, equipo, &args, 75).await;
    leer_resultado(&salida).ok_or_else(|| format!("La caja de pruebas no respondió bien: {}", motivo(&salida)))
}

// ---------- API (administradores) ----------

pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let instalados = filas(&e);
    let catalogo: Vec<Value> = CATALOGO
        .iter()
        .map(|(id, nombre, para, se_puede, nota)| {
            let aqui: Vec<Value> = instalados
                .iter()
                .filter(|f| f["complemento"] == *id)
                .map(|f| {
                    let mut f = f.clone();
                    f["equipo_nombre"] = json!(nombre_equipo(&e, f["equipo"].as_i64().unwrap_or(-1)));
                    f
                })
                .collect();
            let enlace = CON_SECCION.iter().find(|c| c.0 == *id).map(|c| c.1);
            let (tam, agentes_texto) = detalles(id);
            let probar = match *id {
                CAJA => Some("url"),
                crate::herramientas::BUSCADOR => Some("buscar"),
                _ => None,
            };
            json!({ "id": id, "nombre": nombre, "para": para, "instalable": se_puede, "nota": (!nota.is_empty()).then_some(*nota), "enlace": enlace, "instalados": aqui,
                    "solo_aqui": SOLO_AQUI.contains(id), "tam": tam, "agentes_texto": agentes_texto, "probar": probar })
        })
        .collect();
    Ok(Json(json!({ "complementos": catalogo, "destinos": destinos(&e), "imagen": IMAGEN })))
}

#[derive(Deserialize)]
pub struct Instalar {
    equipo: i64,
    #[serde(default)]
    mi_contrasena: String,
}

pub async fn instalar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Path(que): Path<String>, Json(p): Json<Instalar>) -> R<(StatusCode, Json<Value>)> {
    let yo = admin(&e, &h)?;
    let Some(c) = CATALOGO.iter().find(|c| c.0 == que) else {
        return Err(error(StatusCode::NOT_FOUND, "Ese complemento no existe"));
    };
    if !c.3 {
        return Err(error(StatusCode::CONFLICT, "Ese complemento aún no se puede instalar"));
    }
    if SOLO_AQUI.contains(&que.as_str()) && p.equipo != 0 {
        return Err(error(StatusCode::BAD_REQUEST, "Este complemento se instala solo en este servidor"));
    }
    let Some(nombre) = destinos(&e).into_iter().find(|d| d["id"] == p.equipo).and_then(|d| d["nombre"].as_str().map(String::from)) else {
        return Err(error(StatusCode::BAD_REQUEST, "En ese equipo no se puede instalar: elige este servidor o uno vinculado por SSH"));
    };
    crate::api::exigir_contrasena(&e, dir.ip(), yo.id, &p.mi_contrasena)?;
    let id = {
        let c = e.0.datos.c();
        let ya: Option<String> = c.query_row("SELECT estado FROM complementos WHERE complemento=?1 AND equipo=?2", params![que, p.equipo], |r| r.get(0)).ok();
        match ya.as_deref() {
            Some("preparando") => return Err(error(StatusCode::CONFLICT, "Ya se está instalando en ese equipo")),
            Some("lista") => return Err(error(StatusCode::CONFLICT, "Ya está instalada en ese equipo")),
            Some(_) => {
                c.execute("UPDATE complementos SET estado='preparando', fase=NULL, error=NULL WHERE complemento=?1 AND equipo=?2", params![que, p.equipo]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
            }
            None => {
                c.execute("INSERT INTO complementos (complemento,equipo,estado,creado) VALUES (?1,?2,'preparando',?3)", params![que, p.equipo, crate::datos::ahora()]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
            }
        }
        c.query_row("SELECT id FROM complementos WHERE complemento=?1 AND equipo=?2", params![que, p.equipo], |r| r.get::<_, i64>(0)).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?
    };
    crate::bitacora::anotar(&e, "sistema", &format!("{} mandó instalar {} en {nombre}", yo.usuario, nombre_de(&que)), json!({ "complemento": que, "equipo": p.equipo }));
    tokio::spawn(instalar_trabajo(e.clone(), id, p.equipo, nombre, que.clone()));
    Ok((StatusCode::ACCEPTED, Json(json!({ "id": id, "estado": "preparando" }))))
}

fn fila(e: &Estado, id: i64) -> R<Value> {
    filas(e).into_iter().find(|f| f["id"] == id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese complemento no está instalado"))
}

#[derive(Deserialize)]
pub struct Cambio {
    agentes: bool,
}

pub async fn cambiar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Cambio>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let f = fila(&e, id)?;
    e.0.datos.c().execute("UPDATE complementos SET agentes=?2 WHERE id=?1", params![id, p.agentes as i64]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let n = nombre_de(f["complemento"].as_str().unwrap_or(""));
    crate::bitacora::anotar(&e, "sistema", &format!("{} {} que los agentes usen {n}", yo.usuario, if p.agentes { "permitió" } else { "quitó" }), Value::Null);
    refrescar_agentes(&e).await;
    fila(&e, id).map(Json)
}

pub async fn quitar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let f = fila(&e, id)?;
    if f["estado"] == "preparando" {
        return Err(error(StatusCode::CONFLICT, "Espera a que termine de instalarse"));
    }
    let equipo = f["equipo"].as_i64().unwrap_or(0);
    let que = f["complemento"].as_str().unwrap_or("").to_string();
    let cont = if que == CAJA { Some(CONTENEDOR) } else { crate::herramientas::contenedor_de(&que) };
    if let Some(cont) = cont {
        let (codigo, salida) = docker(&e, equipo, &["rm".into(), "-f".into(), cont.into()], 60).await;
        // Si el contenedor ya no estaba, se quita igual de la lista.
        if codigo != 0 && !salida.contains("No such container") && f["estado"] == "lista" {
            return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo quitar: {}", motivo(&salida))));
        }
    }
    e.0.datos.c().execute("DELETE FROM complementos WHERE id=?1", [id]).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo quitar"))?;
    let nombre = nombre_equipo(&e, equipo).unwrap_or_default();
    crate::bitacora::anotar(&e, "sistema", &format!("{} quitó {} de {nombre}", yo.usuario, nombre_de(&que)), json!({ "complemento": que, "equipo": equipo }));
    refrescar_agentes(&e).await;
    Ok(Json(json!({ "id": id, "quitado": true, "imagen": IMAGEN })))
}

#[derive(Deserialize)]
pub struct Probar {
    #[serde(default)]
    url: String,
    /// Para el buscador: qué buscar.
    #[serde(default)]
    q: String,
    #[serde(default)]
    movil: bool,
    #[serde(default)]
    completa: bool,
}

/// El administrador prueba la caja desde el panel (ve la captura).
pub async fn probar_admin(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Probar>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    if f["estado"] != "lista" {
        return Err(error(StatusCode::CONFLICT, "Aún no está listo"));
    }
    if f["complemento"] == crate::herramientas::BUSCADOR {
        let q: String = p.q.trim().chars().take(300).collect();
        if q.is_empty() {
            return Err(error(StatusCode::BAD_REQUEST, "Escribe qué buscar"));
        }
        let r = crate::herramientas::buscar_en(crate::herramientas::CONT_BUSCADOR, &q, 8).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
        return Ok(Json(json!({ "resultados": r })));
    }
    if f["complemento"] != CAJA {
        return Err(error(StatusCode::BAD_REQUEST, "Este complemento no se prueba desde aquí"));
    }
    url_valida(&p.url).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
    probar(&e, f["equipo"].as_i64().unwrap_or(0), &p.url, p.movil, p.completa).await.map(Json).map_err(|m| error(StatusCode::BAD_GATEWAY, &m))
}

// ---------- Desde el socket de cada agente (`crewdeck-probar`) ----------

pub(crate) async fn probar_de_agente(e: &Estado, agente_nombre: &str, p: &Value) -> (StatusCode, Value) {
    let Some(equipo) = caja_para_agentes(e) else {
        return (StatusCode::CONFLICT, json!({ "error": "No hay caja de pruebas para los agentes: el administrador la instala en Ajustes → Complementos" }));
    };
    let url = match url_valida(p["url"].as_str().unwrap_or("")) {
        Ok(u) => u,
        Err(m) => return (StatusCode::BAD_REQUEST, json!({ "error": m })),
    };
    let (movil, completa) = (p["movil"].as_bool().unwrap_or(false), p["completa"].as_bool().unwrap_or(false));
    crate::bitacora::anotar(e, "agente", &format!("{agente_nombre} probó {url} en la caja de pruebas{}", if movil { " (móvil)" } else { "" }), json!({ "complemento": CAJA }));
    match probar(e, equipo, &url, movil, completa).await {
        Ok(v) => (StatusCode::OK, v),
        Err(m) => (StatusCode::BAD_GATEWAY, json!({ "error": m })),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn direcciones() {
        assert_eq!(url_valida(" http://192.168.0.10:8080/a?b=1 ").as_deref(), Ok("http://192.168.0.10:8080/a?b=1"));
        assert!(url_valida("https://ejemplo.com").is_ok() && url_valida("HTTPS://Ejemplo.com/x").is_ok());
        for malo in ["", "ftp://x", "file:///etc/passwd", "javascript:alert(1)", "http://", "http:///x", "http://a b", "http://x/'$(reboot)'", "http://x\"", "http://x/`id`", "http://x\ny", "about:blank", "x.com"] {
            assert!(url_valida(malo).is_err(), "{malo}");
        }
        assert!(url_valida(&format!("http://x/{}", "a".repeat(MAX_URL))).is_err());
    }

    #[test]
    fn argumentos_sin_nada_para_el_shell() {
        let a = argumento("http://x/?q=';rm -rf /;'", true, false);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)));
        let v: Value = serde_json::from_slice(&base64::engine::general_purpose::STANDARD.decode(&a).unwrap()).unwrap();
        assert_eq!(v, json!({ "url": "http://x/?q=';rm -rf /;'", "movil": true, "completa": false }));
    }

    #[test]
    fn ordenes_fijas() {
        let p = pasos_instalar();
        assert_eq!(p[0].1, vec!["pull".to_string(), IMAGEN.into()]);
        assert!(p.iter().all(|(_, a, _)| a.iter().all(|x| !x.contains('\'') && !x.contains('\n'))));
        assert!(p[2].1.contains(&"--memory".to_string()) && p[2].1.contains(&"pwuser".to_string()));
        assert!(p[4].1[4].starts_with("t=$(mktemp /home/pwuser/caja/.probar.XXXXXX) && echo ") && p[4].1[4].ends_with("| base64 -d > \"$t\" && mv -f \"$t\" /home/pwuser/caja/probar.js"));
        // Cada prueba vuelve a escribir probar.js y después lo corre; el único dato de fuera (la URL) va en base64.
        let o = orden_probar("http://x/?q=';reboot;'", false, true);
        assert!(o[..4] == ["exec", CONTENEDOR, "sh", "-c"] && o[4].starts_with(&escribir_probar()) && o[4].contains(" && exec node /home/pwuser/caja/probar.js "));
        assert!(!o[4].contains("reboot") && !o[4].contains('\''));
        assert_eq!(como_shell(&["exec".into(), "a b".into()]), "docker 'exec' 'a b'");
        assert_eq!(como_shell(&["x'y".into()]), "docker 'x'\\''y'");
    }

    #[test]
    fn resultado_de_probar() {
        let v = leer_resultado("aviso: algo\n{\"estado\":200,\"titulo\":\"Hola\",\"captura\":\"iVBO\"}\n").unwrap();
        assert_eq!(v["estado"], 200);
        assert!(leer_resultado("Error: no such container").is_none());
        assert!(leer_resultado("{no es json").is_none());
        assert!(leer_resultado("[1,2]").is_none());
    }

    #[test]
    fn instrucciones_solo_con_caja() {
        assert_eq!(instrucciones(false), "");
        assert!(instrucciones(true).contains("/run/crewdeck/crewdeck-probar"));
        assert!(PROBAR_JS.contains("process.argv[2]") && !PROBAR_JS.contains("child_process"));
        // El bloqueo de la red de casa va dentro: Chromium por el proxy propio, también para localhost.
        assert!(PROBAR_JS.contains("proxy: { server: 'http://127.0.0.1:'") && PROBAR_JS.contains("disable_non_proxied_udp") && PROBAR_JS.contains("'172.16.0.0', 12"));
        // Se instalan la caja y las tres herramientas del 2026-12-24 (estas, solo en este servidor).
        assert!(CATALOGO[0].0 == CAJA && CATALOGO.iter().filter(|c| c.3).count() == 1 + SOLO_AQUI.len());
        assert!(SOLO_AQUI.iter().all(|x| CATALOGO.iter().any(|c| c.0 == *x && c.3) && !detalles(x).0.is_empty()));
        // La IA local (64) tiene su sección: el complemento lleva a ella y no se instala desde aquí.
        assert!(CON_SECCION.iter().all(|(id, enlace)| CATALOGO.iter().any(|c| c.0 == *id && !c.3) && (enlace.starts_with("#/ajustes/") || *enlace == "#/repos")));
    }
}
