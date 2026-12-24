//! Actualizar y volver atrás las apps instaladas en otros equipos (§5.35, fase 5): las de la tienda y las construidas
//! desde su código. Lo mismo que en este servidor, con los datos de ese equipo:
//!   - tienda: el compose nuevo de la tienda, con la carpeta de datos y los puertos que ya tenía; las imágenes que
//!     cambian se enseñan antes (y se bajan allí, por su digest);
//!   - código: «Ver qué cambió» (la misma revisión que aquí) y, al actualizar, el código nuevo viaja por rsync y se
//!     construye allí; el de antes queda en `codigo-anterior`.
//!
//! Siempre con la contraseña: allí no hay portero que lo vuelva a revisar. Lo de antes (compose, imágenes, versión)
//! se guarda en Crewdeck (`apps_equipos.anterior`), no en el equipo: «volver» escribe lo que Crewdeck aprobó.

use crate::api::{admin, error, Estado, R};
use crate::tienda_equipos::{cs, CARPETA_APPS};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;

#[derive(Clone, Debug)]
struct Fila {
    equipo: i64,
    proyecto: String,
    tienda: i64,
    app: String,
    base_datos: String,
    carpeta: String,
    compose: String,
    imagenes: Value,
    huella: String,
    instalada: i64,
    por: String,
    fuente: Option<Value>,
    nueva: Option<Value>,
    anterior: Option<Value>,
}

fn json_de(s: Option<String>) -> Option<Value> {
    s.and_then(|x| serde_json::from_str(&x).ok())
}

fn filas(e: &Estado, donde: &str, p: &[&dyn rusqlite::ToSql]) -> Vec<Fila> {
    let c = e.0.datos.c();
    let sql = format!("SELECT equipo, proyecto, tienda, app, base_datos, carpeta, compose, imagenes, COALESCE(huella,''), instalada, por, fuente, nueva, anterior FROM apps_equipos {donde}");
    let Ok(mut q) = c.prepare(&sql) else { return vec![] };
    q.query_map(p, |r| {
        Ok(Fila {
            equipo: r.get(0)?, proyecto: r.get(1)?, tienda: r.get(2)?, app: r.get(3)?, base_datos: r.get(4)?, carpeta: r.get(5)?, compose: r.get(6)?,
            imagenes: json_de(r.get(7)?).unwrap_or(Value::Null), huella: r.get(8)?, instalada: r.get(9)?, por: r.get(10)?,
            fuente: json_de(r.get(11)?), nueva: json_de(r.get(12)?), anterior: json_de(r.get(13)?),
        })
    })
    .map(|f| f.flatten().collect())
    .unwrap_or_default()
}

fn fila(e: &Estado, equipo: i64, proyecto: &str) -> R<Fila> {
    if !crate::docker::proyecto_valido(proyecto) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre de proyecto no válido"));
    }
    let f = filas(e, "WHERE equipo=?1 AND proyecto=?2", &[&equipo, &proyecto]).pop().ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa app no está instalada en ese equipo desde Crewdeck"))?;
    // La carpeta la escribió Crewdeck, pero se comprueba igual: dentro de ~/crewdeck-apps y con el nombre del proyecto.
    let ok = f.carpeta.starts_with('/') && f.carpeta.ends_with(&format!("/{CARPETA_APPS}/{proyecto}")) && !f.carpeta.contains("/../") && !f.carpeta.chars().any(|c| c.is_control());
    if !ok {
        return Err(error(StatusCode::CONFLICT, "La carpeta guardada de esa app no es válida"));
    }
    Ok(f)
}

fn leer(t: &str) -> Value {
    serde_json::from_str(t).or_else(|_| crate::tienda::leer_compose(t)).unwrap_or(Value::Null)
}

/// Versión de la app desde código que dice su compose (`x-crewdeck.codigo`).
fn codigo_de(compose: &Value) -> Value {
    compose["x-crewdeck"]["codigo"].clone()
}

