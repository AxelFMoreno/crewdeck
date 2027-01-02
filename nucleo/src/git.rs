//! Git y memoria compartida.
//!
//! Regla de seguridad: Crewdeck (que puede usar Docker) nunca ejecuta git *dentro* de algo que un agente
//! pueda escribir, porque la configuración o los hooks de ese `.git` se ejecutarían con sus permisos.
//! - Memoria: la carpeta que ven los agentes (`/memoria`) no tiene `.git`; el historial vive aparte
//!   (`memoria.git`) y Crewdeck lo guarda solo.
//! - Repositorios: Crewdeck guarda un clon *bare* propio (`origen.git`) que el agente ve en solo lectura,
//!   y el agente trabaja en otro clon (`trabajo`). Para subir, Crewdeck *trae* la rama del clon del agente
//!   a su bare (como clonar un repositorio ajeno) y la sube con el token, que solo pasa por `GIT_ASKPASS`.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

const ESPERA: Duration = Duration::from_secs(5 * 60);
pub const PLANTILLAS: &[(&str, &str)] = &[
    ("LEEME.md", "# Memoria compartida\n\nLa leen todos los agentes al empezar y la actualizan mientras trabajan. Crewdeck guarda cada cambio en su historial.\n\n- `proyectos/<proyecto>.md`: estado actual arriba (se reescribe) e historial con fecha abajo.\n- `pendientes.md`: una línea por pendiente: `- [ ] AAAA-MM-DD | quién | qué | ficha`.\n- `decisiones.md`: decisiones del usuario, con fecha (las escribe solo el usuario, desde el panel; los agentes la ven de solo lectura).\n- `equipos.md`: equipos y servicios.\n\nNunca guardes aquí tokens, contraseñas ni claves.\n"),
    ("pendientes.md", "# Pendientes\n\nFormato: `- [ ] AAAA-MM-DD | quién | qué | ficha`. Al terminar uno: `- [x] …`.\n\n"),
    ("decisiones.md", "# Decisiones\n\n"),
    ("equipos.md", "# Equipos y servicios\n\n"),
    ("proyectos/LEEME.md", "# Proyectos\n\nUna ficha por proyecto: `<proyecto>.md`.\n"),
];

/// Ejecuta git con lo justo: sin hooks, sin configuración del sistema y sin preguntar nada por terminal. El token nunca
/// va en el entorno ni en la línea de órdenes (root los lee en /proc): git lo pide a `crewdeck git-askpass`, que se lo
/// pregunta al núcleo por un socket; el núcleo solo contesta a un descendiente de ese git (comprobado por su pid).
async fn git(datos: &Path, args: &[&str], token: Option<(&str, &str)>) -> Result<String, String> {
    let hogar = datos.join("git-hogar");
    let _ = std::fs::create_dir_all(&hogar);
    let mut c = Command::new("sh");
    // umask 002: lo que escribe Crewdeck en las carpetas de los agentes queda editable para su grupo.
    // gc y maintenance sin irse a segundo plano: un proceso suelto ya no es de Crewdeck para el modo blindado.
    c.arg("-c").arg("umask 002; exec git -c core.hooksPath=/dev/null -c core.fsmonitor=false -c protocol.file.allow=always -c gc.autoDetach=false -c maintenance.autoDetach=false \"$@\"").arg("git");
    c.args(args)
        .env("HOME", &hogar)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Crewdeck")
        .env("GIT_AUTHOR_EMAIL", "crewdeck@localhost")
        .env("GIT_COMMITTER_NAME", "Crewdeck")
        .env("GIT_COMMITTER_EMAIL", "crewdeck@localhost")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if token.is_some() {
        c.env("GIT_ASKPASS", preparar_askpass(datos)?).env("CREWDECK_GIT_PIDE", pide::nombre()?);
    } else {
        c.env("GIT_ASKPASS", "/bin/false");
    }
    let hijo = c.spawn().map_err(|e| format!("No se pudo ejecutar git: {e}"))?;
    let _registro = token.and_then(|(u, t)| hijo.id().map(|pid| pide::Registro::nuevo(pid as i32, u, t)));
    let s = tokio::time::timeout(ESPERA, hijo.wait_with_output()).await.map_err(|_| "git tardó demasiado".to_string())?.map_err(|e| format!("No se pudo ejecutar git: {e}"))?;
    let salida = String::from_utf8_lossy(&s.stdout).trim().to_string();
    if s.status.success() {
        Ok(salida)
    } else {
        let err = String::from_utf8_lossy(&s.stderr);
        let mut m: String = err.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("hint:")).collect::<Vec<_>>().join("\n");
        if let Some((_, t)) = token {
            m = m.replace(t, "***"); // por si un servidor lo repitiera en un mensaje de error
        }
        Err(if m.is_empty() { format!("git falló ({})", s.status) } else { m.chars().take(800).collect() })
    }
}

/// Programa que git llama para pedir usuario y token: el propio binario de Crewdeck (`git-askpass`), que lo pregunta al
/// núcleo por el socket.
fn preparar_askpass(datos: &Path) -> Result<PathBuf, String> {
    let p = datos.join("git-askpass.sh");
    let yo = crate::ejecutable().map_err(|e| e.to_string())?;
    let yo = yo.to_string_lossy().trim_end_matches(" (deleted)").to_string();
    if yo.contains('\'') {
        return Err("Ruta del programa no válida".into());
    }
    let contenido = format!("#!/bin/sh\nexec '{yo}' git-askpass \"$1\"\n");
    if std::fs::read_to_string(&p).ok().as_deref() != Some(contenido.as_str()) {
        let tmp = datos.join(".git-askpass.sh.tmp");
        std::fs::write(&tmp, &contenido).map_err(|e| e.to_string())?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    }
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    Ok(p)
}

