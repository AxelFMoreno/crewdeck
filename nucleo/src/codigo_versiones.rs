//! Versiones de las apps instaladas desde su código (§5.34, fase 2): cada 12 h se mira la última versión publicada
//! (release) de cada repo, nunca una rama. Si hay una nueva, la web avisa; «Ver qué cambió» baja esa versión (y la
//! instalada, solo para comparar), repite el análisis y enseña los archivos tocados y el diff de lo que importa
//! (Dockerfile, compose, scripts de arranque, licencia). Actualizar pide siempre la contraseña (construir es ejecutar
//! su código) y guarda la imagen y el código anteriores para «Volver a la anterior».
//!
//! Lo que se actualiza es el compose **instalado** (con los puertos y carpetas que eligió la persona): solo cambian las
//! imágenes que se construyen y sus etiquetas. Si el compose del repo cambió, se avisa para que lo revise a mano.

use crate::api::{admin, error, Estado, R};
use crate::codigo::{Analisis, Fuente};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path as Ruta;
use std::time::{Duration, Instant};

const CADA: Duration = Duration::from_secs(12 * 3600);
/// Tope de lo que se enseña de diff (por archivo y en total) y de la lista de archivos.
const TOPE_DIFF: usize = 24 * 1024;
const TOPE_DIFFS: usize = 96 * 1024;
const TOPE_ARCHIVOS: usize = 300;
/// Un archivo más grande que esto no se compara (su diff entero iría a memoria).
const TOPE_COMPARAR: u64 = 1024 * 1024;

/// Proyectos que se están actualizando: dos actualizaciones a la vez mezclarían las carpetas de código.
static ACTUALIZANDO: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub(crate) struct Turno(String);
impl Turno {
    pub(crate) fn tomar(p: &str) -> Option<Turno> {
        let mut v = ACTUALIZANDO.lock().unwrap_or_else(|x| x.into_inner());
        if v.iter().any(|x| x == p) {
            return None;
        }
        v.push(p.to_string());
        Some(Turno(p.to_string()))
    }
}
impl Drop for Turno {
    fn drop(&mut self) {
        ACTUALIZANDO.lock().unwrap_or_else(|x| x.into_inner()).retain(|x| x != &self.0);
    }
}

struct Fila {
    repo: String,
    referencia: String,
    commit: String,
    licencia: Option<String>,
    fuente: Option<Fuente>,
}

fn fila(e: &Estado, proyecto: &str) -> Option<Fila> {
    e.0.datos
        .c()
        .query_row("SELECT repo, COALESCE(ref,''), commit_, licencia, fuente FROM apps_codigo WHERE proyecto=?1", [proyecto], |r| {
            let fuente: Option<String> = r.get(4)?;
            Ok(Fila { repo: r.get(0)?, referencia: r.get(1)?, commit: r.get(2)?, licencia: r.get(3)?, fuente: fuente.and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| Fuente::de_json(&v)) })
        })
        .ok()
}

/// La última versión publicada y su commit, si es otra que la instalada.
pub(crate) async fn version_nueva(e: &Estado, f: &Fuente, instalado: &str) -> Result<Option<(String, String)>, String> {
    let Some(tag) = crate::codigo::ultima_version(f).await else { return Ok(None) };
    let tmp = e.0.config.datos.clone();
    let mut g = f.clone();
    g.referencia = Some(tag);
    let (refe, commit) = crate::codigo::fijar_commit(&g, &tmp).await?;
    Ok((commit != instalado).then_some((refe, commit)))
}

