//! TOTP (RFC 6238): SHA-1, 6 dígitos, 30 s; compatible con Google Authenticator, Aegis, 2FAS…

use hmac::{Hmac, Mac};
use rand::RngCore;

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32(datos: &[u8]) -> String {
    let (mut s, mut buf, mut bits) = (String::new(), 0u32, 0);
    for &b in datos {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            s.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        s.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    s
}

pub fn de_base32(t: &str) -> Option<Vec<u8>> {
    let (mut v, mut buf, mut bits) = (vec![], 0u32, 0);
    for c in t.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let x = B32.iter().position(|&b| b as char == c.to_ascii_uppercase())? as u32;
        buf = (buf << 5) | x;
        bits += 5;
        if bits >= 8 {
            v.push((buf >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    Some(v)
}

pub fn nuevo_secreto() -> String {
    let mut b = [0u8; 20];
    rand::thread_rng().fill_bytes(&mut b);
    base32(&b)
}

fn codigo(secreto: &[u8], paso: u64) -> u32 {
    let mut m = Hmac::<sha1::Sha1>::new_from_slice(secreto).expect("hmac");
    m.update(&paso.to_be_bytes());
    let h = m.finalize().into_bytes();
    let o = (h[19] & 0xf) as usize;
    (u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]])) % 1_000_000
}

/// Comprueba el código (±1 paso de margen). Devuelve el paso usado, que debe ser mayor que `ultimo` (evita reutilizar un código).
pub fn verificar(secreto_b32: &str, dado: &str, ultimo: i64) -> Option<i64> {
    let dado: String = dado.chars().filter(|c| c.is_ascii_digit()).collect();
    let n: u32 = (dado.len() == 6).then(|| dado.parse().ok()).flatten()?;
    let s = de_base32(secreto_b32)?;
    let ahora = (crate::datos::ahora() / 30) as u64;
    [ahora.wrapping_sub(1), ahora, ahora + 1]
        .into_iter()
        .find(|&p| p as i64 > ultimo && codigo(&s, p) == n)
        .map(|p| p as i64)
}

/// El código de ahora (para las pruebas de quien comprueba códigos, como el portero).
#[cfg(test)]
pub(crate) fn codigo_de_ahora(secreto_b32: &str) -> String {
    format!("{:06}", codigo(&de_base32(secreto_b32).unwrap_or_default(), (crate::datos::ahora() / 30) as u64))
}

pub(crate) fn uri_cod(t: &str) -> String {
    t.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn uri(secreto: &str, usuario: &str, equipo: &str) -> String {
    let emisor = format!("Crewdeck ({equipo})");
    format!("otpauth://totp/{}:{}?secret={secreto}&issuer={}&algorithm=SHA1&digits=6&period=30", uri_cod(&emisor), uri_cod(usuario), uri_cod(&emisor))
}

pub fn qr_svg(texto: &str) -> String {
    qrcode::QrCode::new(texto.as_bytes())
        .map(|q| q.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).quiet_zone(true).build())
        .unwrap_or_default()
}

#[cfg(test)]
mod pruebas {
    use super::*;
    #[test]
    fn rfc6238() {
        // Vector de prueba del RFC 6238 (SHA-1, T=59 s → paso 1): 94287082 → 6 dígitos 287082
        assert_eq!(codigo(b"12345678901234567890", 1), 287082);
        assert_eq!(de_base32(&base32(b"hola mundo")).unwrap(), b"hola mundo");
    }
}