/// El socket por el que `crewdeck git-askpass` pide usuario y token al núcleo (abstracto: no hay archivo que tocar).
pub(crate) mod pide {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::linux::net::SocketAddrExt;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    /// pid de git (y su inicio) → (usuario, token). Mientras git corre.
    static REG: Mutex<Option<HashMap<i32, (u64, String, String)>>> = Mutex::new(None);
    static NOMBRE: OnceLock<Result<String, String>> = OnceLock::new();

    pub struct Registro(i32);

    impl Registro {
        pub fn nuevo(pid: i32, usuario: &str, token: &str) -> Registro {
            let ini = crate::quien::stat_de(pid).map(|s| s.1).unwrap_or(0);
            REG.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(pid, (ini, usuario.to_string(), token.to_string()));
            Registro(pid)
        }
    }

    impl Drop for Registro {
        fn drop(&mut self) {
            if let Some((_, _, mut t)) = REG.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(&self.0)) {
                crate::recuperacion::borrar_texto(&mut t);
            }
        }
    }

    /// Nombre del socket (lo abre la primera vez).
    pub fn nombre() -> Result<String, String> {
        NOMBRE
            .get_or_init(|| {
                use rand::RngCore;
                let mut b = [0u8; 12];
                rand::rngs::OsRng.fill_bytes(&mut b);
                let n = format!("crewdeck-git-{}", hex::encode(b));
                let dir = std::os::unix::net::SocketAddr::from_abstract_name(n.as_bytes()).map_err(|e| e.to_string())?;
                let l = std::os::unix::net::UnixListener::bind_addr(&dir).map_err(|e| format!("No se pudo abrir el socket de git: {e}"))?;
                std::thread::spawn(move || {
                    for c in l.incoming().flatten() {
                        std::thread::spawn(move || atender(c));
                    }
                });
                Ok(n)
            })
            .clone()
    }

    /// Busca, subiendo por los padres del que pregunta, un git registrado (espera un poco: git puede preguntar antes
    /// de que se registre).
    fn buscar(pid: i32) -> Option<(String, String)> {
        let fin = Instant::now() + Duration::from_secs(3);
        loop {
            let hallado = crate::quien::subir(pid, |cur, _| {
                let g = REG.lock().unwrap_or_else(|e| e.into_inner());
                let (ini, u, t) = g.as_ref()?.get(&cur)?;
                (crate::quien::stat_de(cur).map(|s| s.1) == Some(*ini)).then(|| (u.clone(), t.clone()))
            });
            if hallado.is_some() || Instant::now() > fin {
                return hallado;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn atender(c: std::os::unix::net::UnixStream) {
        let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
        let Some(pid) = crate::ayudante::peer_pid(&c) else { return };
        let mut l = String::new();
        if BufReader::new(&c).take(1024).read_line(&mut l).is_err() {
            return;
        }
        let Some((u, mut t)) = buscar(pid) else { return };
        let p = l.trim().to_ascii_lowercase();
        let mut c = c;
        let _ = if p.starts_with("username") { c.write_all(format!("{u}\n").as_bytes()) } else { c.write_all(format!("{t}\n").as_bytes()) };
        crate::recuperacion::borrar_texto(&mut t);
    }

    /// `crewdeck git-askpass "<pregunta>"`: lo llama git. Pregunta al núcleo y escribe la respuesta.
    pub fn cliente(pregunta: &str) -> i32 {
        crate::guardia::no_volcable();
        let Ok(n) = std::env::var("CREWDECK_GIT_PIDE") else { return 1 };
        let Ok(dir) = std::os::unix::net::SocketAddr::from_abstract_name(n.as_bytes()) else { return 1 };
        let Ok(mut s) = std::os::unix::net::UnixStream::connect_addr(&dir) else { return 1 };
        let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
        if s.write_all(format!("{}\n", pregunta.replace('\n', " ")).as_bytes()).is_err() {
            return 1;
        }
        let mut r = String::new();
        if BufReader::new(&s).read_line(&mut r).is_err() || r.is_empty() {
            return 1;
        }
        let ok = std::io::stdout().write_all(r.as_bytes()).is_ok();
        crate::recuperacion::borrar_texto(&mut r);
        if ok { 0 } else { 1 }
    }
}

/// Deja la carpeta lista para compartirla con los agentes: carpetas 775 (2775 si se puede) y archivos de grupo editables.
fn abrir_al_grupo(dir: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_dir() {
        // Con setgid lo nuevo hereda el grupo; si el servicio no puede ponerlo (RestrictSUIDSGID), basta 775.
        if std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o2775)).is_err() {
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o775));
        }
        if let Ok(l) = std::fs::read_dir(dir) {
            for x in l.flatten() {
                abrir_al_grupo(&x.path());
            }
        }
    } else {
        let modo = meta.permissions().mode();
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode((modo | 0o660) & 0o7777));
    }
}

// ---------- memoria ----------

pub fn dir_memoria(datos: &Path) -> PathBuf {
    datos.join("memoria")
}

fn args_memoria(datos: &Path) -> [String; 2] {
    [format!("--git-dir={}", datos.join("memoria.git").display()), format!("--work-tree={}", dir_memoria(datos).display())]
}

async fn git_memoria(datos: &Path, args: &[&str]) -> Result<String, String> {
    let base = args_memoria(datos);
    let mut v: Vec<&str> = vec![&base[0], &base[1]];
    v.extend_from_slice(args);
    git(datos, &v, None).await
}