/// Cada 12 h: anota en `nueva` la versión publicada que aún no está instalada.
pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(300)).await;
        loop {
            let filas: Vec<(String, String)> = {
                let c = e.0.datos.c();
                let Ok(mut q) = c.prepare("SELECT proyecto, commit_ FROM apps_codigo WHERE fuente IS NOT NULL") else { return };
                q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.flatten().collect()).unwrap_or_default()
            };
            for (p, commit) in filas {
                let Some(f) = fila(&e, &p).and_then(|x| x.fuente) else { continue };
                match version_nueva(&e, &f, &commit).await {
                    Ok(n) => {
                        let v = n.map(|(r, c)| json!({ "referencia": r, "commit": c, "visto": crate::datos::ahora() }).to_string());
                        let _ = e.0.datos.c().execute("UPDATE apps_codigo SET nueva=?1 WHERE proyecto=?2 AND commit_=?3", rusqlite::params![v, p, commit]);
                    }
                    Err(m) => eprintln!("Apps desde código: {p}: {m}"),
                }
            }
            // Las de otros equipos (§5.35): la misma consulta, aquí (no hace falta el equipo).
            for (eq, p, fuente, commit) in crate::apps_remotas::de_codigo(&e) {
                let Some(f) = Fuente::de_json(&fuente) else { continue };
                match version_nueva(&e, &f, &commit).await {
                    Ok(n) => {
                        let v = n.map(|(r, c)| json!({ "referencia": r, "commit": c, "visto": crate::datos::ahora() }).to_string());
                        let _ = e.0.datos.c().execute("UPDATE apps_equipos SET nueva=?1 WHERE equipo=?2 AND proyecto=?3 AND huella=?4", rusqlite::params![v, eq, p, commit]);
                    }
                    Err(m) => eprintln!("Apps desde código en el equipo {eq}: {p}: {m}"),
                }
            }
            tokio::time::sleep(CADA).await;
        }
    });
}

/// `GET /api/tienda/codigo/apps`: las apps instaladas desde su código en este servidor.
pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let dir = crate::docker::dir_proyectos(&e);
    let c = e.0.datos.c();
    let mut q = c.prepare("SELECT proyecto, repo, ref, commit_, licencia, construido, nueva, anterior FROM apps_codigo ORDER BY proyecto").map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &x.to_string()))?;
    let v: Vec<Value> = q
        .query_map([], |r| {
            let (nueva, anterior): (Option<String>, Option<String>) = (r.get(6)?, r.get(7)?);
            let p: String = r.get(0)?;
            Ok(json!({
                "proyecto": p, "repo": r.get::<_, String>(1)?, "referencia": r.get::<_, Option<String>>(2)?, "commit": r.get::<_, String>(3)?,
                "licencia": r.get::<_, Option<String>>(4)?, "construido": r.get::<_, i64>(5)?,
                "nueva": nueva.and_then(|s| serde_json::from_str::<Value>(&s).ok()),
                "anterior": anterior.and_then(|s| serde_json::from_str::<Value>(&s).ok()).map(|a| json!({ "referencia": a["referencia"], "commit": a["commit"] })),
            }))
        })
        .map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &x.to_string()))?
        .flatten()
        // Solo las que siguen instaladas (un proyecto quitado a mano no sale).
        .filter(|x| x["proyecto"].as_str().is_some_and(|p| dir.join(p).join("compose.yaml").is_file()))
        .collect();
    Ok(Json(json!({ "apps": v })))
}

/// Archivos cuyo cambio importa para la seguridad: se enseña su diff.
pub(crate) fn importa(ruta: &str) -> bool {
    let n = ruta.rsplit('/').next().unwrap_or(ruta).to_ascii_lowercase();
    n.starts_with("dockerfile") || n.ends_with(".dockerfile") || n.starts_with("license") || n.starts_with("licence") || n.starts_with("copying")
        || ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml", ".dockerignore", "package.json", "requirements.txt", "go.mod", "cargo.toml", "makefile"].contains(&n.as_str())
        || n.ends_with(".sh") || n.starts_with("entrypoint") || n.starts_with("docker-entrypoint")
}

