//! Apps de una tienda que se construyen desde su código (DISENO §5.34, fase 3). En el compose de la tienda:
//!
//! ```yaml
//! x-crewdeck:
//!   fuente:
//!     repo: https://github.com/dueño/repo      # GitHub o un Forgejo (las mismas reglas que «Desde su código»)
//!     commit: <40 caracteres hexadecimales>     # fijo: nunca una rama
//!     version: v1.2.3                           # opcional: la etiqueta de ese commit (para avisar de versiones)
//!     carpeta: apps/web                         # opcional: dónde está la app dentro del repo
//! services:
//!   web:
//!     build: { context: ".", dockerfile: Dockerfile }   # relativo a la carpeta de la app en el repo
//! ```
//!
//! En una tienda firmada el compose va en el índice firmado (§5.18), así que el commit también: nadie puede cambiar
//! el código que se construye sin romper la firma. Crewdeck baja ese commit (git comprueba que el contenido es el de
//! ese commit), lo analiza como cualquier repo y sigue el mismo camino que «Desde su código»: el análisis, el compose
//! editable, la contraseña, construir aquí o en otro equipo, y después versiones con «qué cambió» y volver atrás.

use crate::api::{admin, error, Estado, R};
use crate::codigo::{Analisis, Fuente};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};
use std::time::Instant;

/// Lo que dice `x-crewdeck.fuente` del compose, comprobado: la fuente (como un enlace pegado), el commit y la
/// etiqueta. `None` si la app no se construye desde código.
pub(crate) fn fuente_de(c: &Value) -> Option<Result<(Fuente, String, Option<String>), String>> {
    let x = &c["x-crewdeck"]["fuente"];
    if x.is_null() {
        return None;
    }
    Some((|| {
        let repo = x["repo"].as_str().ok_or("x-crewdeck.fuente: falta «repo»")?;
        let commit = x["commit"].as_str().unwrap_or("").to_ascii_lowercase();
        if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("x-crewdeck.fuente: «commit» tiene que ser el commit completo (40 caracteres), nunca una rama".to_string());
        }
        let version = match x["version"].as_str() {
            Some(v) if crate::codigo::referencia_valida(v) => Some(v.to_string()),
            Some(_) => return Err("x-crewdeck.fuente: «version» no es válida".into()),
            None => None,
        };
        let f = crate::codigo::leer_enlace(repo, "")?;
        if !f.carpeta.is_empty() {
            return Err("x-crewdeck.fuente: la carpeta va en «carpeta», no en el enlace".into());
        }
        let carpeta = x["carpeta"].as_str().unwrap_or("").trim_matches('/');
        let mut j = f.a_json();
        j["carpeta"] = json!(carpeta);
        // De vuelta por el mismo camino que un enlace pegado: carpeta incluida, nada se usa sin validar.
        let f = Fuente::de_json(&j).ok_or("x-crewdeck.fuente: la carpeta no es válida")?;
        Ok((f, commit, version))
    })())
}

/// Resumen para la ficha: de dónde sale el código.
pub(crate) fn resumen(c: &Value) -> Value {
    match fuente_de(c) {
        None => Value::Null,
        Some(Ok((f, commit, version))) => json!({ "repo": f.web(), "commit": commit, "version": version, "carpeta": f.carpeta }),
        Some(Err(m)) => json!({ "error": m }),
    }
}

