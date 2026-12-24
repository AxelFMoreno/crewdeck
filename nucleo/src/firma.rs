//! Firmas de las tiendas de apps (auditoría 2026-12): Ed25519 en el formato de **minisign**, para que quien mantiene
//! una tienda pueda firmar con `minisign` o con `crewdeck tienda firmar` (DISENO §5.18).
//!
//! - Clave pública: el archivo `.pub` de minisign (o solo su línea en base64): `"Ed" ‖ id (8) ‖ clave (32)`.
//! - Firma (`.minisig`): `"ED" ‖ id ‖ firma(BLAKE2b-512(datos))` (o `"Ed"` sin el resumen previo, la de minisign
//!   antiguo), un comentario de confianza y la firma global de `firma ‖ comentario`. Se comprueban las dos.
//! - Clave secreta de `crewdeck tienda clave`: `crewdeck-clave-secreta-1` y en base64 `id ‖ semilla (32)`. Sin cifrar:
//!   se guarda fuera del repositorio y con permisos 600 (minisign la cifra con contraseña; vale cualquiera de las dos).

use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

const B64: base64::engine::general_purpose::GeneralPurpose = base64::engine::general_purpose::STANDARD;
const CABECERA_SECRETA: &str = "crewdeck-clave-secreta-1";

#[derive(Clone, Debug, PartialEq)]
pub struct Publica {
    pub id: [u8; 8],
    clave: [u8; 32],
}

impl Publica {
    /// Acepta el `.pub` de minisign entero o solo la línea en base64.
    pub fn leer(texto: &str) -> Result<Publica, String> {
        let linea = texto.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("untrusted comment:")).last().ok_or("La clave pública está vacía")?;
        let b = B64.decode(linea).map_err(|_| "La clave pública no es base64 válido")?;
        if b.len() != 42 || &b[..2] != b"Ed" {
            return Err("No es una clave pública de minisign (Ed25519)".into());
        }
        let mut id = [0u8; 8];
        id.copy_from_slice(&b[2..10]);
        let mut clave = [0u8; 32];
        clave.copy_from_slice(&b[10..]);
        VerifyingKey::from_bytes(&clave).map_err(|_| "La clave pública no es válida")?;
        Ok(Publica { id, clave })
    }

    /// La línea en base64 (lo que se guarda y se enseña).
    pub fn base64(&self) -> String {
        let mut b = b"Ed".to_vec();
        b.extend_from_slice(&self.id);
        b.extend_from_slice(&self.clave);
        B64.encode(b)
    }

    /// Identificador corto para enseñar (como lo enseña minisign: el id en hexadecimal, al revés).
    pub fn id_texto(&self) -> String {
        self.id.iter().rev().map(|x| format!("{x:02X}")).collect()
    }

    /// Comprueba `firma` (texto del `.minisig`) sobre `datos`. Devuelve el comentario de confianza.
    pub fn verificar(&self, datos: &[u8], firma: &str) -> Result<String, String> {
        let mut l = firma.lines().map(str::trim_end).filter(|x| !x.is_empty());
        let mut primera = l.next().ok_or("Firma vacía")?;
        if primera.starts_with("untrusted comment:") {
            primera = l.next().ok_or("Firma incompleta")?;
        }
        let b = B64.decode(primera).map_err(|_| "La firma no es base64 válido")?;
        if b.len() != 74 {
            return Err("La firma no tiene el formato de minisign".into());
        }
        if b[2..10] != self.id {
            return Err(format!("La firma es de otra clave ({})", b[2..10].iter().rev().map(|x| format!("{x:02X}")).collect::<String>()));
        }
        let vk = VerifyingKey::from_bytes(&self.clave).map_err(|_| "Clave no válida")?;
        let sig = Signature::from_bytes(b[10..74].try_into().map_err(|_| "firma")?);
        let resumen;
        let mensaje: &[u8] = match &b[..2] {
            b"ED" => {
                resumen = blake2b(datos);
                &resumen
            }
            b"Ed" => datos,
            _ => return Err("Algoritmo de firma desconocido".into()),
        };
        vk.verify_strict(mensaje, &sig).map_err(|_| "La firma no coincide: el archivo se cambió o no lo firmó esta clave")?;
        let comentario = l.next().and_then(|x| x.strip_prefix("trusted comment: ")).ok_or("Falta el comentario de confianza de la firma")?;
        let global = B64.decode(l.next().ok_or("Falta la firma global")?.trim()).map_err(|_| "La firma global no es base64 válido")?;
        let global = Signature::from_bytes(global.as_slice().try_into().map_err(|_| "La firma global no tiene el tamaño correcto")?);
        let mut g = b[10..74].to_vec();
        g.extend_from_slice(comentario.as_bytes());
        vk.verify_strict(&g, &global).map_err(|_| "La firma global no coincide")?;
        Ok(comentario.to_string())
    }
}

fn blake2b(datos: &[u8]) -> Vec<u8> {
    use blake2::Digest;
    blake2::Blake2b512::digest(datos).to_vec()
}

pub struct Secreta {
    id: [u8; 8],
    clave: SigningKey,
}

