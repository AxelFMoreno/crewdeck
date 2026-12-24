//! Secretos que viven en la base de datos (crewdeck.db, fuera de la bóveda): los códigos TOTP de los usuarios
//! (`usuarios.totp_secreto` y `totp_pendiente`), la clave de los equipos con agente (`equipos.clave_vig`) y el enlace
//! con la sede central (ajuste `sede_central`). Van cifrados con una llave que está en la bóveda (`secretos/llave-bd`):
//! con el TPM, quien se lleva el disco no los lee (segunda auditoría, ALTA 7).
//!
//! Formato: `cd1:` + nonce (12 bytes) + texto cifrado con ChaCha20-Poly1305, en hexadecimal. Lo que no empieza por
//! `cd1:` es de antes y se lee tal cual (y `migrar` lo cifra al arrancar).
//!
//! Con la bóveda bloqueada no hay llave: los TOTP no se pueden comprobar (se abre con `sudo crewdeck secretos abrir`
//! o entra otro administrador sin código) y lo que usa esas claves espera, como el resto de los secretos.

use chacha20poly1305::aead::Aead;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use rand::RngCore;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const PREFIJO: &str = "cd1:";

static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static LLAVE: Mutex<Option<[u8; 32]>> = Mutex::new(None);

/// Al abrir la base de datos: dónde está la carpeta de secretos.
pub fn iniciar(datos: &Path) {
    let d = datos.join("secretos");
    // En el teléfono (Lite) no hay bóveda ni instalador que cree la carpeta: sin ella no habría llave y nada que se
    // guarde cifrado (p. ej. la clave del agente de equipo al vincularse consigo mismo) se podría guardar. Lo protege el
    // aislamiento de apps y el cifrado de Android.
    if crate::plataforma::es_android() && !d.exists() {
        use std::os::unix::fs::DirBuilderExt;
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&d);
    }
    *DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(d);
}

fn ruta() -> Option<PathBuf> {
    DIR.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|d| d.join("llave-bd"))
}

/// La llave (la crea la primera vez, si la bóveda está abierta). None: bóveda bloqueada o sin carpeta de secretos.
fn llave() -> Option<[u8; 32]> {
    let mut g = LLAVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = *g {
        return Some(k);
    }
    let Some(p) = ruta() else {
        // En las pruebas unitarias no hay bóveda: una llave fija.
        return if cfg!(test) { Some([3u8; 32]) } else { None };
    };
    if cfg!(test) && !p.parent().is_some_and(|d| d.is_dir()) {
        return Some([3u8; 32]);
    }
    let k = match std::fs::read_to_string(&p) {
        Ok(t) => hex::decode(t.trim()).ok()?.try_into().ok()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Solo si la carpeta de secretos existe y se puede escribir (con la bóveda bloqueada, su punto de montaje
            // es de root y sin permisos: no se crea una llave nueva debajo).
            let d = p.parent()?;
            if !d.is_dir() || crate::seguridad::bloqueado() {
                return None;
            }
            let mut k = [0u8; 32];
            rand::rngs::OsRng.fill_bytes(&mut k);
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p).ok()?;
            f.write_all(hex::encode(k).as_bytes()).ok()?;
            f.sync_all().ok()?;
            k
        }
        Err(_) => return None,
    };
    *g = Some(k);
    Some(k)
}

pub fn es_cifrado(v: &str) -> bool {
    v.starts_with(PREFIJO)
}

fn sellar_con(k: &[u8; 32], texto: &str) -> String {
    let mut n = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut n);
    let c = ChaCha20Poly1305::new(k.into()).encrypt((&n).into(), texto.as_bytes()).unwrap_or_default();
    format!("{PREFIJO}{}{}", hex::encode(n), hex::encode(c))
}

fn abrir_con(k: &[u8; 32], v: &str) -> Option<String> {
    let b = hex::decode(v.strip_prefix(PREFIJO)?).ok()?;
    if b.len() < 12 + 16 {
        return None;
    }
    let (n, c) = b.split_at(12);
    let p = ChaCha20Poly1305::new(k.into()).decrypt(n.into(), c).ok()?;
    String::from_utf8(p).ok()
}

