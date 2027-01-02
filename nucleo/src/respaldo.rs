//! Respaldo y traslado de Crewdeck (hito 8).
//!
//! Un paquete es un `.tar.gz` con `crewdeck.json` (las tablas, conservando los ids), `memoria.bundle`,
//! `compose/` y, si se piden, los chats y sus adjuntos.
//! - **Manual** (decisión del proyecto): siempre cifrado con una contraseña, y lleva también los secretos
//!   (contraseñas y segundo factor de los usuarios, tokens de repos y cuentas de los agentes).
//! - **A git** (Forgejo/GitHub): nunca lleva secretos.
//!
//! Cifrado: Argon2id (64 MiB, 3 pasadas) → clave de 32 bytes; XChaCha20-Poly1305 en bloques de 1 MiB (STREAM, BE32).
//! Formato: `CREWDECK-PAQUETE-1\n` + sal (16) + prefijo de nonce (19) + bloques (1 MiB + 16 cada uno; el último marcado).

use crate::api::{admin, error, Estado, R};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305};
use rand::RngCore;
use rusqlite::types::ValueRef;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::io::{Read, Write};
use std::path::{Path as Ruta, PathBuf};
use std::sync::Mutex;
use axum::extract::ConnectInfo;
use std::net::SocketAddr;
use rusqlite::params_from_iter;

pub const FORMATO: u32 = 1;
const MAGIA: &[u8] = b"CREWDECK-PAQUETE-1\n";
const BLOQUE: usize = 1 << 20;
const ETIQUETA: usize = 16;
pub(crate) const MIN_CONTRASENA: usize = 10;

/// Tablas en orden (las referencias van después de lo referido). Las sesiones nunca se exportan.
pub const TABLAS: &[&str] = &["ajustes", "usuarios", "agentes", "turnos", "carpetas", "carpeta_agente", "repos", "repo_agente", "salas", "sala_agente", "sala_usuario", "mensajes", "adjuntos", "equipos", "equipo_permisos", "ssh_historial", "smb_compartidas", "tiendas", "avisos_reglas", "avisos", "energia_historial", "notas", "bitacora", "respaldos_recetas", "respaldos_historial", "accesos", "preferencias_usuario", "vm_permisos", "vm_marcas", "vm_agentes", "docker_agentes", "app_accesos", "apps_codigo", "apps_equipos", "despliegue_recetas", "despliegues", "tareas", "tareas_historial", "computadoras_historial", "pines", "nubes", "copias", "energia_horarios", "nfs_exportaciones", "complementos", "dispositivos", "fotos_subidas", "sincronizadas", "ia_servidores", "agentes_ia", "bia_carpetas", "dlna", "dlna_carpetas", "etiquetas_def", "etiquetas_archivos"];
/// Lo que se queda fuera a propósito. Una tabla nueva va aquí o en `TABLAS`: una prueba lo comprueba.
/// Sesiones y aprobaciones pendientes no valen en otro equipo; medidas y SMART son del equipo viejo;
/// VPN, sedes y Telegram dependen de claves que no van en el paquete (se vinculan otra vez).
#[cfg(test)]
const NO_SE_GUARDAN: &[&str] = &["sesiones", "computadoras", "monitor_sesiones", "aprobaciones", "metricas", "smart_dias", "vpn_dispositivos", "sedes", "telegram_chats", "telegram_ids", "bia_docs", "bia_trozos", "seguridad_eventos", "push_suscripciones"];
const TABLAS_CHAT: &[&str] = &["mensajes", "adjuntos"];

// ---------- cifrado ----------

fn clave(contrasena: &str, sal: &[u8]) -> Result<[u8; 32], String> {
    let p = argon2::Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut k = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p).hash_password_into(contrasena.as_bytes(), sal, &mut k).map_err(|e| e.to_string())?;
    Ok(k)
}

/// Lee hasta llenar `buf` o llegar al final. Devuelve cuántos bytes leyó.
fn llenar(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            x => n += x,
        }
    }
    Ok(n)
}

/// Cifra lo que se le escribe, por bloques de 1 MB (XChaCha20-Poly1305 en flujo): así un paquete con secretos se
/// genera sin dejar nada descifrado en el disco (segunda auditoría). `terminar` cierra el último bloque.
pub(crate) struct Cifrador<W: Write> {
    enc: Option<EncryptorBE32<XChaCha20Poly1305>>,
    buf: Vec<u8>,
    w: W,
}

impl<W: Write> Cifrador<W> {
    pub(crate) fn nuevo(mut w: W, contrasena: &str) -> Result<Self, String> {
        let mut sal = [0u8; 16];
        let mut prefijo = [0u8; 19];
        rand::thread_rng().fill_bytes(&mut sal);
        rand::thread_rng().fill_bytes(&mut prefijo);
        let mut k = clave(contrasena, &sal)?;
        let enc = EncryptorBE32::from_aead(XChaCha20Poly1305::new(&k.into()), (&prefijo).into());
        crate::recuperacion::borrar(&mut k);
        w.write_all(MAGIA).and_then(|_| w.write_all(&sal)).and_then(|_| w.write_all(&prefijo)).map_err(|e| e.to_string())?;
        Ok(Cifrador { enc: Some(enc), buf: Vec::with_capacity(BLOQUE), w })
    }

    pub(crate) fn terminar(mut self) -> Result<W, String> {
        let enc = self.enc.take().ok_or("Ya terminado")?;
        let c = enc.encrypt_last(&self.buf[..]).map_err(|_| "No se pudo cifrar")?;
        crate::recuperacion::borrar(&mut self.buf);
        self.w.write_all(&c).and_then(|_| self.w.flush()).map_err(|e| e.to_string())?;
        Ok(self.w)
    }
}

impl<W: Write> Write for Cifrador<W> {
    fn write(&mut self, mut d: &[u8]) -> std::io::Result<usize> {
        let n = d.len();
        while !d.is_empty() {
            if self.buf.len() == BLOQUE {
                // Hay más datos: este bloque no es el último.
                let enc = self.enc.as_mut().ok_or_else(|| std::io::Error::other("terminado"))?;
                let c = enc.encrypt_next(&self.buf[..]).map_err(|_| std::io::Error::other("No se pudo cifrar"))?;
                crate::recuperacion::borrar(&mut self.buf);
                self.buf.clear();
                self.w.write_all(&c)?;
            }
            let k = (BLOQUE - self.buf.len()).min(d.len());
            self.buf.extend_from_slice(&d[..k]);
            d = &d[k..];
        }
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Descifra al leer (el formato de `Cifrador`). Con una contraseña equivocada falla en el primer bloque.
pub(crate) struct Descifrador<R: Read> {
    dec: Option<DecryptorBE32<XChaCha20Poly1305>>,
    r: R,
    sig: Vec<u8>,
    listo: Vec<u8>,
    pos: usize,
}

const MALO: &str = "La contraseña no es correcta o el archivo está dañado";

impl<R: Read> Descifrador<R> {
    pub(crate) fn nuevo(mut r: R, contrasena: &str) -> Result<Self, String> {
        let mut cab = vec![0u8; MAGIA.len() + 16 + 19];
        r.read_exact(&mut cab).map_err(|_| "No es un respaldo de Crewdeck")?;
        if &cab[..MAGIA.len()] != MAGIA {
            return Err("No es un respaldo cifrado de Crewdeck".into());
        }
        let (sal, prefijo) = cab[MAGIA.len()..].split_at(16);
        let mut k = clave(contrasena, sal)?;
        let dec = DecryptorBE32::from_aead(XChaCha20Poly1305::new(&k.into()), prefijo.into());
        crate::recuperacion::borrar(&mut k);
        let mut sig = vec![0u8; BLOQUE + ETIQUETA];
        let n = llenar(&mut r, &mut sig).map_err(|e| e.to_string())?;
        sig.truncate(n);
        let mut d = Descifrador { dec: Some(dec), r, sig, listo: vec![], pos: 0 };
        // El primer bloque ya aquí: una contraseña mala se sabe antes de escribir nada.
        d.siguiente().map_err(|_| MALO.to_string())?;
        Ok(d)
    }

    fn siguiente(&mut self) -> std::io::Result<()> {
        let Some(dec) = self.dec.as_mut() else {
            self.listo.clear();
            self.pos = 0;
            return Ok(());
        };
        let t = BLOQUE + ETIQUETA;
        let actual = std::mem::take(&mut self.sig);
        let mut otro = vec![0u8; t];
        let m = if actual.len() == t { llenar(&mut self.r, &mut otro)? } else { 0 };
        otro.truncate(m);
        crate::recuperacion::borrar(&mut self.listo);
        if m == 0 {
            let dec = self.dec.take().ok_or_else(|| std::io::Error::other(MALO))?;
            self.listo = dec.decrypt_last(&actual[..]).map_err(|_| std::io::Error::other(MALO))?;
        } else {
            self.listo = dec.decrypt_next(&actual[..]).map_err(|_| std::io::Error::other(MALO))?;
        }
        self.sig = otro;
        self.pos = 0;
        Ok(())
    }
}

impl<R: Read> Read for Descifrador<R> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.listo.len() {
            if self.dec.is_none() {
                return Ok(0);
            }
            self.siguiente()?;
        }
        let k = (self.listo.len() - self.pos).min(b.len());
        b[..k].copy_from_slice(&self.listo[self.pos..self.pos + k]);
        self.pos += k;
        Ok(k)
    }
}

impl<R: Read> Drop for Descifrador<R> {
    fn drop(&mut self) {
        crate::recuperacion::borrar(&mut self.listo);
    }
}

#[allow(dead_code)]
pub fn cifrar(origen: &Ruta, destino: &Ruta, contrasena: &str) -> Result<(), String> {
    let mut r = std::io::BufReader::new(std::fs::File::open(origen).map_err(|e| e.to_string())?);
    let w = std::io::BufWriter::new(std::fs::File::create(destino).map_err(|e| e.to_string())?);
    let mut c = Cifrador::nuevo(w, contrasena)?;
    std::io::copy(&mut r, &mut c).map_err(|e| e.to_string())?;
    c.terminar()?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(destino, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())
}

#[allow(dead_code)]
pub fn es_paquete_cifrado(ruta: &Ruta) -> bool {
    let mut b = vec![0u8; MAGIA.len()];
    std::fs::File::open(ruta).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == MAGIA
}

