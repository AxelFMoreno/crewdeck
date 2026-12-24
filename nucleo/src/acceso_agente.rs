//! Iniciar sesión en la cuenta de un agente desde la web (encargo 62), sin terminal.
//! Crewdeck ejecuta `claude setup-token` dentro del contenedor del agente, enseña el enlace, recibe el código que da
//! Claude y guarda el token en el contenedor. El token nunca sale por la API ni se escribe en el registro.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CADUCA: Duration = Duration::from_secs(15 * 60);
const COLS: u16 = 1000;
const FILAS: u16 = 50;
/// Tope del cursor virtual (Claude Code no usa tantas filas; evita crecer sin límite).
const MAX_FILA: usize = 2000;

/// Pantalla mínima: Claude Code solo reescribe las letras que cambian, así que leer la salida seguida podría dar un token incompleto.
#[derive(Default)]
struct Pantalla {
    filas: Vec<Vec<char>>,
    f: usize,
    c: usize,
    /// Enlaces OSC 8, que llegan enteros.
    enlaces: Vec<String>,
    pendiente: Vec<u8>,
}

impl Pantalla {
    fn fila(&mut self) -> &mut Vec<char> {
        while self.filas.len() <= self.f {
            self.filas.push(vec![]);
        }
        &mut self.filas[self.f]
    }

    fn poner(&mut self, x: char) {
        let c = self.c;
        let l = self.fila();
        while l.len() <= c {
            l.push(' ');
        }
        l[c] = x;
        self.c = (c + 1).min(COLS as usize);
    }

    fn comer(&mut self, b: &[u8]) {
        self.pendiente.extend_from_slice(b);
        let d = std::mem::take(&mut self.pendiente);
        let mut i = 0;
        while i < d.len() {
            match d[i] {
                0x1b => match self.escape(&d[i..]) {
                    Some(n) => i += n,
                    // Secuencia a medias: se espera el resto (con un tope por si nunca llega).
                    None if d.len() - i < 8192 => break,
                    None => i += 1,
                },
                b'\r' => {
                    self.c = 0;
                    i += 1
                }
                b'\n' => {
                    self.f = (self.f + 1).min(MAX_FILA);
                    i += 1
                }
                8 => {
                    self.c = self.c.saturating_sub(1);
                    i += 1
                }
                x if x < 32 || x == 127 => i += 1,
                x => {
                    let n = if x < 0x80 { 1 } else if x >= 0xf0 { 4 } else if x >= 0xe0 { 3 } else { 2 };
                    if i + n > d.len() {
                        break;
                    }
                    self.poner(std::str::from_utf8(&d[i..i + n]).ok().and_then(|s| s.chars().next()).unwrap_or('?'));
                    i += n;
                }
            }
        }
        self.pendiente = d[i..].to_vec();
    }

    /// Devuelve cuántos bytes ocupa la secuencia; None si aún no está entera.
    fn escape(&mut self, d: &[u8]) -> Option<usize> {
        match *d.get(1)? {
            b'[' => {
                let fin = 2 + d[2..].iter().position(|b| (0x40..=0x7e).contains(b))?;
                let arg = String::from_utf8_lossy(&d[2..fin]).to_string();
                let n = |k: usize, def: usize| arg.split(';').nth(k).and_then(|x| x.parse::<usize>().ok()).unwrap_or(def).min(MAX_FILA);
                let (uno, dos) = (n(0, 1).max(1), n(1, 1).max(1));
                match d[fin] {
                    b'A' => self.f = self.f.saturating_sub(uno),
                    b'B' => self.f = (self.f + uno).min(MAX_FILA),
                    b'C' => self.c = (self.c + uno).min(COLS as usize),
                    b'D' => self.c = self.c.saturating_sub(uno),
                    b'G' => self.c = (uno - 1).min(COLS as usize),
                    b'H' => {
                        self.f = uno - 1;
                        self.c = (dos - 1).min(COLS as usize)
                    }
                    b'K' => {
                        let c = self.c;
                        let l = self.fila();
                        match n(0, 0) {
                            0 => l.truncate(c),
                            2 => l.clear(),
                            _ => l.iter_mut().take(c + 1).for_each(|x| *x = ' '),
                        }
                    }
                    b'J' if n(0, 0) >= 2 => self.filas.clear(),
                    b'J' => {
                        let (f, c) = (self.f, self.c);
                        self.fila().truncate(c);
                        self.filas.truncate(f + 1)
                    }
                    _ => {}
                }
                Some(fin + 1)
            }
            b']' => {
                let (fin, largo) = (2..d.len()).find_map(|i| {
                    if d[i] == 7 {
                        Some((i, 1))
                    } else if d[i] == 0x1b && d.get(i + 1) == Some(&b'\\') {
                        Some((i, 2))
                    } else {
                        None
                    }
                })?;
                let t = String::from_utf8_lossy(&d[2..fin]).to_string();
                if let Some((_, u)) = t.strip_prefix("8;").and_then(|r| r.split_once(';')).filter(|x| !x.1.is_empty()) {
                    self.enlaces.push(u.to_string());
                }
                Some(fin + largo)
            }
            b'(' | b')' => d.get(2).map(|_| 3),
            _ => Some(2),
        }
    }