/// Crea la memoria con sus plantillas la primera vez.
pub async fn preparar_memoria(datos: &Path) -> Result<(), String> {
    let m = dir_memoria(datos);
    if datos.join("memoria.git").exists() {
        abrir_al_grupo(&m);
        return Ok(());
    }
    std::fs::create_dir_all(m.join("proyectos")).map_err(|e| e.to_string())?;
    for (ruta, texto) in PLANTILLAS {
        let p = m.join(ruta);
        if !p.exists() {
            std::fs::write(&p, texto).map_err(|e| e.to_string())?;
        }
    }
    abrir_al_grupo(&m);
    git_memoria(datos, &["init", "-q", "-b", "main"]).await?;
    guardar_memoria(datos, "Memoria inicial").await.map(|_| ())
}

/// Empaqueta la memoria con todo su historial (`git bundle`), guardando antes lo pendiente.
pub async fn empaquetar_memoria(datos: &Path, destino: &Path) -> Result<(), String> {
    guardar_memoria(datos, "Guardado antes del respaldo").await?;
    git_memoria(datos, &["bundle", "create", "-q", destino.to_str().unwrap_or(""), "--all"]).await.map(|_| ())
}

/// Restaura la memoria desde un `git bundle`: aparta la actual (a `apartar`) y saca la rama main del paquete.
pub async fn restaurar_memoria(datos: &Path, paquete: &Path, apartar: &Path) -> Result<(), String> {
    std::fs::create_dir_all(apartar).map_err(|e| e.to_string())?;
    for n in ["memoria", "memoria.git"] {
        if datos.join(n).exists() {
            std::fs::rename(datos.join(n), apartar.join(n)).map_err(|e| e.to_string())?;
        }
    }
    let r = async {
        std::fs::create_dir_all(dir_memoria(datos)).map_err(|e| e.to_string())?;
        git_memoria(datos, &["init", "-q", "-b", "main"]).await?;
        // --update-head-ok: main es la rama activa (sin commits todavía) y se rellena desde el paquete.
        git_memoria(datos, &["fetch", "-q", "--update-head-ok", paquete.to_str().unwrap_or(""), "+refs/heads/*:refs/heads/*"]).await?;
        git_memoria(datos, &["checkout", "-q", "-f", "main"]).await?;
        Ok::<(), String>(())
    }
    .await;
    if r.is_err() {
        // Devolver la memoria que había.
        for n in ["memoria", "memoria.git"] {
            let _ = std::fs::remove_dir_all(datos.join(n));
            if apartar.join(n).exists() {
                let _ = std::fs::rename(apartar.join(n), datos.join(n));
            }
        }
    }
    abrir_al_grupo(&dir_memoria(datos));
    r
}

/// Restaura la memoria desde archivos normales (respaldo de git): aparta la actual y empieza un historial nuevo.
pub async fn restaurar_memoria_plana(datos: &Path, origen: &Path, apartar: &Path) -> Result<(), String> {
    std::fs::create_dir_all(apartar).map_err(|e| e.to_string())?;
    for n in ["memoria", "memoria.git"] {
        if datos.join(n).exists() {
            std::fs::rename(datos.join(n), apartar.join(n)).map_err(|e| e.to_string())?;
        }
    }
    let r = async {
        crate::respaldo::copiar_dir(origen, &dir_memoria(datos)).map_err(|e| e.to_string())?;
        abrir_al_grupo(&dir_memoria(datos));
        git_memoria(datos, &["init", "-q", "-b", "main"]).await?;
        guardar_memoria(datos, "Restaurada desde el respaldo de git").await.map(|_| ())
    }
    .await;
    if r.is_err() {
        for n in ["memoria", "memoria.git"] {
            let _ = std::fs::remove_dir_all(datos.join(n));
            if apartar.join(n).exists() {
                let _ = std::fs::rename(apartar.join(n), datos.join(n));
            }
        }
    }
    r
}

/// Trae la última versión de un respaldo de git (con el token del respaldo, si hay).
pub async fn clonar_respaldo(datos: &Path, url: &str, rama: &str, destino: &Path) -> Result<(), String> {
    let tk = leer_token(datos, ID_RESPALDO);
    git(datos, &["clone", "-q", "--depth", "1", "--branch", rama, url, destino.to_str().unwrap_or("")], tk.as_ref().map(|(a, b)| (a.as_str(), b.as_str()))).await.map(|_| ())
}

/// Empaqueta lo que guarda Crewdeck de un repo (su copia bare; no la carpeta de trabajo de los agentes).
pub async fn empaquetar_repo(datos: &Path, nombre: &str, destino: &Path) -> Result<(), String> {
    let b = bare(datos, nombre);
    if git(datos, &["-C", &b, "for-each-ref", "--count=1", "refs/heads"], None).await?.trim().is_empty() {
        return Err("vacío".into()); // repo recién creado sin commits: no hay nada que empaquetar
    }
    git(datos, &["-C", &b, "bundle", "create", "-q", destino.to_str().unwrap_or(""), "--all"], None).await.map(|_| ())
}