/// Descifra a un archivo. Con una contraseña equivocada (o el archivo alterado) falla en el primer bloque.
#[allow(dead_code)]
pub fn descifrar(origen: &Ruta, destino: &Ruta, contrasena: &str) -> Result<(), String> {
    let r = std::io::BufReader::new(std::fs::File::open(origen).map_err(|e| e.to_string())?);
    let mut d = Descifrador::nuevo(r, contrasena)?;
    let mut w = std::io::BufWriter::new(std::fs::File::create(destino).map_err(|e| e.to_string())?);
    std::io::copy(&mut d, &mut w).map_err(|e| if e.to_string().contains("contraseña") { MALO.to_string() } else { e.to_string() })?;
    w.flush().map_err(|e| e.to_string())
}

// ---------- contenido ----------

fn tabla_json(c: &rusqlite::Connection, tabla: &str) -> Result<Vec<Value>, String> {
    let mut q = c.prepare(&format!("SELECT * FROM {tabla}")).map_err(|e| e.to_string())?;
    let columnas: Vec<String> = q.column_names().iter().map(|s| s.to_string()).collect();
    let filas = q
        .query_map([], |r| {
            let mut o = Map::new();
            for (i, col) in columnas.iter().enumerate() {
                let v = match r.get_ref(i)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(x) => json!(x),
                    ValueRef::Real(x) => json!(x),
                    ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                    ValueRef::Blob(b) => json!({ "hex": hex::encode(b) }),
                };
                o.insert(col.clone(), v);
            }
            Ok(Value::Object(o))
        })
        .map_err(|e| e.to_string())?;
    Ok(filas.filter_map(Result::ok).collect())
}

/// Quita lo sensible de una fila. `con_secretos` = paquete cifrado.
fn limpiar_fila(tabla: &str, fila: &mut Value, con_secretos: bool) {
    let o = fila.as_object_mut().expect("objeto");
    if tabla == "sala_agente" {
        o.insert("sesion".into(), Value::Null); // la sesión de Claude vive en el contenedor viejo
    }
    // En la base de datos van cifrados con la llave de la bóveda de este equipo (columnas.rs): en el paquete cifrado
    // van descifrados (otro equipo tendrá otra llave) y al restaurar se vuelven a cifrar.
    let abrir = |o: &mut Map<String, Value>, k: &str| {
        if let Some(v) = o.get(k).and_then(|v| v.as_str()).map(String::from) {
            o.insert(k.into(), crate::columnas::abrir(&v).map(Value::String).unwrap_or(Value::Null));
        }
    };
    if tabla == "usuarios" {
        if con_secretos {
            abrir(o, "totp_secreto");
            abrir(o, "totp_pendiente");
        } else {
            o.insert("hash".into(), json!(""));
            o.insert("totp_secreto".into(), Value::Null);
            o.insert("totp_pendiente".into(), Value::Null);
        }
    }
    if tabla == "equipos" && con_secretos {
        abrir(o, "clave_vig");
    }
    if tabla == "ajustes" && o.get("clave").and_then(|c| c.as_str()) == Some("sede_central") {
        abrir(o, "valor");
    }
    if tabla == "ajustes" && !con_secretos && o.get("clave").and_then(|c| c.as_str()) == Some("sede_central") {
        // El secreto con el que esta sede se presenta a la central: fuera del respaldo sin secretos (auditoría 2026-12).
        // Tras restaurar desde git, la sede se vuelve a unir con una invitación nueva.
        if let Some(mut v) = o.get("valor").and_then(|v| v.as_str()).and_then(|t| serde_json::from_str::<Value>(t).ok()) {
            if v.get("secreto").is_some() {
                v["secreto"] = Value::Null;
                o.insert("valor".into(), json!(v.to_string()));
            }
        }
    }
    if tabla == "equipos" && !con_secretos {
        // Cifra los datos de Telegram que recibe el vigilante. Sin ella no puede vigilar: tras restaurar hay que volver a vincular el equipo.
        o.insert("clave_vig".into(), Value::Null);
        o.insert("vigilante".into(), json!(0));
    }
}

pub struct Opciones {
    /// Para el respaldo a git: memoria como archivos (no bundle), sin fecha en el resumen y sin repos que ya tienen remoto.
    pub para_git: bool,
    pub con_secretos: bool,
    pub chats: bool,
    pub adjuntos: bool,
}

pub(crate) fn copiar_dir(de: &Ruta, a: &Ruta) -> std::io::Result<()> {
    std::fs::create_dir_all(a)?;
    for x in std::fs::read_dir(de)? {
        let x = x?;
        let t = x.file_type()?;
        if t.is_symlink() {
            continue;
        }
        if t.is_dir() {
            copiar_dir(&x.path(), &a.join(x.file_name()))?;
        } else {
            std::fs::copy(x.path(), a.join(x.file_name()))?;
        }
    }
    Ok(())
}

/// Prepara la carpeta con el contenido del paquete (sin comprimir). Sirve para el archivo y para git.
pub async fn preparar(e: &Estado, dir: &Ruta, o: &Opciones) -> Result<Value, String> {
    let (resumen, mut json) = preparar_con(e, dir, o).await?;
    if let Some(j) = json.as_mut() {
        // Con secretos, `crewdeck.json` nunca se escribe en claro (paquete_cifrado lo mete cifrado al vuelo).
        crate::recuperacion::borrar(j);
        return Err("Un paquete con secretos solo se prepara cifrado".into());
    }
    Ok(resumen)
}

/// Igual, pero con secretos devuelve `crewdeck.json` en memoria en vez de escribirlo.
async fn preparar_con(e: &Estado, dir: &Ruta, o: &Opciones) -> Result<(Value, Option<Vec<u8>>), String> {
    let datos = &e.0.config.datos;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut tablas = Map::new();
    let mut agentes: Vec<i64> = vec![];
    {
        let c = e.0.datos.c();
        for t in TABLAS {
            if !o.chats && TABLAS_CHAT.contains(t) {
                continue;
            }
            let mut filas = tabla_json(&c, t)?;
            for f in filas.iter_mut() {
                limpiar_fila(t, f, o.con_secretos);
            }
            // «Último respaldo» cambia en cada respaldo: no se guarda.
            filas.retain(|f| !(*t == "ajustes" && f["clave"] == "respaldo_git_ultimo"));
            // El PIN de aprobaciones es un secreto: solo va en el paquete cifrado (sin él, tras restaurar se pone otro).
            if *t == "pines" && !o.con_secretos {
                filas.clear();
            }
            if *t == "agentes" {
                // La IA local (64) no tiene cuenta que guardar.
                agentes = filas.iter().filter(|f| !f["tipo"].as_str().is_some_and(crate::ia_local::es_local)).filter_map(|f| f["id"].as_i64()).collect();
            }
            tablas.insert(t.to_string(), json!(filas));
        }
    }
    let mut avisos: Vec<String> = vec![];
    let mut secretos = Map::new();
    if o.con_secretos {
        let mut cuentas = Map::new();
        for id in &agentes {
            match crate::agentes::leer_token(*id).await {
                Some(t) => {
                    cuentas.insert(id.to_string(), json!(t));
                }
                None => avisos.push(format!("El agente {id} no tiene cuenta vinculada o está apagado: no se guardó su cuenta")),
            }
        }
        secretos.insert("cuentas_agentes".into(), Value::Object(cuentas));
        let mut tokens = Map::new();
        for x in std::fs::read_dir(datos.join("secretos")).into_iter().flatten().flatten() {
            let n = x.file_name().to_string_lossy().to_string();
            if n.starts_with("repo-") {
                if let Ok(t) = std::fs::read_to_string(x.path()) {
                    tokens.insert(n, json!(t));
                }
            }
        }
        secretos.insert("repos".into(), Value::Object(tokens));
        // Las claves de las nubes (encargo 53).
        if let Ok(t) = std::fs::read_to_string(crate::nubes::conf(datos)) {
            secretos.insert("nubes".into(), json!(t));
        }
        // Fondos e imagen del equipo (encargo 55a).
        secretos.insert("personalizacion".into(), crate::personalizacion::para_respaldo(datos));
    }
    let mut compose = vec![];
    let dc = datos.join("compose");
    for x in std::fs::read_dir(&dc).into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        if n.starts_with('.') || !x.path().join("compose.yaml").is_file() {
            continue;
        }
        copiar_dir(&x.path(), &dir.join("compose").join(&n)).map_err(|e| e.to_string())?;
        let texto = std::fs::read_to_string(x.path().join("compose.yaml")).unwrap_or_default().to_lowercase();
        if ["password", "passwd", "secret", "token", "api_key", "apikey"].iter().any(|p| texto.contains(p)) {
            avisos.push(format!("El proyecto compose «{n}» parece tener claves escritas dentro: mejor pásalas a variables"));
        }
        compose.push(n);
    }
    if o.para_git {
        crate::git::guardar_memoria(datos, "Guardado antes del respaldo").await?;
        copiar_dir(&crate::git::dir_memoria(datos), &dir.join("memoria")).map_err(|e| e.to_string())?;
    } else {
        crate::git::empaquetar_memoria(datos, &dir.join("memoria.bundle")).await?;
    }
    let repos: Vec<String> = tablas
        .get("repos")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter(|r| !o.para_git || r["url"].is_null()).filter_map(|r| r["nombre"].as_str().map(String::from)).collect())
        .unwrap_or_default();
    for n in &repos {
        std::fs::create_dir_all(dir.join("repos")).map_err(|e| e.to_string())?;
        match crate::git::empaquetar_repo(datos, n, &dir.join("repos").join(format!("{n}.bundle"))).await {
            Ok(()) => {}
            Err(m) if m == "vacío" => {}
            Err(m) => avisos.push(format!("No se pudo empaquetar el repositorio «{n}»: {m}")),
        }
        let pendientes = crate::git::sin_subir(datos, n).await;
        if !pendientes.is_empty() {
            avisos.push(format!("El repositorio «{n}» tiene cambios de los agentes sin subir ({}): no van en el respaldo", pendientes.join(", ")));
        }
    }
    let mut n_adjuntos = 0;
    if o.chats && o.adjuntos {
        let da = datos.join("adjuntos");
        if da.is_dir() {
            copiar_dir(&da, &dir.join("adjuntos")).map_err(|e| e.to_string())?;
            n_adjuntos = std::fs::read_dir(dir.join("adjuntos")).map(|d| d.count()).unwrap_or(0);
        }
    }
    let creado = if o.para_git { Value::Null } else { json!(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)) };
    let resumen = json!({
        "formato": FORMATO,
        "version": crate::VERSION,
        "creado": creado,
        "con_secretos": o.con_secretos,
        "chats": o.chats,
        "adjuntos": n_adjuntos,
        "compose": compose,
        "cuentas": tablas.iter().map(|(k, v)| (k.clone(), json!(v.as_array().map(|a| a.len()).unwrap_or(0)))).collect::<Map<_, _>>(),
        "avisos": avisos,
    });
    let mut todo = json!({ "resumen": resumen, "tablas": tablas });
    if o.con_secretos {
        todo["secretos"] = Value::Object(secretos);
    }
    let bytes = serde_json::to_vec_pretty(&todo).map_err(|e| e.to_string())?;
    if o.con_secretos {
        return Ok((resumen, Some(bytes)));
    }
    std::fs::write(dir.join("crewdeck.json"), bytes).map_err(|e| e.to_string())?;
    Ok((resumen, None))
}