    fn texto(&self) -> String {
        self.filas.iter().map(|l| l.iter().collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    fn enlace(&self) -> Option<String> {
        self.enlaces.iter().rev().find(|u| enlace_valido(u)).cloned()
    }

    fn token(&self) -> Option<String> {
        let t = self.texto();
        let i = t.rfind("sk-ant-oat")?;
        let x: String = t[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        (60..=400).contains(&x.len()).then_some(x)
    }

    fn fallo(&self) -> bool {
        let t = self.texto();
        t.contains("OAuth error") || t.contains("Invalid code")
    }
}

/// Solo páginas de Claude: es un enlace que la persona va a abrir y donde pondrá su cuenta.
fn enlace_valido(u: &str) -> bool {
    let Some(r) = u.strip_prefix("https://") else { return false };
    let host = r.split(['/', '?', '#']).next().unwrap_or("");
    ["claude.ai", "claude.com", "platform.claude.com", "console.anthropic.com"].contains(&host)
        && r.contains("oauth")
        && u.len() < 2000
        && u.chars().all(|c| c.is_ascii_graphic() && !"\"'<>\\".contains(c))
}

struct Sesion {
    pantalla: Mutex<Pantalla>,
    escribir: Mutex<std::fs::File>,
    hijo: Mutex<std::process::Child>,
    empezo: Instant,
}

impl Sesion {
    fn mirar<T>(&self, f: impl FnOnce(&Pantalla) -> T) -> T {
        f(&self.pantalla.lock().unwrap_or_else(|x| x.into_inner()))
    }

    fn mandar(&self, b: &[u8]) -> Result<(), String> {
        self.escribir.lock().unwrap_or_else(|x| x.into_inner()).write_all(b).map_err(|_| "El inicio de sesión se cerró. Empieza otra vez.".to_string())
    }

    fn vivo(&self) -> bool {
        matches!(self.hijo.lock().unwrap_or_else(|x| x.into_inner()).try_wait(), Ok(None))
    }

    fn cerrar(&self) {
        // Ctrl+C dentro del contenedor: matar solo el cliente de docker dejaría el proceso vivo allí.
        for _ in 0..2 {
            let _ = self.mandar(b"\x03");
            std::thread::sleep(Duration::from_millis(200));
        }
        let mut h = self.hijo.lock().unwrap_or_else(|x| x.into_inner());
        let _ = h.kill();
        let _ = h.wait();
    }
}

static SESIONES: Mutex<Option<HashMap<i64, Arc<Sesion>>>> = Mutex::new(None);

fn con<X>(f: impl FnOnce(&mut HashMap<i64, Arc<Sesion>>) -> X) -> X {
    f(SESIONES.lock().unwrap_or_else(|x| x.into_inner()).get_or_insert_with(HashMap::new))
}

async fn cerrar_sesion(s: Arc<Sesion>) {
    let _ = tokio::task::spawn_blocking(move || s.cerrar()).await;
}

pub async fn cancelar(id: i64) {
    let s = con(|m| m.remove(&id));
    if let Some(s) = s {
        cerrar_sesion(s).await;
    }
}

/// Empieza el inicio de sesión y devuelve el enlace que hay que abrir.
pub async fn empezar(id: i64, contenedor: &str) -> Result<String, String> {
    let s = lanzar(id, contenedor, &["claude", "setup-token"]).await?;
    for _ in 0..180 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some(u) = s.mirar(|p| p.enlace()) {
            return Ok(u);
        }
        if !s.vivo() {
            break;
        }
    }
    cancelar(id).await;
    Err("Claude no dio el enlace para iniciar sesión. Comprueba que el servidor tiene internet y vuelve a intentarlo.".into())
}

/// Lanza `orden` en un PTY dentro del contenedor y la deja como la sesión de inicio de sesión del agente.
async fn lanzar(id: i64, contenedor: &str, orden: &[&str]) -> Result<Arc<Sesion>, String> {
    cancelar(id).await;
    let mut prog: Vec<String> = ["docker", "exec", "-it", "-e", "TERM=xterm-256color", "-e", "BROWSER=/bin/false", contenedor, "timeout", "--foreground", "900"].map(String::from).to_vec();
    prog.extend(orden.iter().map(|x| x.to_string()));
    let (hijo, amo) = crate::terminal::lanzar(&prog, vec![], COLS, FILAS)?;
    let mut leer = std::fs::File::from(amo.try_clone().map_err(|e| e.to_string())?);
    let s = Arc::new(Sesion { pantalla: Mutex::default(), escribir: Mutex::new(std::fs::File::from(amo)), hijo: Mutex::new(hijo), empezo: Instant::now() });
    let otra = con(|m| m.insert(id, s.clone()));
    if let Some(otra) = otra {
        cerrar_sesion(otra).await;
    }
    let debil = Arc::downgrade(&s);
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        while let Ok(n) = leer.read(&mut buf) {
            let Some(s) = debil.upgrade().filter(|_| n > 0) else { break };
            s.pantalla.lock().unwrap_or_else(|x| x.into_inner()).comer(&buf[..n]);
        }
    });
    // Si nadie lo termina, se cierra solo.
    let debil = Arc::downgrade(&s);
    tokio::spawn(async move {
        tokio::time::sleep(CADUCA).await;
        let Some(s) = debil.upgrade() else { return };
        let mia = con(|m| {
            let mia = m.get(&id).is_some_and(|x| Arc::ptr_eq(x, &s));
            if mia {
                m.remove(&id);
            }
            mia
        });
        if mia {
            cerrar_sesion(s).await;
        }
    });
    Ok(s)
}