/// Cifra un valor para guardarlo. Err si la bóveda está bloqueada (no se guarda nada en claro).
pub fn sellar(texto: &str) -> Result<String, String> {
    let k = llave().ok_or("Los secretos están bloqueados: ábrelos primero (PIN o clave de recuperación)")?;
    Ok(sellar_con(&k, texto))
}

/// Descifra un valor guardado (los de antes, sin cifrar, se devuelven tal cual). None: bloqueada o dañado.
pub fn abrir(v: &str) -> Option<String> {
    if !es_cifrado(v) {
        return Some(v.to_string());
    }
    abrir_con(&llave()?, v)
}

/// Cifra lo que quede en claro (bases de datos de antes de este cambio y restauraciones). Con `secure_delete` y un
/// VACUUM, los valores viejos no se quedan en páginas libres del archivo. Devuelve cuántos cifró.
pub fn migrar(c: &rusqlite::Connection) -> usize {
    let Some(k) = llave() else { return 0 };
    let mut n = 0;
    let mut filas: Vec<(String, i64, String)> = vec![];
    for (tabla, col) in [("usuarios", "totp_secreto"), ("usuarios", "totp_pendiente"), ("equipos", "clave_vig")] {
        let q = format!("SELECT id, {col} FROM {tabla} WHERE {col} IS NOT NULL AND {col} NOT LIKE 'cd1:%'");
        if let Ok(mut st) = c.prepare(&q) {
            if let Ok(it) = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
                for (id, v) in it.flatten() {
                    filas.push((format!("UPDATE {tabla} SET {col}=?1 WHERE id=?2"), id, v));
                }
            }
        }
    }
    for (q, id, mut v) in filas {
        if c.execute(&q, rusqlite::params![sellar_con(&k, &v), id]).is_ok() {
            n += 1;
        }
        crate::recuperacion::borrar_texto(&mut v);
    }
    if let Ok(mut v) = c.query_row("SELECT valor FROM ajustes WHERE clave='sede_central'", [], |r| r.get::<_, String>(0)) {
        if !es_cifrado(&v) && c.execute("UPDATE ajustes SET valor=?1 WHERE clave='sede_central'", [sellar_con(&k, &v)]).is_ok() {
            n += 1;
        }
        crate::recuperacion::borrar_texto(&mut v);
    }
    if n > 0 {
        let _ = c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);");
    }
    n
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn cifra_y_descifra() {
        let k = [7u8; 32];
        let s = sellar_con(&k, "JBSWY3DPEHPK3PXP");
        assert!(es_cifrado(&s) && !s.contains("JBSWY3DPEHPK3PXP"));
        assert_eq!(abrir_con(&k, &s).as_deref(), Some("JBSWY3DPEHPK3PXP"));
        assert!(abrir_con(&[8u8; 32], &s).is_none());
        let mut m = s.clone().into_bytes();
        let i = m.len() - 3;
        m[i] = if m[i] == b'0' { b'1' } else { b'0' };
        assert!(abrir_con(&k, std::str::from_utf8(&m).unwrap()).is_none());
    }

    #[test]
    fn la_base_de_datos_no_guarda_el_totp_en_claro() {
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-columnas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("secretos")).unwrap();
        let b = crate::datos::Datos::abrir(&d).unwrap();
        let id = b.crear_usuario("ana", "x", "administrador").unwrap();
        b.totp_pendiente(id, "JBSWY3DPEHPK3PXP").unwrap();
        b.totp_activar(id, 1).unwrap();
        assert_eq!(b.totp(id).and_then(|t| t.0).as_deref(), Some("JBSWY3DPEHPK3PXP"));
        drop(b);
        let crudo = std::fs::read(d.join("crewdeck.db")).unwrap();
        let wal = std::fs::read(d.join("crewdeck.db-wal")).unwrap_or_default();
        assert!(!crudo.windows(16).chain(wal.windows(16)).any(|w| w == b"JBSWY3DPEHPK3PXP"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