/// El compose de la tienda listo para el análisis: sin `x-crewdeck.fuente` y con cada `build:` dentro de `./codigo`.
fn compose_para_codigo(c: &Value, f: &Fuente, nombre: &str) -> Result<Value, String> {
    let mut c = c.clone();
    if let Some(x) = c.get_mut("x-crewdeck").and_then(|x| x.as_object_mut()) {
        x.remove("fuente");
    }
    let mut alguno = false;
    for (n, s) in c["services"].as_object_mut().into_iter().flatten() {
        let ctx = match &s["build"] {
            Value::Null => continue,
            Value::String(x) => x.clone(),
            b => b["context"].as_str().unwrap_or(".").to_string(),
        };
        let rel = crate::codigo::dentro(&f.carpeta, &ctx).ok_or_else(|| format!("{n}: el contexto de construcción tiene que estar dentro del repositorio ({ctx})"))?;
        if s["build"].is_string() {
            s["build"] = json!({ "context": crate::codigo::en_codigo(&rel) });
        } else {
            s["build"]["context"] = json!(crate::codigo::en_codigo(&rel));
        }
        alguno = true;
    }
    if !alguno {
        return Err("La app dice que se construye desde su código, pero ningún servicio tiene «build»".into());
    }
    if c["name"].is_null() {
        c["name"] = json!(nombre);
    }
    Ok(c)
}