/// Encargo 63: inicio de sesión con la cuenta de otro motor (Gemini: enlace y código que se pega de vuelta;
/// Codex: enlace y código que se escribe en la página de OpenAI). → {enlace, codigo?, pegar_codigo}
pub async fn empezar_motor(id: i64, contenedor: &str, tipo: &str) -> Result<serde_json::Value, String> {
    let m = crate::motores::de(tipo).ok_or("Este agente no tiene inicio de sesión con cuenta")?;
    let orden = crate::motores::orden_cuenta(tipo).ok_or("Este agente no tiene inicio de sesión con cuenta")?;
    let s = lanzar(id, contenedor, &orden).await?;
    for _ in 0..180 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let t = s.mirar(|p| p.texto());
        if crate::motores::fallo_cuenta(&t) {
            break;
        }
        let codigo = crate::motores::codigo_dispositivo(&t);
        if let Some(u) = crate::motores::enlace_de(tipo, &t).filter(|_| m.pegar_codigo || codigo.is_some()) {
            return Ok(serde_json::json!({ "enlace": u, "codigo": if m.pegar_codigo { None } else { codigo }, "pegar_codigo": m.pegar_codigo }));
        }
        if !s.vivo() {
            break;
        }
    }
    let t = s.mirar(|p| p.texto());
    cancelar(id).await;
    if t.to_lowercase().contains("device code login is not enabled") || t.to_lowercase().contains("not enabled") {
        return Err("Tu cuenta de ChatGPT no tiene activado el inicio con código de dispositivo: actívalo en ChatGPT → Ajustes → Seguridad y vuelve a intentarlo, o usa una clave de API.".into());
    }
    Err(format!("{} no dio el enlace para iniciar sesión. Comprueba que el servidor tiene internet y vuelve a intentarlo.", m.nombre))
}

/// ¿Cómo va el inicio de sesión de un motor? → (sigue en marcha, falló)
pub fn estado_motor(id: i64) -> Option<(bool, bool)> {
    let s = con(|m| m.get(&id).cloned())?;
    Some((s.vivo(), s.mirar(|p| crate::motores::fallo_cuenta(&p.texto()))))
}