// ---------- API ----------

fn dir_respaldos(e: &Estado) -> PathBuf {
    let d = e.0.config.datos.join("respaldos");
    let _ = std::fs::create_dir_all(&d);
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
    d
}

/// Borra lo que lleve más de una hora (descargas no recogidas, restos de un fallo).
fn limpiar_viejos(d: &Ruta) {
    for x in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let viejo = x.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t.as_secs() > 3600);
        let p = x.path();
        // Temporales de versiones anteriores (podían llevar crewdeck.json con secretos en claro): con ceros antes de borrar.
        if x.file_name().to_string_lossy().starts_with("tmp-") && viejo {
            borrar_arbol_con_ceros(&p);
        } else if viejo {
            let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        }
    }
}

/// Sobrescribe con ceros cada archivo y borra la carpeta (en un SSD no garantiza borrar los bloques físicos; por eso
/// ya no se escribe nada descifrado).
pub(crate) fn borrar_arbol_con_ceros(p: &Ruta) {
    let Ok(m) = std::fs::symlink_metadata(p) else { return };
    if m.is_dir() {
        for x in std::fs::read_dir(p).into_iter().flatten().flatten() {
            borrar_arbol_con_ceros(&x.path());
        }
        let _ = std::fs::remove_dir(p);
    } else {
        if m.is_file() {
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(p) {
                let cero = vec![0u8; 64 * 1024];
                let mut n = m.len();
                while n > 0 {
                    let k = n.min(cero.len() as u64) as usize;
                    if f.write_all(&cero[..k]).is_err() {
                        break;
                    }
                    n -= k as u64;
                }
                let _ = f.sync_all();
            }
        }
        let _ = std::fs::remove_file(p);
    }
}

#[derive(Deserialize)]
pub struct PedidoExportar {
    contrasena: String,
    /// La contraseña de quien exporta (el paquete lleva todos los secretos) y su código TOTP si lo tiene.
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    #[serde(default = "si")]
    chats: bool,
    #[serde(default)]
    adjuntos: bool,
}
fn si() -> bool {
    true
}

fn id_descarga_valido(id: &str) -> bool {
    id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// Prepara el paquete cifrado en la carpeta de respaldos (`{id}.crewdeck`, se borra a la hora) → (id, resumen, tamaño).
/// Lo descifrado nunca se queda en disco. También lo usa el traspaso de un teléfono a una computadora.
pub(crate) async fn paquete_cifrado(e: &Estado, contrasena: &str, chats: bool, adjuntos: bool) -> Result<(String, Value, u64), String> {
    let base = dir_respaldos(e);
    limpiar_viejos(&base);
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    let id = hex::encode(b);
    let trabajo = base.join(format!("tmp-{id}"));
    let r = async {
        let (resumen, json) = preparar_con(e, &trabajo.join("paquete"), &Opciones { para_git: false, con_secretos: true, chats, adjuntos }).await?;
        let mut json = json.ok_or("Falta crewdeck.json")?;
        let destino = base.join(format!("{id}.crewdeck"));
        // tar → gzip → cifrado en un solo flujo: lo descifrado (crewdeck.json con los secretos) solo está en memoria.
        let (d, c, p) = (destino.clone(), contrasena.to_string(), trabajo.join("paquete"));
        let r = tokio::task::spawn_blocking(move || {
            let r = empaquetar_cifrado(&p, &json, &d, &c);
            crate::recuperacion::borrar(&mut json);
            r
        })
        .await
        .map_err(|e| e.to_string())?;
        if r.is_err() {
            let _ = std::fs::remove_file(&destino);
        }
        r?;
        Ok::<_, String>((resumen, std::fs::metadata(&destino).map(|m| m.len()).unwrap_or(0)))
    }
    .await;
    let _ = std::fs::remove_dir_all(&trabajo);
    let (resumen, tam) = r?;
    Ok((id, resumen, tam))
}

/// El paquete cifrado: lo de la carpeta (memoria, compose, adjuntos) más `crewdeck.json` desde la memoria.
fn empaquetar_cifrado(dir: &Ruta, json: &[u8], destino: &Ruta, contrasena: &str) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(destino).map_err(|e| e.to_string())?;
    let c = Cifrador::nuevo(std::io::BufWriter::new(f), contrasena)?;
    let gz = flate2::write::GzEncoder::new(c, flate2::Compression::default());
    let mut t = tar::Builder::new(gz);
    t.follow_symlinks(false);
    fn meter<W: Write>(t: &mut tar::Builder<W>, base: &Ruta, rel: &Ruta) -> Result<(), String> {
        for x in std::fs::read_dir(base.join(rel)).map_err(|e| e.to_string())?.flatten() {
            let ty = x.file_type().map_err(|e| e.to_string())?;
            let r = rel.join(x.file_name());
            if ty.is_dir() {
                t.append_dir(&r, x.path()).map_err(|e| e.to_string())?;
                meter(t, base, &r)?;
            } else if ty.is_file() {
                t.append_path_with_name(x.path(), &r).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    if dir.is_dir() {
        meter(&mut t, dir, Ruta::new(""))?;
    }
    let mut h = tar::Header::new_gnu();
    h.set_size(json.len() as u64);
    h.set_mode(0o600);
    h.set_mtime(crate::datos::ahora().max(0) as u64);
    h.set_cksum();
    t.append_data(&mut h, "crewdeck.json", json).map_err(|e| e.to_string())?;
    let gz = t.into_inner().map_err(|e| e.to_string())?;
    let c = gz.finish().map_err(|e| e.to_string())?;
    let mut w = c.terminar()?;
    w.flush().map_err(|e| e.to_string())
}

/// Descifra y abre un paquete en un solo flujo: los archivos van a `destino` y `crewdeck.json` (que puede llevar los
/// secretos) se queda en memoria. Nada descifrado más que eso toca el disco. Error (true, …) = contraseña mala.
fn abrir_cifrado(origen: &Ruta, destino: Option<&Ruta>, contrasena: &str) -> Result<Vec<u8>, (bool, String)> {
    let f = std::fs::File::open(origen).map_err(|e| (false, e.to_string()))?;
    let d = Descifrador::nuevo(std::io::BufReader::new(f), contrasena).map_err(|m| (true, m))?;
    let mut json = vec![];
    extraer_de(flate2::read::GzDecoder::new(d), destino, &mut json).map_err(|m| (false, m))?;
    Ok(json)
}

pub(crate) fn ruta_paquete(e: &Estado, id: &str) -> PathBuf {
    dir_respaldos(e).join(format!("{id}.crewdeck"))
}

/// Prepara el paquete cifrado y devuelve un id para descargarlo (`GET /api/respaldo/descargas/{id}`, válido 1 h).
pub async fn exportar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<std::net::SocketAddr>, h: HeaderMap, Json(p): Json<PedidoExportar>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if p.contrasena.chars().count() < MIN_CONTRASENA {
        return Err(error(StatusCode::BAD_REQUEST, &format!("La contraseña del respaldo debe tener al menos {MIN_CONTRASENA} caracteres")));
    }
    // El paquete lleva todos los secretos: con una sesión robada no basta (auditoría 2026-12).
    crate::api::exigir_reautenticacion(&e, dir.ip(), &yo, &p.mi_contrasena, &p.codigo)?;
    crate::bitacora::anotar(&e, "respaldo", &format!("{} exportó un respaldo completo (con secretos) desde {}", yo.usuario, dir.ip()), Value::Null);
    let (id, resumen, tam) = paquete_cifrado(&e, &p.contrasena, p.chats, p.adjuntos).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(json!({ "id": id, "tam": tam, "resumen": resumen })))
}

pub async fn descargar(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> Result<Response, crate::api::Error> {
    admin(&e, &h)?;
    if !id_descarga_valido(&id) {
        return Err(error(StatusCode::NOT_FOUND, "Ese respaldo no existe"));
    }
    let ruta = dir_respaldos(&e).join(format!("{id}.crewdeck"));
    let f = tokio::fs::File::open(&ruta).await.map_err(|_| error(StatusCode::NOT_FOUND, "Ese respaldo ya no está (caducan a la hora)"))?;
    let tam = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let hora: String = e.0.datos.c().query_row("SELECT strftime('%Y%m%d-%H%M','now','localtime')", [], |r| r.get(0)).unwrap_or_else(|_| "respaldo".into());
    let nombre = format!("crewdeck-{hora}.crewdeck");
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{nombre}\"")),
            (header::CONTENT_LENGTH, tam.to_string()),
        ],
        Body::from_stream(tokio_util::io::ReaderStream::new(f)),
    )
        .into_response())
}

// ---------- restaurar ----------

/// Puede restaurar: en el primer arranque con el código de la terminal, o un administrador con Crewdeck vacío.
pub(crate) fn puede_restaurar(e: &Estado, h: &HeaderMap, ip: std::net::IpAddr, codigo: Option<&str>) -> R<()> {
    if crate::api::bloqueado(e, ip) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    if !e.0.datos.hay_usuarios() {
        let esperado = std::fs::read_to_string(e.0.config.datos.join("primer-arranque")).unwrap_or_default();
        let dado: String = codigo.unwrap_or("").chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_uppercase();
        if esperado.trim().is_empty() || dado != esperado.trim() {
            crate::api::anotar_fallo(e, ip);
            return Err(error(StatusCode::FORBIDDEN, crate::api::codigo_no_coincide()));
        }
        return Ok(());
    }
    admin(e, h)?;
    let c = e.0.datos.c();
    let ocupado = ["agentes", "salas", "repos", "carpetas"].iter().any(|t| c.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {t})"), [], |r| r.get::<_, bool>(0)).unwrap_or(true));
    if ocupado {
        return Err(error(StatusCode::CONFLICT, "Solo se puede restaurar en un Crewdeck vacío (sin agentes, salas, repositorios ni carpetas), para no mezclar datos. Para traer un respaldo aquí, usa una instalación nueva."));
    }
    Ok(())
}