/// Restaura un repo desde su `git bundle` (o lo clona de nuevo de su dirección si no hay paquete).
pub async fn restaurar_repo(datos: &Path, id: i64, nombre: &str, url: Option<&str>, paquete: Option<&Path>) -> Result<(), String> {
    let Some(p) = paquete else { return crear_repo(datos, id, nombre, url).await };
    let dir = dir_repo(datos, nombre);
    if dir.exists() {
        return Err("Ya existe una carpeta con ese nombre en los repositorios de Crewdeck".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let b = bare(datos, nombre);
    let r = async {
        git(datos, &["init", "-q", "--bare", "-b", "main", &b], None).await?;
        git(datos, &["-C", &b, "fetch", "-q", p.to_str().unwrap_or(""), "+refs/heads/*:refs/heads/*"], None).await?;
        if let Some(u) = url {
            git(datos, &["-C", &b, "remote", "add", "origin", u], None).await?;
            git(datos, &["-C", &b, "config", "remote.origin.fetch", "+refs/heads/*:refs/heads/*"], None).await?;
        }
        let t = trabajo(datos, nombre);
        git(datos, &["clone", "-q", "--no-hardlinks", &b, &t], None).await?;
        git(datos, &["-C", &t, "config", "core.sharedRepository", "group"], None).await?;
        git(datos, &["-C", &t, "remote", "set-url", "origin", &destino_bare(nombre)], None).await?;
        abrir_al_grupo(&dir);
        Ok::<(), String>(())
    }
    .await;
    if r.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    r
}

// ---------- respaldo automático a git ----------
// Su token se guarda como el de un repo con id 0 (`secretos/repo-0`): así entra también en el respaldo manual cifrado.
pub const ID_RESPALDO: i64 = 0;
/// La segunda copia (opcional) del respaldo a git: otro remoto con su propio token (`secretos/repo--1`).
pub const ID_RESPALDO2: i64 = -1;

pub fn dir_respaldo_git(datos: &Path) -> PathBuf {
    datos.join("respaldo-git")
}

/// Deja el clon del destino al día con el remoto (lo crea si hace falta) en la rama pedida.
pub async fn respaldo_git_preparar(datos: &Path, url: &str, rama: &str) -> Result<(), String> {
    let d = dir_respaldo_git(datos);
    let ds = d.to_string_lossy().to_string();
    let tk = leer_token(datos, ID_RESPALDO);
    let tk = tk.as_ref().map(|(a, b)| (a.as_str(), b.as_str()));
    if !d.join(".git").is_dir() {
        let _ = std::fs::remove_dir_all(&d);
        git(datos, &["clone", "-q", url, &ds], tk).await?;
    }
    git(datos, &["-C", &ds, "remote", "set-url", "origin", url], None).await?;
    git(datos, &["-C", &ds, "fetch", "-q", "origin"], tk).await?;
    let remota = format!("origin/{rama}");
    if git(datos, &["-C", &ds, "rev-parse", "--verify", "-q", &remota], None).await.is_ok() {
        git(datos, &["-C", &ds, "checkout", "-q", "-B", rama, &remota], None).await?;
        git(datos, &["-C", &ds, "reset", "-q", "--hard", &remota], None).await?;
    } else {
        git(datos, &["-C", &ds, "checkout", "-q", "--orphan", rama], None).await.or_else(|_| Ok::<String, String>(String::new()))?;
    }
    Ok(())
}

/// Guarda lo que haya cambiado en el clon y lo sube. Devuelve el commit, o None si no había cambios.
pub async fn respaldo_git_subir(datos: &Path, rama: &str, mensaje: &str) -> Result<Option<String>, String> {
    let ds = dir_respaldo_git(datos).to_string_lossy().to_string();
    git(datos, &["-C", &ds, "add", "-A"], None).await?;
    if git(datos, &["-C", &ds, "status", "--porcelain"], None).await?.is_empty() {
        return Ok(None);
    }
    git(datos, &["-C", &ds, "commit", "-q", "-m", mensaje], None).await?;
    let tk = leer_token(datos, ID_RESPALDO);
    git(datos, &["-C", &ds, "push", "-q", "origin", &format!("HEAD:refs/heads/{rama}")], tk.as_ref().map(|(a, b)| (a.as_str(), b.as_str()))).await?;
    git(datos, &["-C", &ds, "rev-parse", "--short", "HEAD"], None).await.map(Some)
}

/// Comprueba que se llega al destino con el token (sin escribir nada).
pub async fn respaldo_git_probar(datos: &Path, url: &str) -> Result<(), String> {
    respaldo_git_probar_con(datos, url, ID_RESPALDO).await
}

/// Igual, con el token de otra copia (`ID_RESPALDO` o `ID_RESPALDO2`).
pub async fn respaldo_git_probar_con(datos: &Path, url: &str, id: i64) -> Result<(), String> {
    let tk = leer_token(datos, id);
    git(datos, &["ls-remote", "-q", url], tk.as_ref().map(|(a, b)| (a.as_str(), b.as_str()))).await.map(|_| ())
}

/// Sube a la segunda copia lo mismo que tiene la primera (el último commit de la rama). Sin `--force`: si ese
/// repositorio tiene otra historia, falla y se avisa (mejor que pisar lo que hubiera).
pub async fn respaldo_git_espejo(datos: &Path, url: &str, rama: &str) -> Result<(), String> {
    let ds = dir_respaldo_git(datos).to_string_lossy().to_string();
    if git(datos, &["-C", &ds, "rev-parse", "--verify", "-q", "HEAD"], None).await.is_err() {
        return Ok(()); // aún no hay ningún respaldo que copiar
    }
    let tk = leer_token(datos, ID_RESPALDO2);
    git(datos, &["-C", &ds, "push", "-q", url, &format!("HEAD:refs/heads/{rama}")], tk.as_ref().map(|(a, b)| (a.as_str(), b.as_str()))).await.map(|_| ()).map_err(|m| {
        if m.contains("rejected") || m.contains("fetch first") || m.contains("non-fast-forward") {
            "ese repositorio ya tiene otra historia: usa uno vacío solo para esto".to_string()
        } else {
            m
        }
    })
}

/// Guarda en el historial lo que haya cambiado. Devuelve si hubo algo que guardar.
pub async fn guardar_memoria(datos: &Path, mensaje: &str) -> Result<bool, String> {
    abrir_al_grupo(&dir_memoria(datos));
    git_memoria(datos, &["add", "-A"]).await?;
    if git_memoria(datos, &["status", "--porcelain"]).await?.is_empty() {
        return Ok(false);
    }
    git_memoria(datos, &["commit", "-q", "-m", mensaje]).await?;
    Ok(true)
}

/// Resuelve una ruta relativa dentro de la memoria, sin salir de ella ni seguir enlaces.
pub fn ruta_memoria(datos: &Path, rel: &str) -> Result<PathBuf, &'static str> {
    let rel = rel.trim().trim_start_matches('/');
    let ok_nombre = |c: &str| !c.is_empty() && c != "." && c != ".." && !c.starts_with('.');
    if rel.is_empty() || rel.len() > 300 || !rel.split('/').all(ok_nombre) || !(rel.ends_with(".md") || rel.ends_with(".txt")) {
        return Err("Ruta no válida: solo archivos .md o .txt dentro de la memoria");
    }
    let base = dir_memoria(datos);
    let p = base.join(rel);
    // Ningún tramo puede ser un enlace (un agente podría apuntarlo a los datos de Crewdeck).
    let mut actual = base.clone();
    for c in rel.split('/') {
        actual.push(c);
        if let Ok(m) = std::fs::symlink_metadata(&actual) {
            if m.file_type().is_symlink() {
                return Err("Ese archivo es un enlace y no se abre desde la web");
            }
        }
    }
    Ok(p)
}

#[derive(serde::Serialize)]
pub struct ArchivoMemoria {
    pub ruta: String,
    pub tamano: u64,
    pub modificado: i64,
}

pub fn archivos_memoria(datos: &Path) -> Vec<ArchivoMemoria> {
    fn recorrer(base: &Path, dir: &Path, prof: usize, v: &mut Vec<ArchivoMemoria>) {
        if prof > 6 || v.len() > 2000 {
            return;
        }
        let Ok(l) = std::fs::read_dir(dir) else { return };
        for x in l.flatten() {
            let nombre = x.file_name().to_string_lossy().to_string();
            if nombre.starts_with('.') {
                continue;
            }
            let Ok(m) = std::fs::symlink_metadata(x.path()) else { continue };
            if m.is_dir() {
                recorrer(base, &x.path(), prof + 1, v);
            } else if m.is_file() && (nombre.ends_with(".md") || nombre.ends_with(".txt")) {
                let ruta = x.path().strip_prefix(base).map(|r| r.to_string_lossy().to_string()).unwrap_or(nombre);
                let modificado = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
                v.push(ArchivoMemoria { ruta, tamano: m.len(), modificado });
            }
        }
    }
    let base = dir_memoria(datos);
    let mut v = vec![];
    recorrer(&base, &base, 0, &mut v);
    v.sort_by(|a, b| a.ruta.cmp(&b.ruta));
    v
}

/// Escribe un archivo de la memoria (archivo temporal + renombrar, así nunca se sigue un enlace).
/// Escribe un archivo de la memoria por carpetas abiertas (bajo.rs): ni un tramo cambiado por un enlace a mitad de
/// camino lo saca de la memoria.
/// Revisión externa, punto 5: `decisiones.md` lo escribe solo el usuario (desde el panel). Los agentes ven en
/// `/memoria/decisiones.md` una copia de solo lectura que el núcleo guarda en `datos/decisiones/` (carpeta a la que
/// ningún agente llega, así que no hay enlaces que seguir al montarla). Se pone al día en el mismo archivo (sin
/// renombrar) para que el montaje de los contenedores vea siempre lo último.
pub fn copia_decisiones(datos: &Path) -> Option<PathBuf> {
    use std::io::{Read, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let origen = dir_memoria(datos).join("decisiones.md");
    let mut texto = Vec::new();
    match std::fs::OpenOptions::new().read(true).custom_flags(crate::dispositivos::O_NOFOLLOW).open(&origen) {
        Ok(f) if f.metadata().map(|m| m.is_file()).unwrap_or(false) => {
            let _ = f.take(1_000_000).read_to_end(&mut texto);
        }
        Ok(_) => {}
        // Sin archivo (o un enlace): se crea vacío, como en una memoria nueva.
        Err(_) => {
            if std::fs::symlink_metadata(&origen).is_err() {
                let _ = escribir_memoria_en(datos, "decisiones.md", "# Decisiones\n\n");
            }
            texto = b"# Decisiones\n\n".to_vec();
        }
    }
    let dir = datos.join("decisiones");
    if std::fs::symlink_metadata(&dir).map(|m| !m.is_dir()).unwrap_or(false) {
        return None;
    }
    std::fs::create_dir_all(&dir).ok()?;
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
    let copia = dir.join("decisiones.md");
    if std::fs::read(&copia).ok().as_deref() != Some(texto.as_slice()) {
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o644).custom_flags(crate::dispositivos::O_NOFOLLOW).open(&copia).ok()?;
        f.write_all(&texto).ok()?;
    }
    let _ = std::fs::set_permissions(&copia, std::fs::Permissions::from_mode(0o644));
    Some(copia)
}

pub fn escribir_memoria_en(datos: &Path, rel: &str, texto: &str) -> Result<(), String> {
    let rel = Path::new(rel.trim().trim_start_matches('/'));
    // decisiones.md está montado encima en los agentes: renombrar sobre él da EBUSY, así que se escribe en su sitio.
    if rel == Path::new("decisiones.md") {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let p = dir_memoria(datos).join("decisiones.md");
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o664).custom_flags(crate::dispositivos::O_NOFOLLOW).open(&p).map_err(|e| e.to_string())?;
        f.write_all(texto.as_bytes()).map_err(|e| e.to_string())?;
        drop(f);
        let _ = copia_decisiones(datos);
        return Ok(());
    }
    let nombre = rel.file_name().map(|n| n.to_string_lossy().to_string()).ok_or("Ruta no válida")?;
    let base = crate::bajo::base(&dir_memoria(datos)).map_err(|e| e.to_string())?;
    let dir = crate::bajo::carpeta(&base, rel.parent().unwrap_or(Path::new("")), Some(0o2775)).map_err(|_| "Esa ruta tiene un enlace: no se escribe".to_string())?;
    crate::bajo::escribir(&dir, &nombre, texto.as_bytes(), 0o664).map_err(|e| e.to_string())
}