/// Una línea de `git diff --name-status -z` partida (estado, ruta). Los renombres traen dos rutas: se usa la nueva.
fn nombres(salida: &str) -> Vec<(String, String)> {
    let mut v = vec![];
    let mut it = salida.split('\0').filter(|x| !x.is_empty());
    while let Some(estado) = it.next() {
        let Some(a) = it.next() else { break };
        let ruta = if estado.starts_with('R') || estado.starts_with('C') { it.next().unwrap_or(a) } else { a };
        // Lo que se enseña en la web: sin caracteres de control.
        v.push((estado.chars().take(1).collect(), ruta.chars().filter(|c| !c.is_control()).collect()));
    }
    v
}

fn cortar(mut s: String, tope: usize) -> (String, bool) {
    if s.len() <= tope {
        return (s, false);
    }
    let mut i = tope;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    s.truncate(i);
    (s, true)
}

/// Qué cambió entre los dos commits (los dos ya bajados en `dir`): archivos tocados y diffs de lo que importa.
async fn cambios(dir: &Ruta, http: bool, antes: &str, ahora: &str, carpeta: &str) -> Result<Value, String> {
    let git = |args: Vec<String>| async move {
        let a: Vec<&str> = args.iter().map(|x| x.as_str()).collect();
        crate::codigo::git(dir, http, &a, 120).await
    };
    let base = ["--literal-pathspecs".to_string(), "-c".into(), "diff.renames=true".into(), "diff".into(), "--no-ext-diff".into(), "--no-textconv".into(), "--no-color".into()];
    let mut args: Vec<String> = base.to_vec();
    args.extend(["--name-status".into(), "-z".into(), antes.into(), ahora.into()]);
    let lista = nombres(&git(args).await?);
    let total = lista.len();
    let mut diffs = vec![];
    let mut usado = 0usize;
    for (_, ruta) in lista.iter().filter(|(_, r)| importa(r)) {
        if usado >= TOPE_DIFFS {
            break;
        }
        let dentro = carpeta.is_empty() || ruta.starts_with(&format!("{carpeta}/"));
        // El tamaño de los dos lados, antes de pedir el diff.
        let mut grande = false;
        for c in [antes, ahora] {
            let n = git(vec!["cat-file".into(), "-s".into(), format!("{c}:{ruta}")]).await.ok().and_then(|x| x.trim().parse::<u64>().ok()).unwrap_or(0);
            grande |= n > TOPE_COMPARAR;
        }
        if grande {
            diffs.push(json!({ "archivo": ruta, "diff": "(archivo de más de 1 MB: no se compara aquí)", "cortado": true, "de_la_app": dentro }));
            continue;
        }
        let mut args: Vec<String> = base.to_vec();
        args.extend([antes.into(), ahora.into(), "--".into(), ruta.clone()]);
        let texto = git(args).await.unwrap_or_default();
        let (texto, cortado) = cortar(texto, TOPE_DIFF.min(TOPE_DIFFS - usado));
        usado += texto.len();
        diffs.push(json!({ "archivo": ruta, "diff": texto, "cortado": cortado, "de_la_app": dentro }));
    }
    let archivos: Vec<Value> = lista.iter().take(TOPE_ARCHIVOS).map(|(e, r)| json!({ "estado": e, "archivo": r })).collect();
    Ok(json!({ "total_archivos": total, "archivos": archivos, "diffs": diffs }))
}

/// Número de commits entre las dos versiones, si la forja lo dice (solo informativo).
async fn commits_entre(f: &Fuente, antes: &str, ahora: &str) -> Option<i64> {
    let url = match f.forja {
        crate::codigo::Forja::GitHub => format!("https://api.github.com/repos/{}/{}/compare/{antes}...{ahora}", f.dueno, f.repo),
        crate::codigo::Forja::Forgejo => format!("{}/api/v1/repos/{}/{}/compare/{antes}...{ahora}", f.base, f.dueno, f.repo),
    };
    crate::modo_equipo::http(&url, None, None, 20).await.ok()?["total_commits"].as_i64()
}