fn codigo_de(h: &HeaderMap) -> Option<String> {
    h.get("x-crewdeck-codigo").and_then(|v| v.to_str().ok()).map(String::from)
}

/// Sube el archivo del respaldo (cuerpo crudo) y devuelve su id para `restaurar`.
pub async fn subir(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, cuerpo: Body) -> R<Json<Value>> {
    puede_restaurar(&e, &h, dir.ip(), codigo_de(&h).as_deref())?;
    let (id, tam) = guardar_subida(&e, cuerpo).await.map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    Ok(Json(json!({ "id": id, "tam": tam })))
}

/// Guarda un paquete subido (`subida-{id}.crewdeck`) para `restaurar` → (id, tamaño). Mira pronto que lo sea.
pub(crate) async fn guardar_subida(e: &Estado, cuerpo: Body) -> Result<(String, u64), String> {
    let base = dir_respaldos(e);
    limpiar_viejos(&base);
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    let id = hex::encode(b);
    let ruta = base.join(format!("subida-{id}.crewdeck"));
    let r = async {
        use tokio::io::AsyncWriteExt;
        use tokio_stream::StreamExt;
        let mut f = tokio::fs::File::create(&ruta).await.map_err(|e| e.to_string())?;
        let mut flujo = cuerpo.into_data_stream();
        let mut primero = true;
        while let Some(trozo) = flujo.next().await {
            let trozo = trozo.map_err(|e| e.to_string())?;
            if primero && !trozo.is_empty() {
                // Comprobar pronto que es un respaldo, para no llenar el disco con otra cosa.
                let n = trozo.len().min(MAGIA.len());
                if trozo[..n] != MAGIA[..n] {
                    return Err("Ese archivo no es un respaldo cifrado de Crewdeck".to_string());
                }
                primero = false;
            }
            f.write_all(&trozo).await.map_err(|e| e.to_string())?;
        }
        f.flush().await.map_err(|e| e.to_string())?;
        if primero {
            return Err("El archivo llegó vacío".to_string());
        }
        Ok(())
    }
    .await;
    if let Err(m) = r {
        let _ = std::fs::remove_file(&ruta);
        return Err(m);
    }
    Ok((id, std::fs::metadata(&ruta).map(|m| m.len()).unwrap_or(0)))
}

#[derive(Deserialize)]
pub struct PedidoRestaurar {
    id: String,
    contrasena: String,
    codigo: Option<String>,
}

/// Progreso de la restauración en segundo plano (agentes y repos tardan).
static PROGRESO: Mutex<Option<Value>> = Mutex::new(None);

fn progreso(f: impl FnOnce(&mut Value)) {
    let mut p = PROGRESO.lock().unwrap_or_else(|x| x.into_inner());
    if let Some(v) = p.as_mut() {
        f(v);
    }
}

pub async fn restauracion(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    // Sin usuarios no hay sesión que mirar: se deja ver el progreso (no tiene datos sensibles).
    if e.0.datos.hay_usuarios() {
        crate::api::usuario_actual(&e, &h)?;
    }
    Ok(Json(PROGRESO.lock().unwrap_or_else(|x| x.into_inner()).clone().unwrap_or(json!({ "estado": "nada" }))))
}

fn columnas(c: &rusqlite::Connection, tabla: &str) -> Vec<String> {
    c.prepare(&format!("PRAGMA table_info({tabla})")).and_then(|mut q| q.query_map([], |r| r.get::<_, String>(1)).map(|f| f.filter_map(Result::ok).collect())).unwrap_or_default()
}

fn a_sql(v: &Value) -> rusqlite::types::Value {
    use rusqlite::types::Value as V;
    match v {
        Value::Null => V::Null,
        Value::Bool(b) => V::Integer(*b as i64),
        Value::Number(n) => n.as_i64().map(V::Integer).unwrap_or_else(|| V::Real(n.as_f64().unwrap_or(0.0))),
        Value::String(s) => V::Text(s.clone()),
        Value::Object(o) => o.get("hex").and_then(|h| h.as_str()).and_then(|h| hex::decode(h).ok()).map(V::Blob).unwrap_or(V::Null),
        Value::Array(_) => V::Text(v.to_string()),
    }
}

/// Mete las tablas del paquete en la base (vacía de contenido). Las cuentas actuales se sustituyen por las del paquete.
fn cargar_tablas(c: &mut rusqlite::Connection, tablas: &Map<String, Value>) -> Result<(), String> {
    let tx = c.transaction().map_err(|e| e.to_string())?;
    tx.execute_batch("DELETE FROM sesiones; DELETE FROM usuarios; DELETE FROM ajustes;").map_err(|e| e.to_string())?;
    for t in TABLAS {
        let Some(filas) = tablas.get(*t).and_then(|v| v.as_array()) else { continue };
        let validas = columnas(&tx, t);
        for f in filas {
            let Some(o) = f.as_object() else { continue };
            let cols: Vec<&String> = o.keys().filter(|k| validas.contains(k)).collect();
            if cols.is_empty() {
                continue;
            }
            let sql = format!("INSERT OR REPLACE INTO {t} ({}) VALUES ({})", cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(","), vec!["?"; cols.len()].join(","));
            tx.execute(&sql, params_from_iter(cols.iter().map(|k| a_sql(&o[k.as_str()])))).map_err(|e| format!("{t}: {e}"))?;
        }
    }
    // «Este teléfono» solo vale en el teléfono donde se hizo el respaldo: aquí se vuelve a vincular solo, si hace falta.
    tx.execute("DELETE FROM equipos WHERE este_telefono=1", []).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

pub async fn restaurar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PedidoRestaurar>) -> R<Json<Value>> {
    puede_restaurar(&e, &h, dir.ip(), p.codigo.as_deref().or(codigo_de(&h).as_deref()))?;
    if !id_descarga_valido(&p.id) {
        return Err(error(StatusCode::NOT_FOUND, "Sube primero el archivo"));
    }
    if PROGRESO.lock().unwrap_or_else(|x| x.into_inner()).as_ref().is_some_and(|v| v["estado"] == "restaurando") {
        return Err(error(StatusCode::CONFLICT, "Ya hay una restauración en marcha"));
    }
    let base = dir_respaldos(&e);
    let subido = base.join(format!("subida-{}.crewdeck", p.id));
    if !subido.is_file() {
        return Err(error(StatusCode::NOT_FOUND, "Ese archivo ya no está: vuelve a subirlo"));
    }
    let trabajo = base.join(format!("tmp-restaurar-{}", p.id));
    let _ = std::fs::remove_dir_all(&trabajo);
    std::fs::create_dir_all(trabajo.join("paquete")).map_err(|e| error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?;
    let fallo = |m: String| {
        let _ = std::fs::remove_dir_all(&trabajo);
        error(StatusCode::BAD_REQUEST, &m)
    };
    // 1 y 2. Descifrar y abrir en un solo flujo (una contraseña equivocada falla en el primer bloque y cuenta como
    // intento fallido). Solo archivos y carpetas normales, sin rutas absolutas ni «..» (ver `extraer_de`); el
    // crewdeck.json (con los secretos) se queda en memoria.
    let paquete = trabajo.join("paquete");
    let (s, d, c) = (subido.clone(), paquete.clone(), p.contrasena.clone());
    let mut json = match tokio::task::spawn_blocking(move || abrir_cifrado(&s, Some(&d), &c)).await.map_err(|e| fallo(e.to_string()))? {
        Ok(j) => j,
        Err((true, m)) => {
            let _ = std::fs::remove_dir_all(&trabajo);
            crate::api::anotar_fallo(&e, dir.ip());
            return Err(error(StatusCode::FORBIDDEN, &m));
        }
        Err((false, m)) => return Err(fallo(format!("El paquete está dañado: {m}"))),
    };
    let todo: Option<Value> = serde_json::from_slice(&json).ok();
    crate::recuperacion::borrar(&mut json);
    let todo = todo.ok_or_else(|| fallo("Falta crewdeck.json en el paquete".into()))?;
    if todo["resumen"]["formato"].as_u64().unwrap_or(0) > FORMATO as u64 {
        return Err(fallo("Ese respaldo es de una versión más nueva de Crewdeck: actualiza Crewdeck primero".into()));
    }
    let tablas = todo["tablas"].as_object().cloned().unwrap_or_default();
    let usuarios: Vec<String> = tablas.get("usuarios").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|u| u["usuario"].as_str().map(String::from)).collect()).unwrap_or_default();
    if usuarios.is_empty() || tablas["usuarios"].as_array().is_some_and(|a| a.iter().any(|u| u["hash"].as_str().unwrap_or("").is_empty())) {
        return Err(fallo("Ese respaldo no trae las cuentas con su contraseña".into()));
    }
    let _ = std::fs::remove_file(&subido);
    aplicar(&e, trabajo, paquete, todo, tablas, usuarios, vec![]).map_err(|m| error(StatusCode::BAD_REQUEST, &m))
}

/// Carga las tablas y lanza en segundo plano lo demás (memoria, compose, adjuntos, repos y agentes).
fn aplicar(e: &Estado, trabajo: PathBuf, paquete: PathBuf, todo: Value, tablas: Map<String, Value>, usuarios: Vec<String>, avisos_previos: Vec<String>) -> Result<Json<Value>, String> {
    {
        let mut c = e.0.datos.c();
        let r = cargar_tablas(&mut c, &tablas);
        // Lo que llega en claro del paquete (TOTP, claves), cifrado con la llave de la bóveda de este equipo.
        crate::columnas::migrar(&c);
        if let Err(m) = r {
            let _ = std::fs::remove_dir_all(&trabajo);
            return Err(format!("No se pudieron cargar los datos: {m}"));
        }
    }
    let _ = std::fs::remove_file(e.0.config.datos.join("primer-arranque"));
    crate::equipo_agente::dejar_enlace_local(e);
    *PROGRESO.lock().unwrap_or_else(|x| x.into_inner()) = Some(json!({ "estado": "restaurando", "paso": "Datos cargados", "avisos": avisos_previos, "usuarios": usuarios }));
    let e2 = e.clone();
    let resumen = todo["resumen"].clone();
    tokio::spawn(async move {
        let avisos = restaurar_resto(&e2, &paquete, &todo).await;
        let _ = std::fs::remove_dir_all(&trabajo);
        progreso(|v| {
            v["estado"] = json!("listo");
            v["paso"] = json!("Listo");
            v["avisos"].as_array_mut().map(|a| a.extend(avisos.into_iter().map(Value::from)));
        });
    });
    Ok(Json(json!({ "ok": true, "usuarios": usuarios, "resumen": resumen })))
}