fn nueva_de_tienda(e: &Estado, f: &Fila) -> Option<bool> {
    if f.huella.is_empty() {
        return None;
    }
    let t = crate::tienda::leer_compose_app(e, f.tienda, &f.app).ok()?;
    Some(crate::tienda::huella(&t) != f.huella)
}

/// `GET /api/tienda/equipos/apps`: las apps que Crewdeck instaló en otros equipos, con su versión y si hay otra.
pub async fn lista(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let e2 = e.clone();
    let v = tokio::task::spawn_blocking(move || {
        let nombres: HashMap<i64, String> = {
            let c = e2.0.datos.c();
            let mut q = c.prepare("SELECT id, nombre FROM equipos").ok();
            q.as_mut().map(|q| q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.flatten().collect()).unwrap_or_default()).unwrap_or_default()
        };
        filas(&e2, "ORDER BY equipo, proyecto", &[])
            .into_iter()
            .filter_map(|f| {
                let nombre = nombres.get(&f.equipo)?.clone();
                let compose = leer(&f.compose);
                let base = json!({ "equipo": f.equipo, "equipo_nombre": nombre, "proyecto": f.proyecto, "instalada": f.instalada, "por": f.por, "anterior": f.anterior.is_some() });
                let mut x = base;
                if f.tienda > 0 {
                    x["tipo"] = json!("tienda");
                    x["tienda"] = json!(f.tienda);
                    x["app"] = json!(f.app);
                    x["titulo"] = compose["x-casaos"]["title"]["en_us"].as_str().or(compose["x-crewdeck"]["titulo"].as_str()).map(String::from).map(Value::from).unwrap_or(json!(f.app));
                    x["nueva"] = json!(nueva_de_tienda(&e2, &f) == Some(true));
                } else {
                    let k = codigo_de(&compose);
                    x["tipo"] = json!("codigo");
                    x["repo"] = json!(f.app);
                    x["referencia"] = k["referencia"].clone();
                    x["commit"] = json!(f.huella);
                    x["licencia"] = k["licencia"].clone();
                    x["nueva"] = f.nueva.clone().unwrap_or(Value::Null);
                    x["sin_origen"] = json!(f.fuente.is_none());
                }
                Some(x)
            })
            .collect::<Vec<Value>>()
    })
    .await
    .unwrap_or_default();
    Ok(Json(json!({ "apps": v })))
}

/// `POST /api/tienda/equipos/{equipo}/apps/{proyecto}/revisar`: «Ver qué cambió» de una app desde código de ese equipo.
pub async fn revisar(State(e): State<Estado>, h: HeaderMap, Path((equipo, proyecto)): Path<(i64, String)>, cuerpo: axum::body::Bytes) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let p: crate::codigo_versiones::Revisar = if cuerpo.is_empty() { Default::default() } else { serde_json::from_slice(&cuerpo).map_err(|_| error(StatusCode::BAD_REQUEST, "Petición no válida"))? };
    let f = fila(&e, equipo, &proyecto)?;
    if f.tienda > 0 {
        return Err(error(StatusCode::BAD_REQUEST, "Esa app es de una tienda: se actualiza con «Actualizar»"));
    }
    let fuente = f.fuente.as_ref().and_then(crate::codigo::Fuente::de_json).ok_or_else(|| error(StatusCode::CONFLICT, "Esta app se instaló con una versión de Crewdeck que no guardaba su origen: vuelve a instalarla"))?;
    let k = codigo_de(&leer(&f.compose));
    let v = crate::codigo_versiones::revisar_comun(&e, &yo, &fuente, &f.app, k["referencia"].as_str().unwrap_or(""), &f.huella, k["licencia"].as_str(), &proyecto, format!("{equipo}/{proyecto}"), &p.referencia).await?;
    if v["al_dia"] == true {
        let _ = e.0.datos.c().execute("UPDATE apps_equipos SET nueva=NULL WHERE equipo=?1 AND proyecto=?2", params![equipo, proyecto]);
    }
    let mut v = v;
    v["equipo"] = json!(equipo);
    Ok(Json(v))
}