/// `POST /api/tienda/apps/{tienda}/{app}/codigo`: baja el commit que fija la tienda y lo analiza. Devuelve lo mismo que
/// `POST /api/tienda/codigo/analizar`; se instala con `POST /api/tienda/codigo/instalar` (aquí o en otro equipo).
pub async fn analizar(State(e): State<Estado>, h: HeaderMap, Path((tid, app)): Path<(i64, String)>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let t = crate::tienda::leer_compose_app(&e, tid, &app)?;
    let c = crate::tienda::leer_compose(&t).map_err(|m| error(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    let (f, commit, version) = fuente_de(&c).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Esta app no se construye desde su código"))?.map_err(|m| error(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    let nombre = crate::tienda::nombre_proyecto(&c, &app);
    let propio = compose_para_codigo(&c, &f, &nombre).map_err(|m| error(StatusCode::UNPROCESSABLE_ENTITY, &m))?;
    crate::codigo::limpiar(&e);
    if crate::codigo::con(|m| m.values().filter(|a| a.por == yo.id).count()) >= 3 {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Ya tienes tres análisis sin instalar: espera a que caduquen (una hora) o instala alguno"));
    }
    let id = crate::codigo::id_nuevo();
    let dir = crate::codigo::dir_codigo(&e).join(&id);
    std::fs::create_dir_all(&dir).map_err(|x| error(StatusCode::INTERNAL_SERVER_ERROR, &x.to_string()))?;
    crate::codigo::en_curso(|v| v.push(dir.clone()));
    if let Err(m) = crate::codigo::bajar(&f, &commit, &dir).await {
        crate::codigo::en_curso(|v| v.retain(|x| x != &dir));
        let _ = std::fs::remove_dir_all(&dir);
        return Err(error(StatusCode::BAD_GATEWAY, &m));
    }
    let mut inf = crate::codigo::analizar_con(&dir, &f, &commit, &nombre, Some(propio));
    let firmada = crate::tienda::tienda(&e, tid)?["firma"] == "firmada";
    let mut extra = vec![if firmada {
        crate::codigo::aviso("info", "tienda", "El commit lo fija la tienda en su índice firmado: es exactamente el código que publicó".into(), None, None)
    } else {
        crate::codigo::aviso("medio", "tienda", "Esta tienda no está firmada: el commit lo dice ella, sin firma que lo respalde. Revisa el análisis como si pegaras el enlace tú".into(), None, None)
    }];
    let d = crate::codigo::datos_repo(&f).await;
    if d["archived"] == true {
        extra.push(crate::codigo::aviso("medio", "repo", "El repositorio está archivado: ya no recibe cambios".into(), None, None));
    }
    if let Some(a) = inf["avisos"].as_array_mut() {
        a.extend(extra);
    }
    let avisos = inf["avisos"].as_array().cloned().unwrap_or_default();
    let licencia = inf["licencia"].as_str().map(String::from);
    let referencia = version.unwrap_or_else(|| commit[..12].to_string());
    crate::codigo::en_curso(|v| v.retain(|x| x != &dir));
    crate::codigo::con(|m| {
        m.insert(id.clone(), Analisis { fuente: f.clone(), referencia: referencia.clone(), commit: commit.clone(), dir: dir.clone(), licencia, avisos, nombre: nombre.clone(), hasta: Instant::now() + crate::codigo::CADUCA, por: yo.id, actualiza: None })
    });
    crate::bitacora::anotar(&e, "docker", &format!("{} analizó «{app}» de la tienda ({} @ {})", yo.usuario, f.web(), &commit[..12]), json!({ "tienda": tid, "app": app, "commit": commit }));
    inf["analisis"] = json!(id);
    inf["repo"] = json!(f.web());
    inf["referencia"] = json!(referencia);
    inf["commit"] = json!(commit);
    inf["proyecto"] = json!(nombre);
    inf["tienda"] = json!(tid);
    inf["app"] = json!(app);
    inf["firmada"] = json!(firmada);
    inf["bases"] = json!(crate::tienda::base_sugerida());
    inf["arquitectura"] = json!(std::env::consts::ARCH);
    Ok(Json(inf))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn c(fuente: Value, build: Value) -> Value {
        json!({ "x-crewdeck": { "fuente": fuente }, "services": { "web": { "build": build, "ports": ["8080:80"] } } })
    }

    #[test]
    fn fuente_valida() {
        let x = c(json!({ "repo": "https://github.com/dueno/app", "commit": "A".repeat(40), "version": "v1.2.0", "carpeta": "apps/web/" }), json!("."));
        let (f, commit, v) = fuente_de(&x).unwrap().unwrap();
        assert_eq!((f.web().as_str(), f.carpeta.as_str(), commit.as_str(), v.as_deref()), ("https://github.com/dueno/app", "apps/web", "a".repeat(40).as_str(), Some("v1.2.0")));
        assert!(fuente_de(&json!({ "services": {} })).is_none());
    }

    #[test]
    fn fuente_mala() {
        for f in [
            json!({ "repo": "https://github.com/dueno/app", "commit": "main" }),
            json!({ "repo": "https://github.com/dueno/app", "commit": "a".repeat(39) }),
            json!({ "repo": "http://127.0.0.1/dueno/app", "commit": "a".repeat(40) }),
            json!({ "repo": "https://github.com/dueno/app", "commit": "a".repeat(40), "carpeta": "../../etc" }),
            json!({ "repo": "https://github.com/dueno/app", "commit": "a".repeat(40), "version": "v1;rm" }),
            json!({ "repo": "https://github.com/dueno/app/tree/main/x", "commit": "a".repeat(40) }),
            json!({ "commit": "a".repeat(40) }),
        ] {
            assert!(fuente_de(&c(f.clone(), json!("."))).unwrap().is_err(), "{f}");
        }
    }

    #[test]
    fn builds_en_codigo() {
        let x = c(json!({ "repo": "https://github.com/dueno/app", "commit": "a".repeat(40), "carpeta": "apps/web" }), json!({ "context": ".", "dockerfile": "Dockerfile" }));
        let (f, _, _) = fuente_de(&x).unwrap().unwrap();
        let p = compose_para_codigo(&x, &f, "web").unwrap();
        assert_eq!(p["services"]["web"]["build"]["context"], "./codigo/apps/web");
        assert!(p["x-crewdeck"]["fuente"].is_null());
        assert_eq!(p["name"], "web");
        let fuera = c(json!({ "repo": "https://github.com/dueno/app", "commit": "a".repeat(40) }), json!("../../.."));
        let (f, _, _) = fuente_de(&fuera).unwrap().unwrap();
        assert!(compose_para_codigo(&fuera, &f, "web").is_err());
        let sin = json!({ "x-crewdeck": { "fuente": {} }, "services": { "web": { "image": "nginx" } } });
        assert!(compose_para_codigo(&sin, &f, "web").is_err());
    }
}