#[allow(dead_code)]
pub fn escribir_memoria(p: &Path, texto: &str) -> Result<(), String> {
    if let Some(padre) = p.parent() {
        std::fs::create_dir_all(padre).map_err(|e| e.to_string())?;
    }
    // Nombre aleatorio, archivo nuevo de verdad (O_EXCL) y sin seguir enlaces: un agente (que ve la memoria) no puede
    // preparar de antemano un enlace con el nombre del temporal para que el núcleo escriba en otro sitio.
    let nombre = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = p.with_file_name(format!(".{nombre}.crewdeck-{:016x}.tmp", rand::random::<u64>()));
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o664).custom_flags(crate::dispositivos::O_NOFOLLOW).open(&tmp).map_err(|e| e.to_string())?;
        f.write_all(texto.as_bytes()).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
        // Sobre el descriptor abierto (no por ruta: no se puede cambiar por un enlace entre medias).
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o664));
    }
    std::fs::rename(&tmp, p).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

pub async fn historial_memoria(datos: &Path, ruta: Option<&str>) -> Vec<serde_json::Value> {
    let mut args = vec!["log", "-n", "50", "--format=%h%x1f%ct%x1f%s"];
    if let Some(r) = ruta {
        args.push("--");
        args.push(r);
    }
    git_memoria(datos, &args)
        .await
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut p = l.split('\u{1f}');
            Some(serde_json::json!({ "id": p.next()?, "momento": p.next()?.parse::<i64>().ok()?, "mensaje": p.next()? }))
        })
        .collect()
}