#[derive(Deserialize, Default)]
pub struct Actualizar {
    /// Solo apps desde código: la revisión de «Ver qué cambió».
    #[serde(default)]
    analisis: String,
    #[serde(default)]
    acepto_riesgos: bool,
    #[serde(default)]
    acepto_licencia: bool,
    #[serde(default)]
    acepto_alto: bool,
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    /// Servicio → imagen (con digest) que la persona vio y aceptó (428 `imagenes_nuevas`).
    #[serde(default)]
    imagenes: Option<HashMap<String, String>>,
}

/// Escribe compose y datos en el equipo y lo pone en marcha. Si no arranca, vuelven los de antes (y el código de antes,
/// si se pasó uno nuevo) y se dice qué salió.
#[allow(clippy::too_many_arguments)]
async fn aplicar(e: &Estado, f: &Fila, equipo: &str, compose: &str, extra: &str, antes: (&str, &str), construir: bool, codigo_nuevo: bool) -> R<String> {
    let q = cs(&f.carpeta);
    let n = cs(&f.proyecto);
    let restaurar_codigo = format!("cd {q} && if [ -d codigo-anterior ]; then rm -rf codigo && mv codigo-anterior codigo; fi");
    if let Err(x) = crate::tienda_equipos::escribir(e, f.equipo, &f.carpeta, compose, extra, equipo).await {
        if codigo_nuevo {
            let _ = crate::equipos::ejecutar(e, f.equipo, &restaurar_codigo, 120).await;
        }
        let _ = crate::tienda_equipos::escribir(e, f.equipo, &f.carpeta, antes.0, antes.1, equipo).await;
        return Err(x);
    }
    let (c, salida) = crate::equipos::ejecutar(e, f.equipo, &format!("cd {q} && docker compose -p {n} up -d --remove-orphans{} 2>&1", if construir { " --build" } else { "" }), 45 * 60).await;
    let salida: String = salida.lines().rev().take(80).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    if c != 0 {
        if codigo_nuevo {
            let _ = crate::equipos::ejecutar(e, f.equipo, &restaurar_codigo, 120).await;
        }
        let _ = crate::tienda_equipos::escribir(e, f.equipo, &f.carpeta, antes.0, antes.1, equipo).await;
        let _ = crate::equipos::ejecutar(e, f.equipo, &format!("cd {q} && docker compose -p {n} up -d --remove-orphans 2>&1"), 30 * 60).await;
        return Err(crate::api::Error(StatusCode::BAD_GATEWAY, format!("La versión nueva no arrancó en {equipo}: se dejó la de antes"), Some(json!({ "salida": salida }))));
    }
    Ok(salida)
}

/// Los datos de Crewdeck (`tienda.json`) que corresponden a lo instalado ahora (para poder volver a escribirlos).
fn extra_actual(e: &Estado, f: &Fila) -> String {
    if f.tienda > 0 {
        let url = crate::tienda::tienda(e, f.tienda).ok().map(|t| t["url"].clone()).unwrap_or(Value::Null);
        json!({ "tienda": f.tienda, "app": f.app, "url_tienda": url, "base_datos": f.base_datos, "instalada": f.instalada, "huella": f.huella, "imagenes": f.imagenes, "por": f.por }).to_string()
    } else {
        json!({ "codigo": codigo_de(&leer(&f.compose)), "base_datos": f.base_datos, "instalada": f.instalada, "imagenes": f.imagenes["fijadas"], "por": f.por }).to_string()
    }
}

fn anterior_de(e: &Estado, f: &Fila) -> String {
    json!({ "compose": f.compose, "imagenes": f.imagenes, "huella": f.huella, "extra": extra_actual(e, f) }).to_string()
}

/// `POST /api/tienda/equipos/{equipo}/apps/{proyecto}/actualizar`.
pub async fn actualizar(State(e): State<Estado>, axum::extract::ConnectInfo(ip): axum::extract::ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Path((equipo, proyecto)): Path<(i64, String)>, Json(p): Json<Actualizar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let f = fila(&e, equipo, &proyecto)?;
    let _turno = crate::codigo_versiones::Turno::tomar(&format!("{equipo}/{proyecto}")).ok_or_else(|| error(StatusCode::CONFLICT, "Esta app ya se está actualizando"))?;
    if f.tienda > 0 { actualizar_tienda(&e, ip.ip(), &yo, f, p).await } else { actualizar_codigo(&e, ip.ip(), &yo, f, p).await }
}