fn hay_enlaces(d: &Ruta) -> bool {
    std::fs::read_dir(d).into_iter().flatten().flatten().any(|x| match x.file_type() {
        Ok(t) if t.is_symlink() => true,
        Ok(t) if t.is_dir() => hay_enlaces(&x.path()),
        Ok(_) => false,
        Err(_) => true,
    })
}

#[derive(Deserialize)]
pub struct PedidoRestaurarGit {
    url: String,
    rama: Option<String>,
    usuario_git: Option<String>,
    token: Option<String>,
    codigo: Option<String>,
    /// Cuenta de administrador del respaldo que recibe una contraseña nueva (el respaldo de git no trae contraseñas).
    usuario: String,
    contrasena: String,
}

/// Restaura desde el respaldo automático en git (sin secretos): pide una contraseña nueva para un administrador.
pub async fn restaurar_git(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PedidoRestaurarGit>) -> R<Json<Value>> {
    puede_restaurar(&e, &h, dir.ip(), p.codigo.as_deref().or(codigo_de(&h).as_deref()))?;
    if PROGRESO.lock().unwrap_or_else(|x| x.into_inner()).as_ref().is_some_and(|v| v["estado"] == "restaurando") {
        return Err(error(StatusCode::CONFLICT, "Ya hay una restauración en marcha"));
    }
    let url = p.url.trim().to_string();
    if !crate::git::url_valida(&url) {
        return Err(error(StatusCode::BAD_REQUEST, "La dirección debe ser https://servidor/usuario/repo (sin usuario ni token dentro)"));
    }
    let rama = p.rama.as_deref().map(str::trim).filter(|r| !r.is_empty()).unwrap_or("main").to_string();
    if !crate::git::rama_valida(&rama) {
        return Err(error(StatusCode::BAD_REQUEST, "Rama no válida"));
    }
    if p.contrasena.chars().count() < 10 {
        return Err(error(StatusCode::BAD_REQUEST, "La contraseña nueva debe tener al menos 10 caracteres"));
    }
    let datos = &e.0.config.datos;
    if let Some(t) = p.token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        let u = p.usuario_git.as_deref().map(str::trim).filter(|u| !u.is_empty()).unwrap_or("crewdeck");
        if t.len() > 300 || t.chars().any(|c| c.is_whitespace() || c.is_control()) || u.len() > 100 || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(error(StatusCode::BAD_REQUEST, "Usuario o token no válidos"));
        }
        // Se queda: es el destino del respaldo automático, que seguirá funcionando tras restaurar.
        crate::git::guardar_token(datos, crate::git::ID_RESPALDO, u, t).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    }
    let base = dir_respaldos(&e);
    limpiar_viejos(&base);
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    let trabajo = base.join(format!("tmp-restaurar-git-{}", hex::encode(b)));
    let paquete = trabajo.join("paquete");
    let fallo = |m: String| {
        let _ = std::fs::remove_dir_all(&trabajo);
        error(StatusCode::BAD_REQUEST, &m)
    };
    std::fs::create_dir_all(&trabajo).map_err(|x| fallo(x.to_string()))?;
    let token_nuevo = p.token.as_deref().is_some_and(|t| !t.trim().is_empty());
    crate::git::clonar_respaldo(datos, &url, &rama, &paquete).await.map_err(|m| {
        let _ = std::fs::remove_dir_all(&trabajo);
        if token_nuevo {
            crate::git::quitar_token(datos, crate::git::ID_RESPALDO);
        }
        error(StatusCode::BAD_GATEWAY, &format!("No se pudo traer el respaldo: {m}"))
    })?;
    let _ = std::fs::remove_dir_all(paquete.join(".git"));
    if hay_enlaces(&paquete) {
        return Err(fallo("El respaldo contiene enlaces simbólicos: no se restaura".into()));
    }
    let todo: Value = std::fs::read(paquete.join("crewdeck.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| fallo("Ese repositorio no tiene un respaldo de Crewdeck (falta crewdeck.json)".into()))?;
    if todo["resumen"]["formato"].as_u64().unwrap_or(0) > FORMATO as u64 {
        return Err(fallo("Ese respaldo es de una versión más nueva de Crewdeck: actualiza Crewdeck primero".into()));
    }
    let mut tablas = todo["tablas"].as_object().cloned().unwrap_or_default();
    let mut usuarios = vec![];
    let mut sin_contrasena = vec![];
    let mut elegido = false;
    let hash = crate::api::hashear(&p.contrasena)?;
    if let Some(filas) = tablas.get_mut("usuarios").and_then(|v| v.as_array_mut()) {
        for u in filas.iter_mut() {
            let nombre = u["usuario"].as_str().unwrap_or("").to_string();
            if nombre.eq_ignore_ascii_case(p.usuario.trim()) && u["rol"] == "administrador" {
                u["hash"] = json!(hash);
                u["totp_secreto"] = Value::Null;
                elegido = true;
            } else {
                u["hash"] = json!("");
                u["totp_secreto"] = Value::Null;
                sin_contrasena.push(nombre.clone());
            }
            usuarios.push(nombre);
        }
    }
    if !elegido {
        return Err(fallo(format!("En el respaldo no hay un administrador «{}». Cuentas: {}", p.usuario.trim(), usuarios.join(", "))));
    }
    let mut avisos: Vec<String> = sin_contrasena.iter().map(|u| format!("La cuenta «{u}» no tiene contraseña (el respaldo de git no las guarda): pónsela en Ajustes → Usuarios")).collect();
    avisos.push("El segundo factor (TOTP) no viaja en el respaldo de git: vuelve a activarlo en Ajustes".into());
    aplicar(&e, trabajo, paquete, todo, tablas, usuarios, avisos).map_err(|m| error(StatusCode::BAD_REQUEST, &m))
}

/// Extrae el .tar.gz en `destino`. Se hace aquí y no con `tar`: el tar de sistema usa `openat2`, que el servicio
/// bloquea (RestrictSUIDSGID), y así además se rechaza todo lo que no sea un archivo o carpeta normal.
#[allow(dead_code)]
fn extraer(origen: &Ruta, destino: &Ruta) -> Result<(), String> {
    let f = std::fs::File::open(origen).map_err(|e| e.to_string())?;
    let mut json = vec![];
    extraer_de(flate2::read::GzDecoder::new(std::io::BufReader::new(f)), Some(destino), &mut json)?;
    if !json.is_empty() {
        std::fs::write(destino.join("crewdeck.json"), &json).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Abre un .tar.gz: `crewdeck.json` (en la raíz) a `json`; lo demás a `destino` (sin destino, se ignora).
fn extraer_de(r: impl Read, destino: Option<&Ruta>, json: &mut Vec<u8>) -> Result<(), String> {
    let mut a = tar::Archive::new(r);
    for x in a.entries().map_err(|e| e.to_string())? {
        let mut x = x.map_err(|e| e.to_string())?;
        let ruta = x.path().map_err(|e| e.to_string())?.into_owned();
        let mut limpia = PathBuf::new();
        for parte in ruta.components() {
            match parte {
                std::path::Component::Normal(p) => limpia.push(p),
                std::path::Component::CurDir => {}
                _ => return Err(format!("ruta no permitida: {}", ruta.display())),
            }
        }
        let tipo = x.header().entry_type();
        if tipo.is_file() && limpia == Ruta::new("crewdeck.json") {
            if x.size() > 2 << 30 {
                return Err("crewdeck.json demasiado grande".into());
            }
            json.clear();
            x.read_to_end(json).map_err(|e| e.to_string())?;
            continue;
        }
        let Some(destino) = destino else {
            if !(tipo.is_dir() || tipo.is_file()) {
                return Err(format!("tipo de entrada no permitido en {}", ruta.display()));
            }
            continue;
        };
        let final_ = destino.join(&limpia);
        if tipo.is_dir() {
            std::fs::create_dir_all(&final_).map_err(|e| e.to_string())?;
        } else if tipo.is_file() {
            if let Some(p) = final_.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let mut w = std::fs::File::create(&final_).map_err(|e| e.to_string())?;
            std::io::copy(&mut x, &mut w).map_err(|e| e.to_string())?;
        } else {
            return Err(format!("tipo de entrada no permitido en {}", ruta.display()));
        }
    }
    Ok(())
}

async fn restaurar_resto(e: &Estado, paquete: &Ruta, todo: &Value) -> Vec<String> {
    let datos = &e.0.config.datos;
    let mut avisos = vec![];
    let paso = |t: &str| progreso(|v| v["paso"] = json!(t));
    // Memoria
    paso("Memoria");
    let apartar = dir_respaldos(e).join(format!("antes-de-restaurar-{}", crate::docker::marca_tiempo()));
    if paquete.join("memoria.bundle").is_file() {
        if let Err(m) = crate::git::restaurar_memoria(datos, &paquete.join("memoria.bundle"), &apartar).await {
            avisos.push(format!("No se pudo restaurar la memoria (se quedó la que había): {m}"));
        }
    } else if paquete.join("memoria").is_dir() {
        // Respaldo de git: la memoria viene como archivos; su historial está en el repositorio del respaldo.
        if let Err(m) = crate::git::restaurar_memoria_plana(datos, &paquete.join("memoria"), &apartar).await {
            avisos.push(format!("No se pudo restaurar la memoria (se quedó la que había): {m}"));
        }
    }
    // Tokens de repos
    let sec = &todo["secretos"];
    if let Some(t) = sec["repos"].as_object() {
        let d = datos.join("secretos");
        let _ = std::fs::create_dir_all(&d);
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
        for (n, v) in t {
            let valido = n.strip_prefix("repo-").is_some_and(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()));
            if let (true, Some(v)) = (valido, v.as_str()) {
                let p = d.join(n);
                if std::fs::write(&p, v).is_ok() {
                    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
                }
            }
        }
    }
    // Claves de las nubes: solo si aquí no hay ninguna (no se pisa lo que ya está).
    if let Some(t) = sec["nubes"].as_str() {
        let c = crate::nubes::conf(datos);
        if !c.exists() && t.len() < 1024 * 1024 {
            if let Some(d) = c.parent() {
                let _ = std::fs::create_dir_all(d);
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
            }
            if std::fs::write(&c, t).is_ok() {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
    // Fondos e imagen del equipo: solo los que no estén ya.
    crate::personalizacion::restaurar(datos, &sec["personalizacion"]);
    // Compose (no se aplican: lo decide el usuario)
    paso("Proyectos compose");
    for x in std::fs::read_dir(paquete.join("compose")).into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        let destino = datos.join("compose").join(&n);
        if n.starts_with('.') || destino.exists() || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            continue;
        }
        if copiar_dir(&x.path(), &destino).is_err() {
            avisos.push(format!("No se pudo restaurar el proyecto compose «{n}»"));
        }
    }
    // Adjuntos
    paso("Adjuntos");
    let da = datos.join("adjuntos");
    let _ = std::fs::create_dir_all(&da);
    for x in std::fs::read_dir(paquete.join("adjuntos")).into_iter().flatten().flatten() {
        let n = x.file_name().to_string_lossy().to_string();
        if crate::chat::id_adjunto_valido(&n) && x.path().is_file() {
            let _ = std::fs::copy(x.path(), da.join(&n));
        }
    }
    // Carpetas que no existen en este servidor: se quitan a los agentes (si no, el contenedor no arranca).
    let faltan: Vec<(i64, String)> = {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT id, ruta FROM carpetas").expect("sql");
        let v: Vec<(i64, String)> = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v.into_iter().filter(|(_, r)| !Ruta::new(r).is_dir()).collect()
    };
    for (id, ruta) in faltan {
        let _ = e.0.datos.c().execute("DELETE FROM carpeta_agente WHERE carpeta=?1", [id]);
        avisos.push(format!("La carpeta {ruta} no existe en este servidor: se quitó a los agentes (vuelve a darla cuando exista)"));
    }
    // Carpetas compartidas por SMB: se vuelven a aplicar con los usuarios que existan aquí.
    if !crate::smb::todas(e).is_empty() {
        paso("Carpetas compartidas");
        let faltan = crate::smb::usuarios_que_faltan(e).await;
        if !faltan.is_empty() {
            avisos.push(format!("Las contraseñas de SMB no viajan en el respaldo: crea de nuevo los usuarios {} en Compartir (hasta entonces no pueden entrar)", faltan.join(", ")));
        }
        if let Err(m) = crate::smb::reaplicar(e, None).await {
            avisos.push(format!("No se pudieron aplicar las carpetas compartidas: {m}"));
        }
    }
    // Tiendas de apps: se bajan de nuevo (solo viaja su dirección).
    let tiendas: Vec<(i64, String)> = {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT id, url FROM tiendas").expect("sql");
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    for (id, url) in tiendas {
        paso(&format!("Tienda {url}"));
        if crate::tienda::poner_al_dia(e, id, &url).await.is_err() {
            avisos.push(format!("No se pudo bajar la tienda {url}: pulsa Actualizar en la tienda cuando haya conexión"));
        }
    }
    // Repos
    let repos: Vec<(i64, String, Option<String>)> = {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT id, nombre, url FROM repos").expect("sql");
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    for (id, nombre, url) in repos {
        paso(&format!("Repositorio {nombre}"));
        let b = paquete.join("repos").join(format!("{nombre}.bundle"));
        if let Err(m) = crate::git::restaurar_repo(datos, id, &nombre, url.as_deref(), b.is_file().then_some(b.as_path())).await {
            avisos.push(format!("No se pudo restaurar el repositorio «{nombre}»: {m}"));
        }
    }
    // Agentes: contenedor nuevo y su cuenta
    let agentes: Vec<(i64, String, String)> = {
        let c = e.0.datos.c();
        let mut q = c.prepare("SELECT id, nombre, tipo FROM agentes").expect("sql");
        let v = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    // La IA local (64) no tiene contenedor ni cuenta: su fila y su modelo ya vienen en las tablas.
    let agentes: Vec<(i64, String, String)> = agentes.into_iter().filter(|a| !crate::ia_local::es_local(&a.2)).collect();
    for (id, _, tipo) in &agentes {
        e.0.agentes.preparar(tipo.clone(), *id, datos.clone(), crate::api::montajes(e, *id));
    }
    for (id, nombre, _) in &agentes {
        paso(&format!("Agente {nombre}"));
        let mut listo = false;
        for _ in 0..400 {
            if crate::agentes::estado_contenedor(*id).await == "funcionando" {
                listo = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        }
        if !listo {
            avisos.push(format!("El agente {nombre} no arrancó: míralo en Agentes"));
            continue;
        }
        match sec["cuentas_agentes"][id.to_string()].as_str() {
            Some(t) => {
                if crate::agentes::guardar_token(*id, t).await.is_err() {
                    avisos.push(format!("No se pudo volver a vincular la cuenta de {nombre}"));
                }
            }
            None => avisos.push(format!("{nombre} no tenía cuenta guardada: vincúlala en Agentes")),
        }
    }
    avisos
}

// ---------- respaldo automático a git (nunca con secretos) ----------

const LEEME_GIT: &str = "# Respaldo de Crewdeck\n\n\
Lo sube Crewdeck solo. **No contiene contraseñas, tokens ni cuentas** de agentes: al restaurarlo habrá que volver a ponerlos.\n\n\
- `crewdeck.json`: ajustes, agentes, reglas, límites, carpetas, repositorios, salas y (si se eligió) los chats.\n\
- `memoria/`: la memoria compartida tal cual (su historial está en el de este repositorio).\n\
- `compose/`: los proyectos compose con sus versiones.\n\
- `repos/`: solo los repositorios que no tienen dirección remota (`git bundle`).\n\n\
Si el repositorio fuera público por error, no habría claves que robar, pero sí tus chats y tu memoria: mantenlo privado.\n";

#[derive(serde::Serialize, Deserialize, Clone)]
struct ConfigGit {
    url: String,
    rama: String,
    cada_horas: u32,
    chats: bool,
    /// Segunda copia (opcional): otro repositorio que recibe el mismo commit (p. ej. el Forgejo de casa y GitHub).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url2: Option<String>,
}

fn config_git(e: &Estado) -> Option<ConfigGit> {
    e.0.datos.ajuste("respaldo_git").and_then(|t| serde_json::from_str(&t).ok())
}

fn ultimo_git(e: &Estado) -> Value {
    e.0.datos.ajuste("respaldo_git_ultimo").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
}

static EN_MARCHA_GIT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Hace el respaldo a git ahora y apunta el resultado en `respaldo_git_ultimo`.
async fn respaldar_git(e: &Estado) -> Value {
    let Ok(_g) = EN_MARCHA_GIT.try_lock() else { return json!({ "ok": false, "mensaje": "Ya hay un respaldo en marcha" }) };
    let Some(cfg) = config_git(e) else { return json!({ "ok": false, "mensaje": "No hay destino configurado" }) };
    let datos = &e.0.config.datos;
    let ahora = crate::datos::ahora();
    let r = async {
        crate::git::respaldo_git_preparar(datos, &cfg.url, &cfg.rama).await?;
        let d = crate::git::dir_respaldo_git(datos);
        // Se rehace el contenido entero (menos .git) para que lo borrado también desaparezca del respaldo.
        for x in std::fs::read_dir(&d).map_err(|e| e.to_string())?.flatten() {
            if x.file_name() != ".git" {
                let p = x.path();
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
        let resumen = preparar(e, &d, &Opciones { para_git: true, con_secretos: false, chats: cfg.chats, adjuntos: false }).await?;
        std::fs::write(d.join("LEEME.md"), LEEME_GIT).map_err(|e| e.to_string())?;
        // Comprobación final: nada de secretos en lo que se va a subir.
        let todo = std::fs::read_to_string(d.join("crewdeck.json")).unwrap_or_default();
        let v: Value = serde_json::from_str(&todo).map_err(|e| e.to_string())?;
        let con_hash = v["tablas"]["usuarios"].as_array().is_some_and(|a| a.iter().any(|u| !u["hash"].as_str().unwrap_or("").is_empty() || !u["totp_secreto"].is_null()));
        if v.get("secretos").is_some() || con_hash {
            return Err("el paquete llevaba secretos: no se subió".to_string());
        }
        let hora: String = e.0.datos.c().query_row("SELECT strftime('%Y-%m-%d %H:%M','now','localtime')", [], |r| r.get(0)).unwrap_or_default();
        let commit = crate::git::respaldo_git_subir(datos, &cfg.rama, &format!("Respaldo {hora}")).await?;
        Ok::<_, String>((commit, resumen["avisos"].clone()))
    }
    .await;
    // La segunda copia recibe lo mismo (también si no hubo cambios: así se pone al día si estaba atrás).
    let segunda = match (&r, &cfg.url2) {
        (Ok(_), Some(u)) => Some(match crate::git::respaldo_git_espejo(datos, u, &cfg.rama).await {
            Ok(()) => json!({ "ok": true }),
            Err(m) => json!({ "ok": false, "mensaje": m }),
        }),
        _ => None,
    };
    let ultimo = match r {
        Ok((commit, avisos)) => json!({ "momento": ahora, "ok": true, "commit": commit, "sin_cambios": commit.is_none(), "avisos": avisos, "segunda": segunda }),
        Err(m) => json!({ "momento": ahora, "ok": false, "mensaje": m }),
    };
    let _ = e.0.datos.poner_ajuste("respaldo_git_ultimo", &ultimo.to_string());
    ultimo
}

/// Lo llama el bucle de fondo cada 15 min: respalda si ya toca.
pub async fn quizas_respaldar_git(e: &Estado) {
    let Some(cfg) = config_git(e) else { return };
    let u = ultimo_git(e);
    let desde = u["momento"].as_i64().unwrap_or(0);
    // Si el último falló, se reintenta a la hora; si fue bien, cuando toque.
    let espera = if u["ok"].as_bool() == Some(false) { 3600 } else { cfg.cada_horas as i64 * 3600 };
    if crate::datos::ahora() - desde >= espera {
        let r = respaldar_git(e).await;
        if r["ok"].as_bool() != Some(true) {
            eprintln!("Respaldo a git: {}", r["mensaje"].as_str().unwrap_or("falló"));
        }
    }
}

pub async fn ver_git(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let cfg = config_git(&e);
    let datos = &e.0.config.datos;
    Ok(Json(json!({
        "configurado": cfg.is_some(),
        "url": cfg.as_ref().map(|c| c.url.clone()),
        "rama": cfg.as_ref().map(|c| c.rama.clone()),
        "cada_horas": cfg.as_ref().map(|c| c.cada_horas),
        "chats": cfg.as_ref().map(|c| c.chats),
        "tiene_token": crate::git::tiene_token(datos, crate::git::ID_RESPALDO),
        "url2": cfg.as_ref().and_then(|c| c.url2.clone()),
        "tiene_token2": crate::git::tiene_token(datos, crate::git::ID_RESPALDO2),
        "forgejo": crate::forgejo::estado(&e)["estado"] == "lista",
        "ultimo": ultimo_git(&e),
        "nota": "Este respaldo nunca incluye contraseñas, tokens ni cuentas: al restaurarlo habrá que volver a ponerlos.",
    })))
}

#[derive(Deserialize)]
pub struct PedidoGit {
    url: String,
    rama: Option<String>,
    usuario: Option<String>,
    token: Option<String>,
    cada_horas: Option<u32>,
    chats: Option<bool>,
    /// Segunda copia: dirección (vacía = quitarla), usuario y token propios.
    url2: Option<String>,
    usuario2: Option<String>,
    token2: Option<String>,
}

/// Guarda el token de una copia si viene, lo prueba contra `url` y, si falla, deja el que había.
async fn probar_con_token(datos: &Ruta, id: i64, url: &str, usuario: Option<&str>, token: Option<&str>) -> Result<(), String> {
    let ruta_token = datos.join("secretos").join(format!("repo-{id}"));
    let anterior = std::fs::read(&ruta_token).ok();
    if let Some(t) = token {
        if t.len() > 300 || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("Ese token no parece válido".into());
        }
        let usuario = usuario.map(str::trim).filter(|u| !u.is_empty()).unwrap_or("crewdeck");
        if usuario.len() > 100 || usuario.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("Usuario no válido".into());
        }
        crate::git::guardar_token(datos, id, usuario, t)?;
    }
    if let Err(m) = crate::git::respaldo_git_probar_con(datos, url, id).await {
        if token.is_some() {
            match &anterior {
                Some(b) => {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::write(&ruta_token, b);
                    let _ = std::fs::set_permissions(&ruta_token, std::fs::Permissions::from_mode(0o600));
                }
                None => crate::git::quitar_token(datos, id),
            }
        }
        return Err(format!("No se pudo llegar al repositorio con ese token: {m}"));
    }
    Ok(())
}

pub async fn poner_git(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedidoGit>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let url = p.url.trim().to_string();
    if !crate::git::url_valida(&url) {
        return Err(error(StatusCode::BAD_REQUEST, "La dirección debe ser https://servidor/usuario/repo (sin usuario ni token dentro: el token va en su campo)"));
    }
    let rama = p.rama.as_deref().map(str::trim).filter(|r| !r.is_empty()).unwrap_or("main").to_string();
    if !crate::git::rama_valida(&rama) {
        return Err(error(StatusCode::BAD_REQUEST, "Rama no válida"));
    }
    let cada_horas = p.cada_horas.unwrap_or(24);
    if !(1..=168).contains(&cada_horas) {
        return Err(error(StatusCode::BAD_REQUEST, "Cada cuántas horas: de 1 a 168"));
    }
    let datos = &e.0.config.datos;
    let token = p.token.as_deref().map(str::trim).filter(|t| !t.is_empty());
    // El token nuevo solo se queda si funciona: se guarda el anterior para devolverlo si la prueba falla.
    let ruta_token = datos.join("secretos").join(format!("repo-{}", crate::git::ID_RESPALDO));
    let anterior_token = std::fs::read(&ruta_token).ok();
    if let Some(t) = token {
        if t.len() > 300 || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(error(StatusCode::BAD_REQUEST, "Ese token no parece válido"));
        }
        let usuario = p.usuario.as_deref().map(str::trim).filter(|u| !u.is_empty()).unwrap_or("crewdeck");
        if usuario.len() > 100 || usuario.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(error(StatusCode::BAD_REQUEST, "Usuario no válido"));
        }
        crate::git::guardar_token(datos, crate::git::ID_RESPALDO, usuario, t).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    }
    if let Err(m) = crate::git::respaldo_git_probar(datos, &url).await {
        if token.is_some() {
            match &anterior_token {
                Some(b) => {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::write(&ruta_token, b);
                    let _ = std::fs::set_permissions(&ruta_token, std::fs::Permissions::from_mode(0o600));
                }
                None => crate::git::quitar_token(datos, crate::git::ID_RESPALDO),
            }
        }
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo llegar al repositorio con ese token: {m}")));
    }
    let anterior = config_git(&e);
    // Segunda copia: sin `url2` en el pedido se conserva la que había; vacía, se quita.
    let url2 = match p.url2.as_deref().map(str::trim) {
        None => anterior.as_ref().and_then(|a| a.url2.clone()),
        Some("") => None,
        Some(u) => Some(u.to_string()),
    };
    match &url2 {
        Some(u) => {
            if !crate::git::url_valida(u) {
                return Err(error(StatusCode::BAD_REQUEST, "La dirección de la segunda copia debe ser https://servidor/usuario/repo"));
            }
            if *u == url {
                return Err(error(StatusCode::BAD_REQUEST, "La segunda copia tiene que ser otro repositorio"));
            }
            let token2 = p.token2.as_deref().map(str::trim).filter(|t| !t.is_empty());
            if token2.is_none() && !crate::git::tiene_token(datos, crate::git::ID_RESPALDO2) {
                return Err(error(StatusCode::BAD_REQUEST, "Falta el token de la segunda copia"));
            }
            probar_con_token(datos, crate::git::ID_RESPALDO2, u, p.usuario2.as_deref(), token2).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("Segunda copia: {m}")))?;
        }
        None => crate::git::quitar_token(datos, crate::git::ID_RESPALDO2),
    }
    if anterior.as_ref().is_some_and(|a| a.url != url) {
        let _ = std::fs::remove_dir_all(crate::git::dir_respaldo_git(datos)); // destino nuevo: clon nuevo
    }
    let cfg = ConfigGit { url, rama, cada_horas, chats: p.chats.unwrap_or(true), url2 };
    e.0.datos.poner_ajuste("respaldo_git", &serde_json::to_string(&cfg).unwrap_or_default()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    ver_git(State(e), h).await
}

pub async fn quitar_git(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let datos = &e.0.config.datos;
    let _ = e.0.datos.c().execute("DELETE FROM ajustes WHERE clave IN ('respaldo_git','respaldo_git_ultimo')", []);
    crate::git::quitar_token(datos, crate::git::ID_RESPALDO);
    crate::git::quitar_token(datos, crate::git::ID_RESPALDO2);
    let _ = std::fs::remove_dir_all(crate::git::dir_respaldo_git(datos));
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct PedidoForgejo {
    /// 1 = la copia principal, 2 = la segunda.
    cual: u8,
}

/// POST /api/respaldo/git/forgejo: prepara el repositorio `crewdeck-respaldo` en el Forgejo de este Crewdeck y deja
/// su token en la copia pedida. Devuelve la dirección para el formulario (se guarda con «Guardar y probar»).
pub async fn git_forgejo(State(e): State<Estado>, h: HeaderMap, Json(p): Json<PedidoForgejo>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let id = match p.cual {
        1 => crate::git::ID_RESPALDO,
        2 => crate::git::ID_RESPALDO2,
        _ => return Err(error(StatusCode::BAD_REQUEST, "Copia no válida")),
    };
    let (url, usuario, token) = crate::forgejo::repo_para_respaldo(&e).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    crate::git::guardar_token(&e.0.config.datos, id, &usuario, &token).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(json!({ "url": url, "cual": p.cual })))
}

pub async fn git_ahora(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    if config_git(&e).is_none() {
        return Err(error(StatusCode::NOT_FOUND, "Configura primero el destino"));
    }
    let r = respaldar_git(&e).await;
    if r["ok"].as_bool() == Some(true) {
        Ok(Json(r))
    } else {
        Err(crate::api::Error(StatusCode::BAD_GATEWAY, r["mensaje"].as_str().unwrap_or("falló").to_string(), Some(r.clone())))
    }
}

/// `crewdeck abrir-respaldo <archivo.crewdeck> <salida.tar.gz>`: descifra un paquete sin servidor (pide la contraseña).
pub fn abrir_desde_terminal(origen: &str, destino: &str) -> Result<(), String> {
    if Ruta::new(destino).exists() {
        return Err(format!("{destino} ya existe: elige otro nombre"));
    }
    eprint!("Contraseña del respaldo: ");
    let _ = std::io::stderr().flush();
    let mut c = String::new();
    std::io::stdin().read_line(&mut c).map_err(|e| e.to_string())?;
    let c = c.trim_end_matches(['\n', '\r']);
    descifrar(Ruta::new(origen), Ruta::new(destino), c).inspect_err(|_| {
        let _ = std::fs::remove_file(destino);
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn base(nombre: &str) -> (std::path::PathBuf, crate::datos::Datos) {
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let b = crate::datos::Datos::abrir(&d).unwrap();
        (d, b)
    }

    /// Segunda auditoría: el paquete con secretos se hace en un solo flujo y `crewdeck.json` nunca toca el disco.
    #[test]
    fn paquete_cifrado_sin_temporales_en_claro() {
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-flujo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("paquete/memoria")).unwrap();
        std::fs::write(d.join("paquete/memoria/nota.md"), "hola").unwrap();
        // Más de un bloque (1 MB) para probar encrypt_next/decrypt_next.
        let mut json = format!("{{\"secretos\":{{\"x\":\"TOKEN-SECRETO-123\"}},\"relleno\":\"{}\"}}", "a".repeat(BLOQUE + 1000)).into_bytes();
        let original = json.clone();
        empaquetar_cifrado(&d.join("paquete"), &json, &d.join("p.crewdeck"), "contraseña buena").unwrap();
        crate::recuperacion::borrar(&mut json);
        // En ningún archivo de la carpeta aparece el secreto en claro.
        fn todo(p: &std::path::Path, v: &mut Vec<u8>) {
            for x in std::fs::read_dir(p).unwrap().flatten() {
                if x.path().is_dir() { todo(&x.path(), v) } else { v.extend(std::fs::read(x.path()).unwrap()) }
            }
        }
        let mut b = vec![];
        todo(&d, &mut b);
        assert!(!b.windows(17).any(|w| w == b"TOKEN-SECRETO-123"));
        assert!(abrir_cifrado(&d.join("p.crewdeck"), None, "mala").is_err_and(|e| e.0));
        let destino = d.join("abierto");
        let j = abrir_cifrado(&d.join("p.crewdeck"), Some(&destino), "contraseña buena").unwrap();
        assert_eq!(j, original);
        assert_eq!(std::fs::read_to_string(destino.join("memoria/nota.md")).unwrap(), "hola");
        assert!(!destino.join("crewdeck.json").exists());
        // Compatible con el formato de antes (cifrar/descifrar de archivo).
        std::fs::write(d.join("plano"), vec![7u8; BLOQUE * 2]).unwrap();
        cifrar(&d.join("plano"), &d.join("c"), "k").unwrap();
        descifrar(&d.join("c"), &d.join("p2"), "k").unwrap();
        assert_eq!(std::fs::read(d.join("p2")).unwrap(), vec![7u8; BLOQUE * 2]);
        assert!(descifrar(&d.join("c"), &d.join("p3"), "otra").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ninguna_tabla_se_olvida() {
        let (d, b) = base("tablas");
        let c = b.c();
        let hay: Vec<String> = c.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        for t in &hay {
            let (si, no) = (TABLAS.contains(&t.as_str()), NO_SE_GUARDAN.contains(&t.as_str()));
            assert!(si != no, "«{t}» debe estar en TABLAS o en NO_SE_GUARDAN (y solo en una)");
        }
        for t in TABLAS.iter().chain(NO_SE_GUARDAN) {
            assert!(hay.iter().any(|h| h == t), "«{t}» ya no existe");
        }
        drop(c);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn mis_apps_y_despliegues_van_y_vuelven() {
        let (d1, a) = base("ida");
        a.c().execute_batch(
            "INSERT INTO usuarios (id, usuario, hash, creado) VALUES (7, 'ana', 'x', 1);
             INSERT INTO agentes (id, nombre, tipo, creado) VALUES (3, 'uno', 'claude', 1);
             INSERT INTO repos (id, nombre, creado) VALUES (4, 'web', 1);
             INSERT INTO equipos (id, nombre, host, puerto, usuario, creado) VALUES (5, 'casa', '10.0.0.5', 22, 'ana', 1);
             INSERT INTO accesos (id, usuario_id, nombre, tipo, url, creado) VALUES (1, 7, 'Fotos', 'enlace', 'http://10.0.0.5', 1), (2, NULL, 'Cine', 'enlace', 'http://10.0.0.6', 1);
             INSERT INTO preferencias_usuario VALUES (7, 'inicio', '{\"orden\":[2,1]}');
             INSERT INTO vm_permisos VALUES (3, 'vm-1', 'prohibido');
             INSERT INTO vm_marcas VALUES ('vm-1', 1, 'debian', 3);
             INSERT INTO vm_agentes VALUES (3, 1);
             INSERT INTO despliegue_recetas (id, nombre, repo, equipo, carpeta, creada) VALUES (8, 'Web', 4, 5, '/srv/web', 1);
             INSERT INTO despliegues (id, receta, version, estado, por, inicio) VALUES (9, 8, 12, 'ok', 'ana', 1);",
        ).unwrap();
        let leer = |b: &crate::datos::Datos| -> Map<String, Value> { let c = b.c(); TABLAS.iter().map(|t| (t.to_string(), json!(tabla_json(&c, t).unwrap()))).collect() };
        let ida = leer(&a);
        let (d2, b) = base("vuelta");
        cargar_tablas(&mut b.c(), &ida).unwrap();
        let vuelta = leer(&b);
        for t in TABLAS {
            assert_eq!(ida[*t], vuelta[*t], "{t}");
        }
        assert_eq!(vuelta["accesos"].as_array().unwrap().len(), 2);
        for d in [d1, d2] {
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn sin_secretos_no_va_la_clave_del_vigilante() {
        let fila = json!({ "id": 5, "nombre": "casa", "clave_vig": "abc", "vigilante": 5 });
        let (mut sin, mut con) = (fila.clone(), fila.clone());
        limpiar_fila("equipos", &mut sin, false);
        limpiar_fila("equipos", &mut con, true);
        assert!(sin["clave_vig"].is_null() && sin["vigilante"] == 0);
        assert_eq!(con, fila);
    }

    #[test]
    fn sin_secretos_no_va_el_secreto_de_la_sede() {
        let fila = json!({ "clave": "sede_central", "valor": json!({ "ip": "10.8.0.2", "secreto": "abc" }).to_string() });
        let (mut sin, mut con) = (fila.clone(), fila.clone());
        limpiar_fila("ajustes", &mut sin, false);
        limpiar_fila("ajustes", &mut con, true);
        let v: Value = serde_json::from_str(sin["valor"].as_str().unwrap()).unwrap();
        assert!(v["secreto"].is_null() && v["ip"] == "10.8.0.2");
        assert_eq!(con, fila);
    }

    #[test]
    fn cifrado_ida_y_vuelta() {
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-cifrado-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // Tamaños límite: vacío, menos de un bloque, justo un bloque y algo más de dos.
        for tam in [0usize, 1000, BLOQUE, 2 * BLOQUE + 5] {
            let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
            let datos: Vec<u8> = (0..tam).map(|i| (i * 7 % 251) as u8).collect();
            std::fs::write(&a, &datos).unwrap();
            cifrar(&a, &b, "una contraseña larga").unwrap();
            assert!(es_paquete_cifrado(&b));
            assert_eq!(std::fs::metadata(&b).unwrap().len() as usize, MAGIA.len() + 35 + tam + ETIQUETA * (tam / BLOQUE + 1) - if tam > 0 && tam % BLOQUE == 0 { ETIQUETA } else { 0 });
            assert!(descifrar(&b, &c, "otra contraseña").is_err(), "{tam}");
            descifrar(&b, &c, "una contraseña larga").unwrap();
            assert_eq!(std::fs::read(&c).unwrap(), datos, "{tam}");
            // Cortar el final (quitar el último bloque) debe fallar.
            if tam > BLOQUE {
                let mut x = std::fs::read(&b).unwrap();
                x.truncate(MAGIA.len() + 35 + BLOQUE + ETIQUETA);
                std::fs::write(&b, x).unwrap();
                assert!(descifrar(&b, &c, "una contraseña larga").is_err());
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}

// ---------- Solo los secretos de un respaldo (TPM: «No tengo la clave», DISENO §6.2) ----------

/// Sube un paquete cifrado para sacar de él solo los secretos. A diferencia de `subir`, vale con Crewdeck en uso.
pub async fn subir_secretos(State(e): State<Estado>, h: HeaderMap, cuerpo: Body) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (id, tam) = guardar_subida(&e, cuerpo).await.map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    Ok(Json(json!({ "id": id, "tam": tam })))
}

#[derive(serde::Deserialize)]
pub struct PedidoSecretos {
    id: String,
    /// La del paquete.
    contrasena: String,
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
}

/// Restaura de un respaldo cifrado solo los secretos que se guardan en `secretos/` (tokens de los repositorios y claves
/// de las nubes) sin tocar nada más. Lo que ya existe aquí no se pisa. Para después de empezar sin los secretos.
pub async fn restaurar_secretos(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PedidoSecretos>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    if crate::api::bloqueado(&e, dir.ip()) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    crate::api::exigir_reautenticacion(&e, dir.ip(), &yo, &p.mi_contrasena, &p.codigo)?;
    if crate::seguridad::bloqueado() {
        return Err(error(StatusCode::CONFLICT, "Los secretos están bloqueados: escribe la clave de recuperación o empieza sin los secretos primero"));
    }
    if !id_descarga_valido(&p.id) {
        return Err(error(StatusCode::NOT_FOUND, "Sube primero el archivo"));
    }
    let base = dir_respaldos(&e);
    let subido = base.join(format!("subida-{}.crewdeck", p.id));
    if !subido.is_file() {
        return Err(error(StatusCode::NOT_FOUND, "Ese archivo ya no está: vuelve a subirlo"));
    }
    // Descifrar y leer solo crewdeck.json, en memoria: nada descifrado toca el disco (segunda auditoría).
    let (s, c) = (subido.clone(), p.contrasena.clone());
    let mut json = match tokio::task::spawn_blocking(move || abrir_cifrado(&s, None, &c)).await.unwrap_or_else(|e| Err((false, e.to_string()))) {
        Ok(j) => j,
        Err((true, m)) => {
            crate::api::anotar_fallo(&e, dir.ip());
            return Err(error(StatusCode::FORBIDDEN, &m));
        }
        Err((false, m)) => return Err(error(StatusCode::BAD_REQUEST, &format!("El paquete está dañado: {m}"))),
    };
    let todo: Value = serde_json::from_slice(&json).unwrap_or(Value::Null);
    crate::recuperacion::borrar(&mut json);
    let _ = std::fs::remove_file(&subido);
    let sec = &todo["secretos"];
    if !sec.is_object() {
        return Err(error(StatusCode::BAD_REQUEST, "Ese respaldo no trae secretos (¿es un respaldo de git?)"));
    }
    use std::os::unix::fs::PermissionsExt;
    let datos = &e.0.config.datos;
    let d = datos.join("secretos");
    let _ = std::fs::create_dir_all(&d);
    let mut repos = 0;
    for (n, v) in sec["repos"].as_object().into_iter().flatten() {
        let valido = n.strip_prefix("repo-").is_some_and(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()));
        let p = d.join(n);
        if let (true, Some(v), false) = (valido, v.as_str(), p.exists()) {
            if std::fs::write(&p, v).is_ok() {
                let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
                repos += 1;
            }
        }
    }
    let mut nubes = false;
    if let Some(t) = sec["nubes"].as_str() {
        let c = crate::nubes::conf(datos);
        if !c.exists() && t.len() < 1024 * 1024 {
            if let Some(dd) = c.parent() {
                let _ = std::fs::create_dir_all(dd);
                let _ = std::fs::set_permissions(dd, std::fs::Permissions::from_mode(0o700));
            }
            if std::fs::write(&c, t).is_ok() {
                let _ = std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o600));
                nubes = true;
            }
        }
    }
    crate::bitacora::anotar(&e, "respaldo", &format!("{} restauró los secretos de un respaldo cifrado ({repos} tokens de repositorios{})", yo.usuario, if nubes { ", claves de las nubes" } else { "" }), Value::Null);
    Ok(Json(json!({ "ok": true, "repos": repos, "nubes": nubes })))
}