/// Gemini con cuenta de Google: pega el código del enlace y espera a que el CLI guarde la cuenta y termine.
pub async fn entregar_motor(id: i64, codigo: &str) -> Result<(), String> {
    let codigo = codigo.trim();
    if codigo.len() < 8 || codigo.len() > 1000 || !codigo.chars().all(|c| c.is_ascii_graphic()) {
        return Err("Ese código no parece válido: cópialo entero de la página de Google.".into());
    }
    let s = con(|m| m.remove(&id)).filter(|s| s.empezo.elapsed() < CADUCA).ok_or("El inicio de sesión caducó. Pide un enlace nuevo.")?;
    let r = async {
        s.mandar(codigo.as_bytes())?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        s.mandar(b"\r")?;
        for _ in 0..240 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if s.mirar(|p| crate::motores::fallo_cuenta(&p.texto())) {
                return Err("Google no aceptó ese código: puede estar incompleto o haber caducado. Pide un enlace nuevo.".to_string());
            }
            if !s.vivo() {
                let ok = s.hijo.lock().unwrap_or_else(|x| x.into_inner()).try_wait().ok().flatten().is_some_and(|e| e.success());
                return if ok { Ok(()) } else { Err("No se pudo terminar el inicio de sesión. Pide un enlace nuevo.".to_string()) };
            }
        }
        Err("El inicio de sesión no terminó a tiempo. Pide un enlace nuevo.".to_string())
    }
    .await;
    cerrar_sesion(s).await;
    r
}

/// Entrega el código y devuelve el token (para guardarlo en el contenedor, nunca para enseñarlo).
pub async fn terminar(id: i64, codigo: &str) -> Result<String, String> {
    let codigo = codigo.trim();
    if codigo.len() < 8 || codigo.len() > 1000 || !codigo.chars().all(|c| c.is_ascii_graphic()) {
        return Err("Ese código no parece válido: cópialo entero de la página de Claude.".into());
    }
    // Un código solo vale una vez: la sesión se retira ya, acabe como acabe.
    let s = con(|m| m.remove(&id)).filter(|s| s.empezo.elapsed() < CADUCA).ok_or("El inicio de sesión caducó. Pide un enlace nuevo.")?;
    let r = entregar(&s, codigo).await;
    cerrar_sesion(s).await;
    r
}

async fn entregar(s: &Sesion, codigo: &str) -> Result<String, String> {
    s.mandar(codigo.as_bytes())?;
    // El Enter aparte: junto al texto, Claude Code lo toma como parte de lo pegado.
    tokio::time::sleep(Duration::from_millis(500)).await;
    s.mandar(b"\r")?;
    let mut antes: Option<String> = None;
    for _ in 0..120 {
        let vivo = s.vivo();
        tokio::time::sleep(Duration::from_millis(500)).await;
        let t = s.mirar(|p| p.token());
        match t {
            // Dos lecturas iguales (o el programa ya acabó): terminó de escribirse.
            Some(t) if !vivo || antes.as_ref() == Some(&t) => return Ok(t),
            None if s.mirar(|p| p.fallo()) => return Err("Claude no aceptó ese código: puede estar incompleto o haber caducado. Pide un enlace nuevo.".into()),
            None if !vivo => break,
            t => antes = t,
        }
    }
    Err("Claude no terminó el inicio de sesión. Pide un enlace nuevo e inténtalo otra vez.".into())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn enlace_entero_y_solo_de_claude() {
        let mut p = Pantalla::default();
        // Partido por la mitad de una secuencia, como llega de verdad.
        p.comer(b"\x1b[2GUse the URL\r\n\x1b]8;id=1;https://claude.ai/oauth/auth");
        assert!(p.enlace().is_none());
        p.comer(b"orize?code=true&x=1\x07https://claude.ai/oauth/aut\x1b]8;;\x07");
        assert_eq!(p.enlace().as_deref(), Some("https://claude.ai/oauth/authorize?code=true&x=1"));
        for malo in ["http://claude.ai/oauth", "https://claude.ai.malo.com/oauth", "https://malo.com/claude.ai/oauth", "javascript:alert(1)"] {
            assert!(!enlace_valido(malo), "{malo}");
        }
    }

    #[test]
    fn token_con_letras_reaprovechadas() {
        let t = format!("sk-ant-oat01-{}", "aB3_-".repeat(18));
        let mut p = Pantalla::default();
        // La línea ya tenía «sk-ant»: solo se escribe el resto, saltando con el cursor.
        p.comer(b"\r\n sk-ant viejo\r\x1b[1A\x1b[1B\x1b[8G");
        p.comer(&t.as_bytes()[6..]);
        p.comer(b"\r\n\r\n Store this token securely");
        assert_eq!(p.token(), Some(t));
        assert!(!p.fallo());
    }

    #[test]
    fn codigo_rechazado() {
        let mut p = Pantalla::default();
        p.comer(b"Finishing\r\x1b[2KOAuth error: That code wasn't accepted.");
        assert!(p.token().is_none() && p.fallo());
    }
}