async fn actualizar_tienda(e: &Estado, ip: std::net::IpAddr, yo: &crate::datos::Usuario, f: Fila, p: Actualizar) -> R<Json<Value>> {
    let t = crate::tienda::leer_compose_app(e, f.tienda, &f.app)?;
    if crate::tienda::huella(&t) == f.huella {
        return Err(error(StatusCode::CONFLICT, "Ya está al día con la tienda"));
    }
    let c = crate::tienda::leer_compose(&t).map_err(|m| error(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    if !c["x-crewdeck"]["fuente"].is_null() {
        return Err(error(StatusCode::CONFLICT, "La versión nueva de la tienda se construye desde su código: instálala de nuevo con «Construir desde el código»"));
    }
    let equipo = crate::tienda_equipos::equipo_ssh(e, f.equipo)?;
    let usuario = crate::tienda_equipos::usuario_de(e, f.equipo);
    let d = crate::tienda_equipos::preguntar(e, f.equipo, &[]).await?;
    crate::tienda_equipos::docker_listo(&d, &usuario)?;
    let resumen = crate::tienda::resumen_app(&f.app, &c, false);
    if resumen["arquitecturas"].as_array().is_some_and(|l| !l.is_empty() && !l.iter().any(|x| x.as_str() == Some(&d.arquitectura))) {
        return Err(error(StatusCode::CONFLICT, &format!("La versión nueva no funciona en {equipo} ({})", d.arquitectura)));
    }
    let actual = leer(&f.compose);
    let inst = crate::tienda::Instalar { base_datos: f.base_datos.clone(), puertos: crate::tienda::puertos_instalados(&actual), acepto_riesgos: true, mi_contrasena: String::new(), codigo: String::new(), codigo_portero: String::new(), equipo: f.equipo };
    let provisional = crate::tienda_equipos::lugar(&d, &f.proyecto);
    let (previo, _) = crate::tienda::adaptar_en(&c, &f.proyecto, f.tienda, &f.app, &inst, d.ids, &d.zona, &|_| true);
    let d = crate::tienda_equipos::preguntar(e, f.equipo, &crate::tienda::rutas_pedidas(&previo, &provisional)).await?;
    let l = crate::tienda_equipos::lugar(&d, &f.proyecto);
    if l.proyecto.to_string_lossy() != f.carpeta {
        return Err(error(StatusCode::CONFLICT, &format!("La carpeta personal del usuario cambió en {equipo}: reinstala la app")));
    }
    let (mut compose, avisos) = crate::tienda::adaptar_en(&c, &f.proyecto, f.tienda, &f.app, &inst, d.ids, &d.zona, &|o| l.existe(o));
    crate::tienda::rechazar_bloqueos(&compose, &l)?;
    let r = crate::tienda::riesgos(&c, &l);
    if !r.is_empty() && !p.acepto_riesgos {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "La versión nueva pide permisos delicados: revísalos y acéptalos para actualizar".into(), Some(json!({ "riesgos": r }))));
    }
    // Los puertos que ya usaba son suyos; uno nuevo tiene que estar libre allí.
    let antes: Vec<u16> = crate::tienda::puertos_instalados(&actual).into_values().collect();
    if let Some(n) = crate::tienda::puertos_instalados(&compose).into_values().find(|n| !antes.contains(n) && d.puertos.contains(n)) {
        return Err(error(StatusCode::CONFLICT, &format!("La versión nueva usa el puerto {n}, que ya está en uso en {equipo}")));
    }
    crate::tienda::conservar_digests(&mut compose, &f.imagenes);
    let imagenes = crate::tienda_equipos::fijar_imagenes(e, f.equipo, &mut compose).await?;
    let cambios = crate::tienda::imagenes_que_cambian(&f.imagenes, &imagenes);
    let confirmadas = p.imagenes.as_ref().is_some_and(|v| cambios.iter().all(|x| x["ahora"].as_str().is_some_and(|a| v.get(x["servicio"].as_str().unwrap_or("")).map(String::as_str) == Some(a))));
    if !cambios.is_empty() && !confirmadas {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Mira las imágenes que van a cambiar y confirma para actualizar".into(), Some(json!({ "imagenes_nuevas": cambios, "imagenes": imagenes }))));
    }
    let mut especiales = crate::tienda::delicados(&crate::tienda::riesgos(&compose, &l));
    especiales.push(format!("Actualiza «{}» en {equipo} (allí no hay portero que lo revise)", f.proyecto));
    crate::tienda::reautenticar(e, ip, yo, &f.proyecto, &especiales, &p.mi_contrasena, &p.codigo, "", "actualizar app de la tienda en otro equipo").await?;
    let texto = serde_json::to_string_pretty(&compose).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo preparar la app"))?;
    let huella = crate::tienda::huella(&t);
    let extra = json!({ "tienda": f.tienda, "app": f.app, "url_tienda": crate::tienda::tienda(e, f.tienda)?["url"], "base_datos": f.base_datos, "instalada": f.instalada, "actualizada": crate::datos::ahora(), "huella": huella, "imagenes": imagenes, "por": yo.usuario }).to_string();
    let viejo_extra = extra_actual(e, &f);
    crate::bitacora::anotar(e, "sistema", &format!("{} actualiza «{}» (tienda) en {equipo}", yo.usuario, f.proyecto), json!({ "ruta": "tienda" }));
    let salida = aplicar(e, &f, &equipo, &texto, &extra, (&f.compose, &viejo_extra), false, false).await?;
    // Lo de antes se calcula fuera: `anterior_de` también usa la base de datos (dos a la vez se bloquean).
    let anterior = anterior_de(e, &f);
    let _ = e.0.datos.c().execute(
        "UPDATE apps_equipos SET compose=?1, imagenes=?2, huella=?3, anterior=?4, nueva=NULL WHERE equipo=?5 AND proyecto=?6",
        params![texto, imagenes.to_string(), huella, anterior, f.equipo, f.proyecto],
    );
    Ok(Json(json!({ "proyecto": f.proyecto, "equipo": f.equipo, "equipo_nombre": equipo, "avisos": avisos, "salida": salida, "imagenes_cambiadas": cambios })))
}