#[derive(Deserialize, Default)]
pub struct Revisar {
    /// Una versión concreta (etiqueta) en vez de la última publicada.
    #[serde(default)]
    pub(crate) referencia: String,
}

/// `POST /api/tienda/codigo/apps/{proyecto}/revisar`: baja la versión nueva (sin ejecutar nada), la analiza y dice qué
/// cambió. Devuelve un análisis que solo vale para actualizar ese proyecto.
pub async fn revisar(State(e): State<Estado>, h: HeaderMap, Path(proyecto): Path<String>, cuerpo: axum::body::Bytes) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let p: Revisar = if cuerpo.is_empty() { Revisar::default() } else { serde_json::from_slice(&cuerpo).map_err(|_| error(StatusCode::BAD_REQUEST, "Petición no válida"))? };
    if !crate::docker::proyecto_valido(&proyecto) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre de proyecto no válido"));
    }
    let x = fila(&e, &proyecto).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese proyecto no se instaló desde su código"))?;
    let f = x.fuente.clone().ok_or_else(|| error(StatusCode::CONFLICT, "Esta app se instaló con una versión de Crewdeck que no guardaba su origen: vuelve a instalarla"))?;
    let v = revisar_comun(&e, &yo, &f, &x.repo, &x.referencia, &x.commit, x.licencia.as_deref(), &proyecto, proyecto.clone(), &p.referencia).await?;
    if v["al_dia"] == true {
        let _ = e.0.datos.c().execute("UPDATE apps_codigo SET nueva=NULL WHERE proyecto=?1", [&proyecto]);
    }
    Ok(Json(v))
}