/// Pendientes sin hacer cuya fecha ya pasó o llega en los próximos `dias` días (formato de `pendientes.md`).
pub fn pendientes_proximos(datos: &Path, hoy: &str, limite: &str) -> Vec<String> {
    let Ok(t) = std::fs::read_to_string(dir_memoria(datos).join("pendientes.md")) else { return vec![] };
    t.lines()
        .filter_map(|l| {
            let resto = l.trim().strip_prefix("- [ ]")?.trim();
            let fecha = resto.get(..10)?;
            let valida = fecha.len() == 10 && fecha.chars().enumerate().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
            if valida && fecha <= limite {
                Some(format!("{}{}", if fecha < hoy { "[vencido] " } else { "" }, resto.chars().take(300).collect::<String>()))
            } else {
                None
            }
        })
        .take(30)
        .collect()
}

// ---------- repositorios ----------

pub fn dir_repo(datos: &Path, nombre: &str) -> PathBuf {
    datos.join("repos").join(nombre)
}

fn ruta_token(datos: &Path, id: i64) -> PathBuf {
    datos.join("secretos").join(format!("repo-{id}"))
}

pub fn guardar_token(datos: &Path, id: i64, usuario: &str, token: &str) -> Result<(), String> {
    let dir = datos.join("secretos");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let p = ruta_token(datos, id);
    let tmp = p.with_extension("tmp");
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
        f.write_all(format!("{usuario}\n{token}\n").as_bytes()).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

pub fn quitar_token(datos: &Path, id: i64) {
    let _ = std::fs::remove_file(ruta_token(datos, id));
}

pub fn tiene_token(datos: &Path, id: i64) -> bool {
    ruta_token(datos, id).is_file()
}

fn leer_token(datos: &Path, id: i64) -> Option<(String, String)> {
    let t = std::fs::read_to_string(ruta_token(datos, id)).ok()?;
    let mut l = t.lines();
    Some((l.next()?.to_string(), l.next()?.to_string()))
}

pub fn url_valida(url: &str) -> bool {
    let Some(resto) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) else { return false };
    let host = resto.split('/').next().unwrap_or("");
    !host.is_empty() && !host.contains('@') && url.len() < 400 && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub fn rama_valida(r: &str) -> bool {
    !r.is_empty()
        && r.len() <= 100
        && !r.starts_with('-')
        && !r.starts_with('/')
        && !r.ends_with('/')
        && !r.ends_with(".lock")
        && !r.contains("..")
        && !r.contains("//")
        && r.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
}

fn bare(datos: &Path, nombre: &str) -> String {
    dir_repo(datos, nombre).join("origen.git").to_string_lossy().to_string()
}

fn trabajo(datos: &Path, nombre: &str) -> String {
    dir_repo(datos, nombre).join("trabajo").to_string_lossy().to_string()
}

/// Destinos dentro del contenedor del agente.
pub fn destino_trabajo(nombre: &str) -> String {
    format!("/repos/{nombre}")
}
pub fn destino_bare(nombre: &str) -> String {
    format!("/repos/.origen/{nombre}.git")
}

/// Clona el repositorio (o lo crea vacío si es solo local) y prepara el clon de trabajo de los agentes.
pub async fn crear_repo(datos: &Path, id: i64, nombre: &str, url: Option<&str>) -> Result<(), String> {
    let dir = dir_repo(datos, nombre);
    if dir.exists() {
        return Err("Ya existe una carpeta con ese nombre en los repositorios de Crewdeck".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let b = bare(datos, nombre);
    let r = async {
        match url {
            Some(u) => {
                let tk = leer_token(datos, id);
                git(datos, &["clone", "-q", "--bare", u, &b], tk.as_ref().map(|(a, b)| (a.as_str(), b.as_str()))).await?;
                git(datos, &["-C", &b, "config", "remote.origin.fetch", "+refs/heads/*:refs/heads/*"], None).await?;
            }
            None => {
                git(datos, &["init", "-q", "--bare", "-b", "main", &b], None).await?;
            }
        }
        let t = trabajo(datos, nombre);
        git(datos, &["clone", "-q", "--no-hardlinks", &b, &t], None).await?;
        git(datos, &["-C", &t, "config", "core.sharedRepository", "group"], None).await?;
        git(datos, &["-C", &t, "remote", "set-url", "origin", &destino_bare(nombre)], None).await?;
        abrir_al_grupo(&dir);
        Ok::<(), String>(())
    }
    .await;
    if r.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    r
}

/// Borra la carpeta del repositorio. Lo que crearon los agentes es de su usuario (1500), así que si Crewdeck
/// no puede borrarlo lo hace un contenedor de un solo uso con la imagen de un agente (sin red).
pub async fn borrar_repo(datos: &Path, nombre: &str) -> Result<(), String> {
    let dir = dir_repo(datos, nombre);
    if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
        return Ok(());
    }
    let imagenes = Command::new("docker")
        .args(["images", "--filter", "reference=crewdeck/agente-*", "--format", "{{.Repository}}:{{.Tag}}"])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let imagen = String::from_utf8_lossy(&imagenes.stdout).lines().next().map(String::from).ok_or("No se pudo borrar del todo la carpeta del repositorio")?;
    let padre = datos.join("repos");
    let s = Command::new("docker")
        .args(["run", "--rm", "--network", "none", "--user", "0", "--mount", &format!("type=bind,src={},dst=/r", padre.display()), &imagen, "rm", "-rf", "--", &format!("/r/{nombre}")])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    if s.status.success() && !dir.exists() { Ok(()) } else { Err("No se pudo borrar del todo la carpeta del repositorio".into()) }
}

/// Trae lo nuevo del servidor remoto al bare (los agentes lo bajan con `git pull`).
pub async fn traer(datos: &Path, id: i64, nombre: &str) -> Result<String, String> {
    let tk = leer_token(datos, id);
    git(datos, &["-C", &bare(datos, nombre), "fetch", "-q", "--prune", "origin"], tk.as_ref().map(|(a, b)| (a.as_str(), b.as_str()))).await?;
    Ok("Listo: los agentes ya pueden bajar los cambios con git pull".into())
}

/// Ramas del clon de los agentes que no coinciden con las del bare (trabajo sin subir).
pub async fn sin_subir(datos: &Path, nombre: &str) -> Vec<String> {
    let b = bare(datos, nombre);
    let Ok(ajenas) = git(datos, &["-C", &b, "ls-remote", "--heads", &trabajo(datos, nombre)], None).await else { return vec![] };
    let propias = git(datos, &["-C", &b, "for-each-ref", "--format=%(objectname) %(refname)", "refs/heads"], None).await.unwrap_or_default();
    ajenas
        .lines()
        .filter(|l| !propias.lines().any(|p| p.split_whitespace().collect::<Vec<_>>() == l.split_whitespace().collect::<Vec<_>>()))
        .filter_map(|l| l.split_whitespace().nth(1)?.strip_prefix("refs/heads/").map(String::from))
        .collect()
}

/// Sube una rama del clon de los agentes: la trae al bare (sin forzar) y la empuja al remoto con el token.
pub async fn subir(datos: &Path, id: i64, nombre: &str, rama: &str, remoto: bool) -> Result<String, String> {
    let b = bare(datos, nombre);
    let refspec = format!("refs/heads/{rama}:refs/heads/{rama}");
    git(datos, &["-C", &b, "fetch", "-q", "--no-tags", &trabajo(datos, nombre), &refspec], None)
        .await
        .map_err(|e| if e.contains("non-fast-forward") || e.contains("rejected") { "La rama del agente no sigue a la de Crewdeck: pide al agente que haga git pull y vuelva a intentarlo".into() } else { e })?;
    if !remoto {
        return Ok(format!("Rama «{rama}» guardada en el repositorio local"));
    }
    let tk = leer_token(datos, id).ok_or("Este repositorio no tiene token: añádelo para poder subir")?;
    git(datos, &["-C", &b, "push", "-q", "origin", &refspec], Some((&tk.0, &tk.1)))
        .await
        .map_err(|e| if e.contains("rejected") || e.contains("non-fast-forward") { "El servidor tiene cambios nuevos: pulsa Traer, pide al agente git pull y vuelve a subir".into() } else { e })?;
    Ok(format!("Rama «{rama}» subida"))
}

/// Despliegues (X5): commit de una rama o etiqueta en el bare.
pub async fn commit_de(datos: &Path, nombre: &str, refe: &str) -> Result<String, String> {
    git(datos, &["-C", &bare(datos, nombre), "rev-parse", "--verify", "-q", &format!("{refe}^{{commit}}")], None).await.map_err(|_| format!("No existe «{refe}» en el repositorio"))
}

/// Lo que, si cambia, puede cambiar qué se ejecuta y con qué permisos al desplegar (segunda auditoría): enlaces
/// simbólicos, composes, Dockerfiles, `.env` y, con `todo`, el árbol entero (recetas con una orden propia, que puede
/// ejecutar cualquier script del repositorio). Devuelve las entradas de `git ls-tree` que cuentan, ordenadas.
pub async fn sensible(datos: &Path, nombre: &str, commit: &str, todo: bool) -> Result<Vec<String>, String> {
    let s = git(datos, &["-C", &bare(datos, nombre), "ls-tree", "-r", "--full-tree", commit], None).await?;
    let mut v: Vec<String> = s.lines().filter(|l| todo || es_sensible(l)).map(str::to_string).collect();
    v.sort();
    Ok(v)
}

/// Una línea de `git ls-tree -r` («modo tipo id\truta»): ¿cuenta para `sensible`?
pub fn es_sensible(linea: &str) -> bool {
    let Some((meta, ruta)) = linea.split_once('\t') else { return true };
    if meta.starts_with("120000") || meta.starts_with("160000") {
        return true; // enlaces simbólicos y submódulos
    }
    let n = ruta.rsplit('/').next().unwrap_or(ruta).to_ascii_lowercase();
    n.starts_with("compose") && (n.ends_with(".yml") || n.ends_with(".yaml"))
        || n.starts_with("docker-compose")
        || n.starts_with("dockerfile")
        || n.starts_with("containerfile")
        || n.ends_with(".dockerfile")
        || n.starts_with(".env")
        || n.ends_with(".env")
        || n == ".dockerignore"
}

/// Mayor número de las etiquetas vN del repositorio (0 si no hay).
pub async fn ultima_version(datos: &Path, nombre: &str) -> u32 {
    git(datos, &["-C", &bare(datos, nombre), "tag", "-l", "v*"], None).await.unwrap_or_default().lines().filter_map(|t| t.trim().strip_prefix('v')?.parse::<u32>().ok()).max().unwrap_or(0)
}

/// Los archivos de un commit en una carpeta (sin .git), con git y un índice propio (el servicio no deja usar tar).
pub async fn exportar(datos: &Path, nombre: &str, commit: &str, destino: &Path) -> Result<(), String> {
    let indice = destino.with_extension("indice");
    let b = bare(datos, nombre);
    let o = Command::new("sh")
        .arg("-c")
        .arg("GIT_INDEX_FILE=\"$3\" git --git-dir=\"$1\" read-tree \"$2\" && GIT_INDEX_FILE=\"$3\" git --git-dir=\"$1\" --work-tree=\"$4\" checkout-index -a -f")
        .arg("sh").arg(&b).arg(commit).arg(&indice).arg(destino)
        .env("HOME", datos.join("git-hogar"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&indice);
    if o.status.success() { Ok(()) } else { Err(format!("no se pudo sacar el commit: {}", String::from_utf8_lossy(&o.stderr).trim())) }
}

/// Etiqueta vN anotada y, si hay remoto con token, la sube. → si se subió.
pub async fn etiquetar(datos: &Path, id: i64, nombre: &str, version: u32, commit: &str, mensaje: &str) -> Result<bool, String> {
    let b = bare(datos, nombre);
    let t = format!("v{version}");
    git(datos, &["-C", &b, "tag", "-a", &t, commit, "-m", mensaje], None).await?;
    let remoto = git(datos, &["-C", &b, "remote", "get-url", "origin"], None).await.is_ok();
    match (remoto, leer_token(datos, id)) {
        (true, Some(tk)) => git(datos, &["-C", &b, "push", "-q", "origin", &format!("refs/tags/{t}")], Some((&tk.0, &tk.1))).await.map(|_| true),
        _ => Ok(false),
    }
}

pub async fn ultimos_commits(datos: &Path, nombre: &str) -> Vec<serde_json::Value> {
    git(datos, &["-C", &bare(datos, nombre), "log", "--all", "-n", "10", "--format=%h%x1f%ct%x1f%an%x1f%s"], None)
        .await
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut p = l.split('\u{1f}');
            Some(serde_json::json!({ "id": p.next()?, "momento": p.next()?.parse::<i64>().ok()?, "autor": p.next()?, "mensaje": p.next()? }))
        })
        .collect()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn ramas() {
        for r in ["main", "pixel/chat", "v1.2", "arreglo_x-2"] {
            assert!(rama_valida(r), "{r}");
        }
        for r in ["", "-x", "--upload-pack=x", "a..b", "/a", "a/", "a//b", "x.lock", "a b", "a;b", "rama$(id)"] {
            assert!(!rama_valida(r), "{r}");
        }
    }

    #[test]
    fn direcciones() {
        assert!(url_valida("https://github.com/casa/repo.git"));
        assert!(url_valida("https://github.com/AxelFMoreno/crewdeck.git"));
        for u in ["git@github.com:casa/repo.git", "https://usuario:token@github.com/x", "https://x@host/r", "file:///etc", "ext::sh -c id", "https://", "https://host/a b"] {
            assert!(!url_valida(u), "{u}");
        }
    }

    #[test]
    fn rutas_de_memoria() {
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-{}", std::process::id()));
        std::fs::create_dir_all(dir_memoria(&d).join("proyectos")).unwrap();
        assert!(ruta_memoria(&d, "proyectos/x.md").is_ok());
        assert!(ruta_memoria(&d, "/pendientes.md").is_ok());
        for r in ["../crewdeck.db", "proyectos/../../x.md", ".git/config", "x.sh", "proyectos/.oculto.md", "", "a//b.md"] {
            assert!(ruta_memoria(&d, r).is_err(), "{r}");
        }
        std::os::unix::fs::symlink("/etc/hostname", dir_memoria(&d).join("enlace.md")).unwrap();
        assert!(ruta_memoria(&d, "enlace.md").is_err());
        std::os::unix::fs::symlink("/etc", dir_memoria(&d).join("dir")).unwrap();
        assert!(ruta_memoria(&d, "dir/x.md").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pendientes() {
        let d = std::env::temp_dir().join(format!("crewdeck-pend-{}", std::process::id()));
        std::fs::create_dir_all(dir_memoria(&d)).unwrap();
        std::fs::write(
            dir_memoria(&d).join("pendientes.md"),
            "# P\n- [ ] 2026-12-10 | A | viejo | f\n- [ ] 2026-12-17 | B | mañana | f\n- [ ] 2027-01-30 | C | lejos | f\n- [x] 2026-12-10 | D | hecho | f\n- [ ] sin fecha\n",
        )
        .unwrap();
        let v = pendientes_proximos(&d, "2026-12-16", "2026-12-19");
        assert_eq!(v, vec!["[vencido] 2026-12-10 | A | viejo | f".to_string(), "2026-12-17 | B | mañana | f".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