async fn actualizar_codigo(e: &Estado, ip: std::net::IpAddr, yo: &crate::datos::Usuario, f: Fila, p: Actualizar) -> R<Json<Value>> {
    let clave = format!("{}/{}", f.equipo, f.proyecto);
    let (fuente, referencia, commit, dir, licencia, avisos) = crate::codigo::con(|m| {
        m.get(&p.analisis)
            .filter(|a| a.hasta > Instant::now() && a.por == yo.id && a.actualiza.as_deref() == Some(clave.as_str()))
            .map(|a| (a.fuente.clone(), a.referencia.clone(), a.commit.clone(), a.dir.clone(), a.licencia.clone(), a.avisos.clone()))
    })
    .ok_or_else(|| error(StatusCode::GONE, "Esa revisión caducó o no es de esta app: vuelve a mirar qué cambió"))?;
    if avisos.iter().any(|a| a["nivel"] == "bloqueo") {
        return Err(error(StatusCode::CONFLICT, "La versión nueva no es compatible: revisa el análisis"));
    }
    if avisos.iter().any(|a| a["tema"] == "licencia" && a["nivel"] == "alto") && !p.acepto_licencia {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Marca que entiendes lo que dice la licencia para seguir".into(), Some(json!({ "falta": "licencia" }))));
    }
    if avisos.iter().any(|a| a["nivel"] == "alto" && a["tema"] != "licencia") && !p.acepto_alto {
        return Err(crate::api::Error(StatusCode::PRECONDITION_REQUIRED, "Hay avisos de riesgo alto: léelos y acéptalos para seguir".into(), Some(json!({ "falta": "alto" }))));
    }
    let equipo = crate::tienda_equipos::equipo_ssh(e, f.equipo)?;
    let usuario = crate::tienda_equipos::usuario_de(e, f.equipo);
    let d = crate::tienda_equipos::preguntar(e, f.equipo, &[]).await?;
    crate::tienda_equipos::docker_listo(&d, &usuario)?;
    if !d.rsync {
        return Err(error(StatusCode::CONFLICT, &format!("Falta rsync en {equipo} para pasarle el código (sudo apt install rsync)")));
    }
    let mut c = leer(&f.compose);
    let construidas = crate::codigo_versiones::compose_nuevo(&mut c, &fuente, &referencia, &commit, licencia.as_deref()).map_err(|m| error(StatusCode::CONFLICT, &format!("El compose instalado no se puede actualizar: {m}")))?;
    let provisional = crate::tienda_equipos::lugar(&d, &f.proyecto);
    let d = crate::tienda_equipos::preguntar(e, f.equipo, &crate::tienda::rutas_pedidas(&c, &provisional)).await?;
    let l = crate::tienda_equipos::lugar(&d, &f.proyecto);
    if l.proyecto.to_string_lossy() != f.carpeta {
        return Err(error(StatusCode::CONFLICT, &format!("La carpeta personal del usuario cambió en {equipo}: reinstala la app")));
    }
    crate::tienda::rechazar_bloqueos(&c, &l)?;
    let r = crate::tienda::riesgos(&c, &l);
    let corto = &commit[..commit.len().min(12)];
    let mut especiales = vec![format!("Construye y ejecuta el código de {} @ {corto} en {equipo} (allí no hay portero que lo revise)", fuente.web())];
    especiales.extend(crate::tienda::delicados(&r).into_iter().filter(|x| !x.starts_with("Construye")));
    crate::tienda::reautenticar(e, ip, yo, &f.proyecto, &especiales, &p.mi_contrasena, &p.codigo, "", "actualizar app desde su código en otro equipo").await?;
    // Ya con la contraseña: la revisión se gasta aquí (una sola vez).
    if crate::codigo::con(|m| m.remove(&p.analisis)).is_none() {
        return Err(error(StatusCode::GONE, "Esa revisión ya se usó o caducó: vuelve a mirar qué cambió"));
    }
    let fijadas = crate::tienda_equipos::fijar_imagenes(e, f.equipo, &mut c).await?;
    let texto = serde_json::to_string_pretty(&c).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo preparar la app"))?;
    let datos_codigo = json!({ "repo": fuente.web(), "referencia": referencia, "commit": commit, "licencia": licencia });
    let extra = json!({ "codigo": datos_codigo, "base_datos": f.base_datos, "instalada": f.instalada, "actualizada": crate::datos::ahora(), "imagenes": fijadas, "por": yo.usuario }).to_string();
    let viejo_extra = extra_actual(e, &f);
    let q = cs(&f.carpeta);
    let (c1, s1) = crate::equipos::ejecutar(e, f.equipo, &format!("cd {q} && rm -rf codigo-anterior && if [ -d codigo ]; then mv codigo codigo-anterior; fi"), 120).await;
    if c1 != 0 {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo guardar el código anterior en {equipo}: {}", s1.trim())));
    }
    let copia = crate::tienda_equipos::copiar_codigo(e, f.equipo, &dir, &f.carpeta, &equipo).await;
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(x) = copia {
        let _ = crate::equipos::ejecutar(e, f.equipo, &format!("cd {q} && if [ -d codigo-anterior ]; then rm -rf codigo && mv codigo-anterior codigo; fi"), 120).await;
        return Err(x);
    }
    crate::bitacora::anotar(e, "docker", &format!("{} actualiza «{}» en {equipo} a {} @ {corto}", yo.usuario, f.proyecto, fuente.web()), json!({ "proyecto": f.proyecto, "equipo": f.equipo, "commit": commit, "antes": f.huella }));
    let salida = aplicar(e, &f, &equipo, &texto, &extra, (&f.compose, &viejo_extra), true, true).await?;
    let imagenes = json!({ "construidas": construidas, "fijadas": fijadas, "informe": avisos });
    let anterior = anterior_de(e, &f);
    let _ = e.0.datos.c().execute(
        "UPDATE apps_equipos SET compose=?1, imagenes=?2, huella=?3, anterior=?4, nueva=NULL, fuente=?5 WHERE equipo=?6 AND proyecto=?7",
        params![texto, imagenes.to_string(), commit, anterior, fuente.a_json().to_string(), f.equipo, f.proyecto],
    );
    Ok(Json(json!({ "ok": true, "proyecto": f.proyecto, "equipo": f.equipo, "equipo_nombre": equipo, "referencia": referencia, "commit": commit, "salida": salida })))
}