/// Lo común de «Ver qué cambió» (aquí o en otro equipo): fija la versión nueva, la baja junto a la instalada, compara y
/// analiza. `clave` es lo único que la revisión podrá actualizar (el proyecto, o «equipo/proyecto»).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn revisar_comun(e: &Estado, yo: &crate::datos::Usuario, f: &Fuente, repo: &str, ref_actual: &str, commit_actual: &str, licencia_actual: Option<&str>, proyecto: &str, clave: String, pedida: &str) -> R<Value> {
    let al_dia = || json!({ "al_dia": true, "referencia": ref_actual, "commit": commit_actual });
    let (referencia, commit) = if pedida.trim().is_empty() {
        match version_nueva(e, f, commit_actual).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))? {
            Some(n) => n,
            None => return Ok(al_dia()),
        }
    } else {
        let r = pedida.trim();
        if !crate::codigo::referencia_valida(r) {
            return Err(error(StatusCode::BAD_REQUEST, "La versión no es válida"));
        }
        let mut g = f.clone();
        g.referencia = Some(r.to_string());
        crate::codigo::fijar_commit(&g, &e.0.config.datos).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?
    };
    if commit == commit_actual {
        return Ok(al_dia());
    }
    if !(commit_actual.len() == 40 && commit_actual.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(error(StatusCode::CONFLICT, "No se sabe qué versión está instalada: vuelve a instalarla"));
    }
    crate::codigo::limpiar(e);
    if crate::codigo::con(|m| m.values().filter(|a| a.por == yo.id).count()) >= 3 {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Ya tienes tres análisis sin instalar: espera a que caduquen (una hora) o instala alguno"));
    }
    let id = crate::codigo::id_nuevo();
    let dir = crate::codigo::dir_codigo(e).join(&id);
    std::fs::create_dir_all(&dir).map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &x.to_string()))?;
    crate::codigo::en_curso(|v| v.push(dir.clone()));
    let http = f.base.starts_with("http://");
    let r = async {
        crate::codigo::bajar(f, &commit, &dir).await?;
        // La instalada, solo para comparar (sin sacar sus archivos).
        let url = f.git();
        crate::codigo::git(&dir, http, &["fetch", "-q", "--depth", "1", "--no-tags", "--no-recurse-submodules", "--", &url, commit_actual], 600).await.map_err(|m| format!("No se pudo bajar la versión instalada para comparar: {m}"))?;
        if crate::codigo::tam(&dir) > 2 * crate::codigo::TOPE {
            return Err("Las dos versiones juntas ocupan demasiado: Crewdeck no las compara".to_string());
        }
        cambios(&dir, http, commit_actual, &commit, &f.carpeta).await
    }
    .await;
    let mut que = match r {
        Ok(v) => v,
        Err(m) => {
            crate::codigo::en_curso(|v| v.retain(|d| d != &dir));
            let _ = std::fs::remove_dir_all(&dir);
            return Err(error(StatusCode::BAD_GATEWAY, &m));
        }
    };
    let mut inf = crate::codigo::analizar(&dir, f, &commit, proyecto);
    let licencia = inf["licencia"].as_str().map(String::from);
    if licencia.as_deref() != licencia_actual {
        let texto = format!("La licencia cambió: antes {}, ahora {}", licencia_actual.unwrap_or("ninguna"), licencia.as_deref().unwrap_or("ninguna"));
        if let Some(a) = inf["avisos"].as_array_mut() {
            a.push(crate::codigo::aviso("alto", "licencia", texto, None, None));
        }
    }
    if que["diffs"].as_array().is_some_and(|d| d.iter().any(|x| x["archivo"].as_str().is_some_and(|a| a.rsplit('/').next().is_some_and(|n| n.contains("compose"))) && x["de_la_app"] == true)) {
        if let Some(a) = inf["avisos"].as_array_mut() {
            a.push(crate::codigo::aviso("medio", "compose", "El compose del repositorio cambió: Crewdeck mantiene el tuyo (puertos y carpetas) y solo cambia la imagen. Si la versión nueva necesita otro servicio, variable o carpeta, cámbialo en Docker → Proyectos".into(), None, None));
        }
    }
    que["commits"] = json!(commits_entre(f, commit_actual, &commit).await);
    let avisos = inf["avisos"].as_array().cloned().unwrap_or_default();
    crate::codigo::en_curso(|v| v.retain(|d| d != &dir));
    crate::codigo::con(|m| {
        m.insert(
            id.clone(),
            Analisis { fuente: f.clone(), referencia: referencia.clone(), commit: commit.clone(), dir: dir.clone(), licencia: licencia.clone(), avisos: avisos.clone(), nombre: proyecto.to_string(), hasta: Instant::now() + crate::codigo::CADUCA, por: yo.id, actualiza: Some(clave) },
        )
    });
    crate::bitacora::anotar(e, "docker", &format!("{} revisó la versión {referencia} de {} ({proyecto})", yo.usuario, f.web()), json!({ "proyecto": proyecto, "commit": commit }));
    Ok(json!({
        "analisis": id, "proyecto": proyecto, "repo": repo, "referencia": referencia, "commit": commit,
        "instalada": { "referencia": ref_actual, "commit": commit_actual, "licencia": licencia_actual },
        "licencia": licencia, "estado": inf["estado"], "avisos": avisos, "cambios": que,
    }))
}

#[derive(Deserialize)]
pub struct Actualizar {
    analisis: String,
    #[serde(default)]
    acepto_licencia: bool,
    #[serde(default)]
    acepto_alto: bool,
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    #[serde(default)]
    codigo_portero: String,
}

/// Cambia en el compose instalado las imágenes que se construyen (nombre con el commit nuevo y etiquetas OCI).
pub(crate) fn compose_nuevo(c: &mut Value, f: &Fuente, referencia: &str, commit: &str, licencia: Option<&str>) -> Result<Vec<String>, String> {
    let imagenes = crate::codigo::fijar_builds(c, f, commit, licencia)?;
    if let Some(x) = c.get_mut("x-crewdeck").filter(|x| x.is_object()) {
        x["codigo"] = json!({ "repo": f.web(), "referencia": referencia, "commit": commit, "licencia": licencia });
    }
    Ok(imagenes)
}

