//! Clave de recuperación de 24 palabras (TPM opcional, DISENO §6.2). Son 256 bits al azar escritos con la lista oficial
//! en español de BIP39 (2048 palabras, `recursos/bip39-es.txt`, MIT) y 8 bits de suma de control (SHA-256), igual que
//! BIP39. De las palabras sale una clave (HMAC-SHA256) que envuelve la llave maestra de la bóveda con XChaCha20-Poly1305.
//! Crewdeck nunca guarda las palabras: solo el sobre (la llave maestra cifrada con ellas).

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const LISTA: &str = include_str!("../recursos/bip39-es.txt");
const CONTEXTO: &[u8] = b"crewdeck-recuperacion-v1";
const AAD: &[u8] = b"crewdeck-boveda-llave-maestra-v1";

/// La lista oficial viene descompuesta (NFKD: «c» + U+0303 para la «ñ»…). Para enseñarla se recompone lo que usa el
/// español (á é í ó ú ü ñ), como se escribe a mano.
fn componer(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let junto = match (out.chars().last(), c) {
            (Some(b), '\u{301}') => match b { 'a' => Some('á'), 'e' => Some('é'), 'i' => Some('í'), 'o' => Some('ó'), 'u' => Some('ú'), _ => None },
            (Some('u'), '\u{308}') => Some('ü'),
            (Some('n'), '\u{303}') => Some('ñ'),
            _ => None,
        };
        match junto {
            Some(j) => {
                out.pop();
                out.push(j);
            }
            None => out.push(c),
        }
    }
    out
}

fn lista() -> &'static [&'static str] {
    static L: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    L.get_or_init(|| LISTA.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| &*Box::leak(componer(l).into_boxed_str())).collect())
}

/// Sin tildes y en minúsculas: «Ábaco» → «abaco». La lista española de BIP39 sigue siendo única así (y con las 4
/// primeras letras), por eso se acepta escribirla sin tildes.
pub fn sin_tildes(s: &str) -> String {
    s.chars()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            x => x,
        })
        .collect()
}

pub fn entropia_nueva() -> [u8; 32] {
    let mut e = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut e);
    e
}

/// 256 bits + 8 de suma = 264 bits = 24 palabras de 11 bits.
pub fn a_palabras(e: &[u8; 32]) -> Vec<&'static str> {
    let suma = Sha256::digest(e)[0];
    let mut bits: Vec<bool> = Vec::with_capacity(264);
    for b in e.iter().chain(std::iter::once(&suma)) {
        for i in (0..8).rev() {
            bits.push((b >> i) & 1 == 1);
        }
    }
    bits.chunks(11).map(|c| lista()[c.iter().fold(0usize, |a, &b| (a << 1) | b as usize)]).collect()
}

/// Índice de una palabra escrita a mano: exacta (sin tildes) o por sus 4 primeras letras si no hay duda.
fn indice(p: &str) -> Option<usize> {
    let p = sin_tildes(p);
    if p.is_empty() {
        return None;
    }
    let l = lista();
    if let Some(i) = l.iter().position(|w| sin_tildes(w) == p) {
        return Some(i);
    }
    if p.chars().count() >= 4 {
        let pre: String = p.chars().take(4).collect();
        let v: Vec<usize> = l.iter().enumerate().filter(|(_, w)| sin_tildes(w).starts_with(&pre) && sin_tildes(w).starts_with(&p)).map(|(i, _)| i).collect();
        if v.len() == 1 {
            return Some(v[0]);
        }
    }
    None
}

/// Lee las 24 palabras (separadas por espacios, comas o saltos; admite números delante: «1. ábaco 2. …»).
pub fn de_palabras(texto: &str) -> Result<[u8; 32], String> {
    let palabras: Vec<&str> = texto.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == '.' || c == '-').filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit())).collect();
    if palabras.len() != 24 {
        return Err(format!("La clave tiene 24 palabras y escribiste {}", palabras.len()));
    }
    let mut bits: Vec<bool> = Vec::with_capacity(264);
    for (n, w) in palabras.iter().enumerate() {
        let i = indice(w).ok_or_else(|| format!("La palabra {} no está en la lista: revisa cómo la escribiste", n + 1))?;
        for k in (0..11).rev() {
            bits.push((i >> k) & 1 == 1);
        }
    }
    let mut e = [0u8; 32];
    for (i, b) in e.iter_mut().enumerate() {
        *b = bits[i * 8..i * 8 + 8].iter().fold(0u8, |a, &x| (a << 1) | x as u8);
    }
    let suma = bits[256..264].iter().fold(0u8, |a, &x| (a << 1) | x as u8);
    if Sha256::digest(e)[0] != suma {
        return Err("Las palabras no forman una clave válida (la suma de control no cuadra): revisa que estén todas y en orden".into());
    }
    Ok(e)
}

/// ¿La palabra escrita es la de esa posición? (para la confirmación de 3 palabras al azar).
pub fn misma_palabra(escrita: &str, correcta: &str) -> bool {
    indice(escrita).is_some_and(|i| lista()[i] == correcta)
}

fn clave_de(e: &[u8; 32]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(e).expect("hmac");
    m.update(CONTEXTO);
    m.finalize().into_bytes().into()
}