/// `POST /api/tienda/equipos/{equipo}/apps/{proyecto}/volver`: vuelve a lo que había antes de la última actualización
/// (lo que Crewdeck guardó: compose, imágenes por digest y, en las de código, la carpeta `codigo-anterior`).
pub async fn volver(State(e): State<Estado>, h: HeaderMap, Path((equipo, proyecto)): Path<(i64, String)>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let f = fila(&e, equipo, &proyecto)?;
    let _turno = crate::codigo_versiones::Turno::tomar(&format!("{equipo}/{proyecto}")).ok_or_else(|| error(StatusCode::CONFLICT, "Esta app se está actualizando"))?;
    let a = f.anterior.clone().ok_or_else(|| error(StatusCode::NOT_FOUND, "No hay una actualización anterior a la que volver"))?;
    let (Some(compose), Some(extra)) = (a["compose"].as_str(), a["extra"].as_str()) else { return Err(error(StatusCode::CONFLICT, "Lo guardado de la versión anterior no es válido")) };
    let nombre_eq = crate::tienda_equipos::equipo_ssh(&e, equipo)?;
    let q = cs(&f.carpeta);
    if f.tienda == 0 {
        let (c, s) = crate::equipos::ejecutar(&e, equipo, &format!("cd {q} && if [ -d codigo-anterior ]; then rm -rf codigo && mv codigo-anterior codigo; fi"), 120).await;
        if c != 0 {
            return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo recuperar el código anterior en {nombre_eq}: {}", s.trim())));
        }
    }
    crate::tienda_equipos::escribir(&e, equipo, &f.carpeta, compose, extra, &nombre_eq).await?;
    // Sin --build: la imagen de antes sigue allí (y si no, compose la construye con el código de antes).
    let (c, salida) = crate::equipos::ejecutar(&e, equipo, &format!("cd {q} && docker compose -p {} up -d --remove-orphans 2>&1", cs(&proyecto)), 30 * 60).await;
    let salida: String = salida.lines().rev().take(60).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    if c != 0 {
        return Err(crate::api::Error(StatusCode::BAD_GATEWAY, format!("La versión anterior no arrancó en {nombre_eq}"), Some(json!({ "salida": salida }))));
    }
    let _ = e.0.datos.c().execute(
        "UPDATE apps_equipos SET compose=?1, imagenes=?2, huella=?3, anterior=NULL, nueva=NULL WHERE equipo=?4 AND proyecto=?5",
        params![compose, a["imagenes"].to_string(), a["huella"].as_str().unwrap_or(""), equipo, proyecto],
    );
    crate::bitacora::anotar(&e, "sistema", &format!("{} volvió «{proyecto}» a la versión anterior en {nombre_eq}", yo.usuario), json!({ "ruta": "tienda" }));
    Ok(Json(json!({ "ok": true, "proyecto": proyecto, "equipo": equipo, "salida": salida })))
}

/// Para el vigía de versiones (cada 12 h): las apps desde código de otros equipos con su origen y versión.
pub(crate) fn de_codigo(e: &Estado) -> Vec<(i64, String, Value, String)> {
    filas(e, "WHERE tienda=0 AND fuente IS NOT NULL", &[]).into_iter().filter_map(|f| Some((f.equipo, f.proyecto, f.fuente?, f.huella))).collect()
}