/// `POST /api/tienda/codigo/apps/{proyecto}/actualizar`: construye la versión revisada y la pone en marcha. Si algo
/// falla, vuelve el compose y el código de antes.
pub async fn actualizar(State(e): State<Estado>, axum::extract::ConnectInfo(ip): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path(proyecto): Path<String>, Json(p): Json<Actualizar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let _turno = Turno::tomar(&proyecto).ok_or_else(|| error(StatusCode::CONFLICT, "Esta app ya se está actualizando"))?;
    let (f, referencia, commit, codigo, licencia, avisos) = crate::codigo::con(|m| {
        m.get(&p.analisis)
            .filter(|a| a.hasta > Instant::now() && a.por == yo.id && a.actualiza.as_deref() == Some(proyecto.as_str()))
            .map(|a| (a.fuente.clone(), a.referencia.clone(), a.commit.clone(), a.dir.clone(), a.licencia.clone(), a.avisos.clone()))
    })
    .ok_or_else(|| error(StatusCode::GONE, "Esa revisión caducó o no es de esta app: vuelve a mirar qué cambió"))?;
    let x = fila(&e, &proyecto).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese proyecto no se instaló desde su código"))?;
    if avisos.iter().any(|a| a["nivel"] == "bloqueo") {
        return Err(error(StatusCode::CONFLICT, "La versión nueva no es compatible: revisa el análisis"));
    }
    if avisos.iter().any(|a| a["tema"] == "licencia" && a["nivel"] == "alto") && !p.acepto_licencia {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Marca que entiendes lo que dice la licencia para seguir".into(), Some(json!({ "falta": "licencia" }))));
    }
    if avisos.iter().any(|a| a["nivel"] == "alto" && a["tema"] != "licencia") && !p.acepto_alto {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Hay avisos de riesgo alto: léelos y acéptalos para seguir".into(), Some(json!({ "falta": "alto" }))));
    }
    let lugar = crate::tienda::Lugar::de(&e, &proyecto);
    let actual = std::fs::read_to_string(lugar.proyecto.join("compose.yaml")).map_err(|_| error(StatusCode::NOT_FOUND, "Ese proyecto no lo gestiona Crewdeck"))?;
    let mut c = crate::tienda::leer_compose(&actual).map_err(|m| error(StatusCode::CONFLICT, &format!("El compose instalado no se puede leer: {m}")))?;
    let imagenes = compose_nuevo(&mut c, &f, &referencia, &commit, licencia.as_deref()).map_err(|m| error(StatusCode::CONFLICT, &format!("El compose instalado no se puede actualizar: {m}")))?;
    // Lo que el compose ya tenía se revisa otra vez (pudo cambiarse a mano en Docker → Proyectos).
    crate::tienda::rechazar_bloqueos(&c, &lugar)?;
    let r = crate::tienda::riesgos(&c, &lugar);
    let mut especiales = crate::tienda::delicados(&r);
    especiales.insert(0, format!("Construye y ejecuta el código de {} @ {}", f.web(), &commit[..12]));
    crate::tienda::reautenticar(&e, ip.ip(), &yo, &proyecto, &especiales, &p.mi_contrasena, &p.codigo, &p.codigo_portero, "actualizar una app desde su código").await?;
    let texto = serde_json::to_string_pretty(&c).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo preparar la app"))?;
    // Ya con la contraseña: la revisión se gasta aquí (una sola vez).
    if crate::codigo::con(|m| m.remove(&p.analisis)).is_none() {
        return Err(error(StatusCode::GONE, "Esa revisión ya se usó o caducó: vuelve a mirar qué cambió"));
    }
    // El código: el de ahora pasa a «codigo-anterior» (para volver atrás) y el revisado a «codigo».
    let (cod, ant) = (lugar.proyecto.join("codigo"), lugar.proyecto.join("codigo-anterior"));
    let _ = std::fs::remove_dir_all(&ant);
    if cod.exists() {
        std::fs::rename(&cod, &ant).map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &format!("No se pudo guardar el código anterior: {x}")))?;
    }
    let deshacer_codigo = || {
        let _ = std::fs::remove_dir_all(&cod);
        let _ = std::fs::rename(&ant, &cod);
    };
    if let Err(x) = std::fs::rename(&codigo, &cod) {
        deshacer_codigo();
        return Err(error(StatusCode::INTERNAL_SERVER_ERROR, &format!("No se pudo preparar el código: {x}")));
    }
    let _ = std::fs::remove_dir_all(cod.join(".git"));
    crate::bitacora::anotar(&e, "docker", &format!("{} actualiza «{proyecto}» a {} @ {}", yo.usuario, f.web(), &commit[..12]), json!({ "proyecto": proyecto, "repo": f.web(), "commit": commit, "antes": x.commit }));
    let v = match crate::docker::actualizar_interno(&e, &proyecto, Some(&texto)).await {
        Ok(v) => v,
        Err(er) => {
            deshacer_codigo();
            return Err(er);
        }
    };
    let anterior: Option<String> = e.0.datos.c().query_row("SELECT json_object('referencia', ref, 'commit', commit_, 'licencia', licencia, 'imagenes', json(imagenes), 'informe', json(informe)) FROM apps_codigo WHERE proyecto=?1", [&proyecto], |r| r.get(0)).ok();
    let _ = e.0.datos.c().execute(
        "UPDATE apps_codigo SET ref=?1, commit_=?2, licencia=?3, imagenes=?4, informe=?5, construido=?6, nueva=NULL, anterior=?7 WHERE proyecto=?8",
        rusqlite::params![referencia, commit, licencia, json!(imagenes).to_string(), json!(avisos).to_string(), crate::datos::ahora(), anterior, proyecto],
    );
    extra_codigo(&lugar.proyecto, &json!({ "repo": f.web(), "referencia": referencia, "commit": commit, "licencia": licencia }));
    Ok(Json(json!({ "ok": true, "proyecto": proyecto, "referencia": referencia, "commit": commit, "salida": v["salida"] })))
}