/// Sobre con la llave maestra cifrada con la clave de las palabras. Lleva la huella de la llave para comprobar al abrir.
pub fn envolver(llave: &[u8; 32], e: &[u8; 32]) -> Value {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let mut nonce = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let c = XChaCha20Poly1305::new((&clave_de(e)).into());
    let sobre = c.encrypt(XNonce::from_slice(&nonce), Payload { msg: llave, aad: AAD }).expect("cifrar");
    json!({ "v": 1, "alg": "xchacha20poly1305", "nonce": b64.encode(nonce), "sobre": b64.encode(sobre), "huella": huella(llave) })
}

pub fn desenvolver(s: &Value, e: &[u8; 32]) -> Result<[u8; 32], String> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD;
    let nonce = b64.decode(s["nonce"].as_str().unwrap_or("")).map_err(|_| "Sobre dañado".to_string())?;
    let sobre = b64.decode(s["sobre"].as_str().unwrap_or("")).map_err(|_| "Sobre dañado".to_string())?;
    if nonce.len() != 24 {
        return Err("Sobre dañado".into());
    }
    let c = XChaCha20Poly1305::new((&clave_de(e)).into());
    let llave = c.decrypt(XNonce::from_slice(&nonce), Payload { msg: &sobre, aad: AAD }).map_err(|_| "Esa no es la clave de recuperación de este servidor (o ya se cambió por otra)".to_string())?;
    let llave: [u8; 32] = llave.try_into().map_err(|_| "Sobre dañado".to_string())?;
    if s["huella"].as_str().is_some_and(|h| h != huella(&llave)) {
        return Err("Sobre dañado".into());
    }
    Ok(llave)
}

/// Huella corta (no secreta) de la llave maestra: dice si dos sobres abren lo mismo.
pub fn huella(llave: &[u8; 32]) -> String {
    hex::encode(&Sha256::digest([b"huella:".as_slice(), llave].concat())[..8])
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lista_oficial() {
        assert_eq!(lista().len(), 2048);
        assert_eq!(hex::encode(Sha256::digest(LISTA.as_bytes())), "46846a5a0139d1e3cb77293e521c2865f7bcdb82c44e8d0a06a2cd0ecba48c0b");
        let mut s: Vec<String> = lista().iter().map(|w| sin_tildes(w)).collect();
        s.sort();
        s.dedup();
        assert_eq!(s.len(), 2048, "única sin tildes");
        let mut p: Vec<String> = lista().iter().map(|w| sin_tildes(w).chars().take(4).collect()).collect();
        p.sort();
        p.dedup();
        assert_eq!(p.len(), 2048, "única por las 4 primeras letras");
    }

    #[test]
    fn vector_bip39() {
        // Entropía de ceros: «ábaco» ×23 + la palabra de la suma (igual que «abandon … art» en inglés).
        let p = a_palabras(&[0u8; 32]);
        assert_eq!(p.len(), 24);
        assert!(p[..23].iter().all(|w| *w == "ábaco"));
        // SHA-256 de 32 ceros empieza por 0x66: la última palabra es la 102 (en inglés, «art»).
        assert_eq!(p[23], lista()[0x66]);
        assert_eq!(de_palabras(&p.join(" ")).unwrap(), [0u8; 32]);
    }

    #[test]
    fn ida_y_vuelta() {
        for _ in 0..20 {
            let e = entropia_nueva();
            let p = a_palabras(&e);
            assert_eq!(de_palabras(&p.join(" ")).unwrap(), e);
            // Sin tildes, en mayúsculas, numeradas y con comas.
            let raro: String = p.iter().enumerate().map(|(i, w)| format!("{}. {}", i + 1, sin_tildes(w).to_uppercase())).collect::<Vec<_>>().join(", ");
            assert_eq!(de_palabras(&raro).unwrap(), e);
            // Solo las 4 primeras letras.
            let corto: String = p.iter().map(|w| sin_tildes(w).chars().take(4).collect::<String>()).collect::<Vec<_>>().join(" ");
            assert_eq!(de_palabras(&corto).unwrap(), e);
        }
    }

    #[test]
    fn suma_de_control() {
        // La suma es de 8 bits: 1 de cada 256 cambios pasa por casualidad (luego el sobre tampoco abre). Con 40
        // claves al azar, casi todas tienen que fallar.
        let mut fallan = 0;
        for _ in 0..40 {
            let mut p = a_palabras(&entropia_nueva());
            p.swap(3, 7);
            if p[3] == p[7] || de_palabras(&p.join(" ")).is_err() {
                fallan += 1;
            }
        }
        assert!(fallan >= 37, "solo fallaron {fallan} de 40");
        assert!(de_palabras("ábaco ábaco").is_err());
        assert!(de_palabras(&vec!["noexiste"; 24].join(" ")).is_err());
    }

    #[test]
    fn sobre() {
        let llave = entropia_nueva();
        let e = entropia_nueva();
        let s = envolver(&llave, &e);
        assert_eq!(desenvolver(&s, &e).unwrap(), llave);
        assert!(desenvolver(&s, &entropia_nueva()).is_err());
        assert!(misma_palabra("ABACO", "ábaco") && !misma_palabra("abeja", "ábaco"));
    }
}

/// Pone a cero unos bytes de forma que el compilador no se lo salte (llaves, palabras, tokens).
pub fn borrar(b: &mut [u8]) {
    for x in b.iter_mut() {
        unsafe { std::ptr::write_volatile(x, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Igual, con un texto (y lo deja vacío).
pub fn borrar_texto(s: &mut String) {
    let mut v = std::mem::take(s).into_bytes();
    borrar(&mut v);
}