impl Secreta {
    /// Una clave nueva (para `crewdeck tienda clave`).
    pub fn nueva() -> Secreta {
        use rand::RngCore;
        let mut semilla = [0u8; 32];
        let mut id = [0u8; 8];
        rand::rngs::OsRng.fill_bytes(&mut semilla);
        rand::rngs::OsRng.fill_bytes(&mut id);
        Secreta { id, clave: SigningKey::from_bytes(&semilla) }
    }

    /// Para las pruebas: siempre la misma clave a partir de una semilla.
    #[cfg(test)]
    pub fn de_semilla(id: [u8; 8], semilla: [u8; 32]) -> Secreta {
        Secreta { id, clave: SigningKey::from_bytes(&semilla) }
    }

    pub fn leer(texto: &str) -> Result<Secreta, String> {
        let mut l = texto.lines().map(str::trim).filter(|x| !x.is_empty());
        if l.next() != Some(CABECERA_SECRETA) {
            return Err("No es una clave secreta de Crewdeck (con minisign, firma con «minisign -Sm»)".into());
        }
        let b = B64.decode(l.next().ok_or("Clave secreta incompleta")?).map_err(|_| "Clave secreta no válida")?;
        if b.len() != 40 {
            return Err("Clave secreta no válida".into());
        }
        let mut id = [0u8; 8];
        id.copy_from_slice(&b[..8]);
        Ok(Secreta { id, clave: SigningKey::from_bytes(b[8..].try_into().map_err(|_| "clave")?) })
    }

    pub fn texto(&self) -> String {
        let mut b = self.id.to_vec();
        b.extend_from_slice(self.clave.as_bytes());
        format!("{CABECERA_SECRETA}\n{}\n", B64.encode(b))
    }

    pub fn publica(&self) -> Publica {
        Publica { id: self.id, clave: self.clave.verifying_key().to_bytes() }
    }

    /// El `.pub` como lo escribe minisign.
    pub fn publica_texto(&self) -> String {
        let p = self.publica();
        format!("untrusted comment: minisign public key {}\n{}\n", p.id_texto(), p.base64())
    }

    /// Firma `datos` como `minisign -S` (con resumen BLAKE2b previo).
    pub fn firmar(&self, datos: &[u8], comentario: &str) -> String {
        let comentario: String = comentario.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let s = self.clave.sign(&blake2b(datos)).to_bytes();
        let mut b = b"ED".to_vec();
        b.extend_from_slice(&self.id);
        b.extend_from_slice(&s);
        let mut g = s.to_vec();
        g.extend_from_slice(comentario.as_bytes());
        let global = self.clave.sign(&g).to_bytes();
        format!("untrusted comment: firma de Crewdeck\n{}\ntrusted comment: {comentario}\n{}\n", B64.encode(b), B64.encode(global))
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Par de PRUEBA (semilla fija). Nunca es la clave de ninguna tienda real.
    pub fn prueba() -> Secreta {
        Secreta::de_semilla(*b"prueba01", [7u8; 32])
    }

    #[test]
    fn firma_y_comprueba() {
        let s = prueba();
        let p = Publica::leer(&s.publica_texto()).unwrap();
        assert_eq!(p, s.publica());
        assert_eq!(Publica::leer(&p.base64()).unwrap(), p);
        let f = s.firmar(b"hola tienda", "tienda de prueba");
        assert_eq!(p.verificar(b"hola tienda", &f).unwrap(), "tienda de prueba");
        // Un byte cambiado en los datos, otra clave, o el comentario cambiado: no.
        assert!(p.verificar(b"hola tiendA", &f).is_err());
        let otra = Secreta::de_semilla(*b"prueba02", [9u8; 32]);
        assert!(otra.publica().verificar(b"hola tienda", &f).unwrap_err().contains("otra clave"));
        let con_mismo_id = Secreta::de_semilla(*b"prueba01", [9u8; 32]).publica();
        assert!(con_mismo_id.verificar(b"hola tienda", &f).is_err());
        let cambiado = f.replace("trusted comment: tienda de prueba", "trusted comment: otra cosa");
        assert!(p.verificar(b"hola tienda", &cambiado).unwrap_err().contains("global"));
        assert!(Secreta::leer(&s.texto()).unwrap().publica() == p);
        assert!(Publica::leer("hola").is_err());
    }

    /// La forma de la firma y de la clave es la de minisign (la compatibilidad con `minisign` de verdad se prueba en la
    /// VM: pruebas/tiendas-vm.py firma con él y Crewdeck lo acepta).
    #[test]
    fn formato_de_minisign() {
        let s = prueba();
        let f = s.firmar(b"x", "c");
        let l: Vec<&str> = f.lines().collect();
        assert_eq!(B64.decode(l[1]).unwrap()[..2], *b"ED");
        assert_eq!(B64.decode(l[1]).unwrap().len(), 74);
        assert!(l[2].starts_with("trusted comment: "));
        assert_eq!(B64.decode(l[3]).unwrap().len(), 64);
        assert_eq!(B64.decode(s.publica().base64()).unwrap().len(), 42);
    }
}