pub(crate) fn extra_codigo(dir: &Ruta, codigo: &Value) {
    let ruta = dir.join(crate::tienda::ARCHIVO_EXTRA);
    if let Some(mut v) = std::fs::read_to_string(&ruta).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        v["codigo"] = codigo.clone();
        let _ = std::fs::write(&ruta, v.to_string());
    }
}

/// Tras «Volver a la anterior» de Docker → Proyectos (ya con el compose y las imágenes de antes): el código y los datos
/// de la versión anterior vuelven a ser los actuales.
pub(crate) fn al_volver(e: &Estado, proyecto: &str) {
    let ant: Option<String> = e.0.datos.c().query_row("SELECT anterior FROM apps_codigo WHERE proyecto=?1", [proyecto], |r| r.get(0)).ok().flatten();
    let Some(a) = ant.and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return };
    let Some(commit) = a["commit"].as_str().filter(|c| c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit())) else { return };
    let dir = crate::tienda::Lugar::de(e, proyecto).proyecto;
    // Si después de actualizar desde el código se actualizó desde Docker (o se editó el compose), «volver» deshizo eso
    // otro: la versión del código no cambia.
    if !std::fs::read_to_string(dir.join("compose.yaml")).is_ok_and(|t| t.contains(commit)) {
        return;
    }
    let _ = e.0.datos.c().execute(
        "UPDATE apps_codigo SET ref=?1, commit_=?2, licencia=?3, imagenes=?4, informe=?5, anterior=NULL, nueva=NULL WHERE proyecto=?6",
        rusqlite::params![a["referencia"].as_str(), commit, a["licencia"].as_str(), a["imagenes"].to_string(), a["informe"].to_string(), proyecto],
    );
    let (cod, ant) = (dir.join("codigo"), dir.join("codigo-anterior"));
    if ant.is_dir() {
        let _ = std::fs::remove_dir_all(&cod);
        let _ = std::fs::rename(&ant, &cod);
    }
    extra_codigo(&dir, &json!({ "repo": a["repo"].as_str().map(String::from).or_else(|| fila(e, proyecto).map(|f| f.repo)), "referencia": a["referencia"], "commit": commit, "licencia": a["licencia"] }));
    crate::bitacora::anotar(e, "docker", &format!("«{proyecto}» volvió a {}", &commit[..12]), json!({ "proyecto": proyecto, "commit": commit }));
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn archivos_que_importan() {
        for s in ["Dockerfile", "web/Dockerfile.prod", "x/app.dockerfile", "LICENSE", "COPYING.md", "compose.yaml", "a/docker-compose.yml", "entrypoint.sh", "scripts/x.sh", "package.json"] {
            assert!(importa(s), "{s}");
        }
        for s in ["README.md", "src/main.rs", "docs/compose.md", "dockerfiles.txt.bak/x.py"] {
            assert!(!importa(s), "{s}");
        }
    }

    #[test]
    fn nombres_de_git() {
        let v = nombres("M\0Dockerfile\0R100\0viejo.sh\0nuevo.sh\0A\0a\x1b[31mb\0");
        assert_eq!(v, vec![("M".into(), "Dockerfile".into()), ("R".into(), "nuevo.sh".into()), ("A".into(), "a[31mb".into())]);
        assert_eq!(cortar("ñññ".into(), 3), ("ñ".into(), true));
    }

    #[test]
    fn compose_actualizado() {
        let f = crate::codigo::leer_enlace("https://github.com/traefik/whoami", "").unwrap();
        let viejo = "1111111111111111111111111111111111111111";
        let nuevo = "2222222222222222222222222222222222222222";
        let mut c = json!({ "name": "whoami", "x-crewdeck": { "titulo": "whoami", "codigo": { "commit": viejo } }, "services": { "app": { "image": "crewdeck-codigo/traefik-whoami:111111111111", "build": { "context": "./codigo", "labels": { "org.opencontainers.image.revision": viejo } }, "ports": ["8081:80"], "volumes": ["/DATA/AppData/whoami:/datos"] } } });
        let i = compose_nuevo(&mut c, &f, "v1.11.0", nuevo, Some("Apache-2.0")).unwrap();
        assert_eq!(i, vec!["crewdeck-codigo/traefik-whoami:222222222222"]);
        assert_eq!(c["services"]["app"]["image"], "crewdeck-codigo/traefik-whoami:222222222222");
        assert_eq!(c["services"]["app"]["build"]["labels"]["org.opencontainers.image.revision"], nuevo);
        assert_eq!(c["services"]["app"]["ports"][0], "8081:80");
        assert_eq!(c["x-crewdeck"]["codigo"]["referencia"], "v1.11.0");
        // Un compose cambiado a mano con algo que no se admite no se actualiza.
        let mut c = json!({ "services": { "app": { "build": { "context": "./codigo", "secrets": ["x"] } } } });
        assert!(compose_nuevo(&mut c, &f, "v1", nuevo, None).is_err());
    }

    #[test]
    fn fuente_guardada() {
        for u in ["https://github.com/traefik/whoami", "https://github.com/docker/awesome-compose/tree/master/flask", "http://192.168.1.50:3000/equipo/app/src/branch/main/web"] {
            let f = crate::codigo::leer_enlace(u, "").unwrap();
            let g = Fuente::de_json(&f.a_json()).unwrap();
            assert_eq!((g.base, g.dueno, g.repo, g.carpeta, g.referencia), (f.base, f.dueno, f.repo, f.carpeta, None));
        }
        assert!(Fuente::de_json(&json!({ "base": "http://127.0.0.1:3000", "dueno": "a", "repo": "b" })).is_none());
        assert!(Fuente::de_json(&json!({ "base": "https://github.com", "dueno": "a", "repo": "b;rm" })).is_none());
    }
}
