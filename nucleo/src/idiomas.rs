//! Idiomas en lo que el núcleo manda fuera de la web (decisión del proyecto, 2026-12-22: todo en español y en inglés).
//!
//! Usa los mismos diccionarios de la web (`web/idiomas/<código>.json`, dentro del binario): la clave es el texto
//! en español y los datos van como `{1}`, `{2}`… (o `{nombre}`). Igual que la capa de la web (`trTexto` en
//! app.js): primero la frase exacta; si no, una plantilla, con sus datos traducidos si son una frase conocida;
//! si no, línea por línea y frase por frase. Lo que no conoce se queda en español.
//! La web traduce sola los errores de la API que muestra; esto es para Telegram y otros avisos que salen.

use crate::api::Estado;
use std::collections::HashMap;
use std::sync::OnceLock;

enum Parte {
    Fijo(String),
    Dato(String),
}

struct Plantilla {
    partes: Vec<Parte>,
    texto: String,
}

struct Dic {
    exactas: HashMap<String, String>,
    plantillas: HashMap<String, Vec<Plantilla>>,
    /// Las que empiezan y terminan con un dato, con su trozo fijo más largo.
    medio: Vec<(String, Plantilla)>,
}

fn normal(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// «Hola {1}, ¿{n}?» → [Fijo «Hola », Dato 1, Fijo «, ¿», Dato n, Fijo «?»]. Sin datos: None.
fn partes(k: &str) -> Option<Vec<Parte>> {
    let mut v = vec![];
    let mut resto = k;
    let mut hay = false;
    while let Some(a) = resto.find('{') {
        let Some(c) = resto[a..].find('}') else { break };
        let nombre = &resto[a + 1..a + c];
        if nombre.is_empty() || !nombre.chars().all(|x| x.is_alphanumeric() || x == '_') {
            v.push(Parte::Fijo(resto[..a + 1].to_string()));
            resto = &resto[a + 1..];
            continue;
        }
        if a > 0 {
            v.push(Parte::Fijo(resto[..a].to_string()));
        }
        v.push(Parte::Dato(nombre.to_string()));
        hay = true;
        resto = &resto[a + c + 1..];
    }
    if !resto.is_empty() {
        v.push(Parte::Fijo(resto.to_string()));
    }
    // Junta fijos seguidos (de llaves que no eran datos).
    let mut j: Vec<Parte> = vec![];
    for p in v {
        match (j.last_mut(), p) {
            (Some(Parte::Fijo(a)), Parte::Fijo(b)) => a.push_str(&b),
            (_, p) => j.push(p),
        }
    }
    hay.then_some(j)
}

/// Compara como la expresión regular de la web: cada dato toma lo mínimo (al menos un carácter).
fn casar<'a>(partes: &[Parte], s: &'a str, datos: &mut Vec<&'a str>) -> bool {
    match partes.first() {
        None => s.is_empty(),
        Some(Parte::Fijo(f)) => s.strip_prefix(f.as_str()).is_some_and(|r| casar(&partes[1..], r, datos)),
        Some(Parte::Dato(_)) => {
            let siguiente = partes.get(1);
            for (i, _) in s.char_indices().skip(1).chain(std::iter::once((s.len(), ' '))) {
                if i == 0 {
                    continue;
                }
                if let Some(Parte::Fijo(f)) = siguiente {
                    if !s[i..].starts_with(f.as_str()) {
                        continue;
                    }
                }
                datos.push(&s[..i]);
                if casar(&partes[1..], &s[i..], datos) {
                    return true;
                }
                datos.pop();
            }
            false
        }
    }
}

fn preparar(json: &[u8]) -> Dic {
    let v: HashMap<String, String> = serde_json::from_slice(json).unwrap_or_default();
    let mut plantillas: HashMap<String, Vec<Plantilla>> = HashMap::new();
    let mut medio = vec![];
    for (k, t) in &v {
        let Some(p) = partes(k) else { continue };
        let fijos: Vec<&str> = p.iter().filter_map(|x| if let Parte::Fijo(f) = x { (!f.trim().is_empty()).then_some(f.as_str()) } else { None }).collect();
        // «{nav} en {so}», «De{1}»: con solo una palabrita fija casaría con cualquier frase (igual que en app.js).
        let junto = fijos.concat();
        let junto = junto.trim();
        if fijos.is_empty() || (junto.chars().count() <= 3 && junto.chars().all(char::is_alphabetic)) {
            continue;
        }
        // Igual que trPreparar en app.js: por la primera o la última palabra fija entera; si el trozo fijo pega
        // con un dato, por su primer o último carácter; si empieza y termina con dato, aparte.
        let llave = match (p.first(), p.last()) {
            (Some(Parte::Fijo(f)), _) => match f.split_once(char::is_whitespace) {
                Some((w, _)) if !w.is_empty() => format!("i:{w}"),
                _ => format!("i1:{}", f.chars().next().unwrap_or(' ')),
            },
            (_, Some(Parte::Fijo(f))) => match f.rsplit_once(char::is_whitespace) {
                Some((_, w)) if !w.is_empty() => format!("f:{w}"),
                _ => format!("f1:{}", f.chars().last().unwrap_or(' ')),
            },
            _ => {
                let largo = fijos.iter().fold("", |a, b| if b.len() > a.len() { b } else { a }).to_string();
                medio.push((largo, Plantilla { partes: p, texto: t.clone() }));
                continue;
            }
        };
        plantillas.entry(llave).or_default().push(Plantilla { partes: p, texto: t.clone() });
    }
    Dic { exactas: v, plantillas, medio }
}

fn dic(idioma: &str) -> Option<&'static Dic> {
    static EN: OnceLock<Dic> = OnceLock::new();
    match idioma {
        "en" => Some(EN.get_or_init(|| preparar(&crate::web::Web::get("idiomas/en.json").map(|f| f.data.into_owned()).unwrap_or_default()))),
        _ => None,
    }
}

/// ¿Prosa en español (y no un dato)? Dos o más palabras en minúscula, o un cambio de frase.
fn prosa(v: &str) -> bool {
    let palabras = v
        .split_whitespace()
        .filter(|w| {
            let w = w.trim_end_matches([',', '.', ';', ':']);
            w.chars().count() >= 2 && w.chars().all(|c| c.is_ascii_lowercase() || "áéíóúñü".contains(c))
        })
        .count();
    v.contains(" · ") || (en_espanol(v) && (palabras >= 2 || partir_frases(&normal(v)).len() > 1))
}

/// ¿Tiene alguna señal de español? (un error en inglés de otro programa es un dato, no prosa por traducir).
fn en_espanol(v: &str) -> bool {
    const CORTAS: [&str; 30] = ["de", "del", "la", "las", "el", "los", "en", "que", "se", "no", "y", "o", "por", "para", "con", "sin", "un", "una", "su", "sus", "al", "lo", "es", "ya", "más", "este", "esta", "ese", "esa", "le"];
    v.chars().any(|c| "áéíóúñ¿¡ÁÉÍÓÚÑ".contains(c))
        || v.split(|c: char| c.is_whitespace() || "(«),.;:»".contains(c)).any(|w| CORTAS.contains(&w.to_lowercase().as_str()))
}

fn buscar(d: &Dic, s: &str) -> Option<String> {
    if let Some(t) = d.exactas.get(s) {
        return Some(t.clone());
    }
    let primera = s.split(' ').next().unwrap_or("");
    let ultima = s.rsplit(' ').next().unwrap_or("");
    let (c0, c1) = (s.chars().next().unwrap_or(' '), s.chars().last().unwrap_or(' '));
    let grupos = [format!("i:{primera}"), format!("i1:{c0}"), format!("f:{ultima}"), format!("f1:{c1}")];
    let mut candidatas: Vec<&Plantilla> = grupos.iter().flat_map(|l| d.plantillas.get(l).into_iter().flatten()).collect();
    candidatas.extend(d.medio.iter().filter(|(f, _)| s.contains(f.as_str())).map(|(_, p)| p));
    for p in candidatas {
        let mut datos = vec![];
        if !casar(&p.partes, s, &mut datos) {
            continue;
        }
        // Cada dato (igual que trBuscar en app.js): si es una clave, su traducción; si es prosa en español, solo vale si
        // se traduce entera; si no, tal cual. Entre comillas puede ser cualquier cosa.
        let mut k = 0;
        let mut vale = true;
        let mut valores: Vec<String> = vec![];
        for (i, x) in p.partes.iter().enumerate() {
            if !matches!(x, Parte::Dato(_)) {
                continue;
            }
            let antes = if i > 0 { if let Parte::Fijo(f) = &p.partes[i - 1] { f.as_str() } else { "" } } else { "" };
            let despues = if let Some(Parte::Fijo(f)) = p.partes.get(i + 1) { f.as_str() } else { "" };
            let libre = antes.ends_with(['«', '"', '“']) && despues.starts_with(['»', '"', '”']);
            let v = datos[k];
            if let Some(t) = d.exactas.get(v) {
                valores.push(t.clone());
            } else if libre || !prosa(v) {
                valores.push(v.to_string());
            } else if let Some(t) = (v.len() < s.len()).then(|| buscar(d, v)).flatten() {
                valores.push(t);
            } else {
                vale = false;
                break;
            }
            k += 1;
        }
        if !vale {
            continue;
        }
        let nombres = p.partes.iter().filter_map(|x| if let Parte::Dato(n) = x { Some(n) } else { None });
        let mut r = p.texto.clone();
        for (n, v) in nombres.zip(valores) {
            r = r.replace(&format!("{{{n}}}"), &v);
        }
        return Some(r);
    }
    None
}

/// Traduce un texto al idioma pedido; en español (o sin diccionario) lo devuelve igual.
pub fn traducir(idioma: &str, texto: &str) -> String {
    let Some(d) = dic(idioma) else { return texto.to_string() };
    traducir_con(d, texto)
}

fn traducir_con(d: &Dic, texto: &str) -> String {
    let n = normal(texto);
    if n.is_empty() {
        return texto.to_string();
    }
    // Con varias líneas solo vale la frase exacta entera; si no, línea por línea (un dato no cruza líneas).
    if texto.trim().contains('\n') {
        if let Some(t) = d.exactas.get(&n) {
            return t.clone();
        }
        return texto.split('\n').map(|l| if l.trim().is_empty() { l.to_string() } else { traducir_con(d, l) }).collect::<Vec<_>>().join("\n");
    }
    if let Some(t) = buscar(d, &n) {
        return t;
    }
    if let Some((a, b)) = n.split_once(" de ").filter(|(a, b)| medida(a) && medida(b)) {
        return format!("{a} of {b}");
    }
    // Frase por frase (solo si las conoce todas).
    let frases = partir_frases(&n);
    if frases.len() > 1 {
        let t: Vec<Option<String>> = frases.iter().map(|f| buscar(d, f)).collect();
        if t.iter().all(Option::is_some) {
            return t.into_iter().flatten().collect::<Vec<_>>().join(" ");
        }
    }
    texto.to_string()
}

/// «512 MB», «4 GB», «3», «1,5 KB/s»: un número con su unidad (para «512 MB de 4 GB», «3 de 5»).
fn medida(v: &str) -> bool {
    let num: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    if num.is_empty() || !num.starts_with(|c: char| c.is_ascii_digit()) {
        return false;
    }
    let u = v[num.len()..].trim_start().trim_end_matches("/s");
    u.is_empty() || ["B", "KB", "MB", "GB", "TB", "PB", "KiB", "MiB", "GiB", "TiB"].contains(&u)
}

fn partir_frases(s: &str) -> Vec<String> {
    let c: Vec<char> = s.chars().collect();
    let mut v = vec![];
    let mut ini = 0;
    for i in 0..c.len() {
        if ".:!?".contains(c[i]) && c.get(i + 1) == Some(&' ') && c.get(i + 2).is_some_and(|x| x.is_uppercase() || "¿¡«".contains(*x)) {
            v.push(c[ini..=i].iter().collect::<String>());
            ini = i + 2;
        }
    }
    v.push(c[ini..].iter().collect());
    v
}

/// El idioma de una persona: su preferencia, si no la del servidor, si no español.
pub fn de_usuario(e: &Estado, usuario: i64) -> String {
    crate::accesos::preferencia(e, usuario, "idioma")
        .and_then(|v| v.as_str().map(String::from))
        .or_else(|| e.0.datos.ajuste("idioma"))
        .filter(|i| crate::personalizacion::IDIOMAS.contains(&i.as_str()))
        .unwrap_or_else(|| "es".into())
}

/// El idioma del servidor (para quien no tiene cuenta, como un chat de Telegram aún sin vincular).
pub fn del_servidor(e: &Estado) -> String {
    e.0.datos.ajuste("idioma").filter(|i| crate::personalizacion::IDIOMAS.contains(&i.as_str())).unwrap_or_else(|| "es".into())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn d() -> Dic {
        preparar(
            r#"{"Aprobado.": "Approved.", "Rechazar": "Reject", "Pendiente": "Pending", "Hola. Soy el bot.": "Hi. I am the bot.",
                "{1} pide comandos en {2}": "{1} asks for commands on {2}", "Estado: {1}": "Status: {1}",
                "{1} archivos": "{1} files", "Ya está {estado}": "Already {estado}", "Motivo: {1}": "Reason: {1}",
                "«{1}» borrado.": "«{1}» deleted.", "{1} ({2})": "{1} [{2}]"}"#
                .as_bytes(),
        )
    }

    #[test]
    fn exactas_y_plantillas() {
        let d = d();
        assert_eq!(traducir_con(&d, "Rechazar"), "Reject");
        assert_eq!(traducir_con(&d, "  Rechazar \n"), "Reject");
        assert_eq!(traducir_con(&d, "Claude pide comandos en nas-casa"), "Claude asks for commands on nas-casa");
        assert_eq!(traducir_con(&d, "Claude pide comandos en el servidor"), "Claude pide comandos en el servidor", "sin mezclas: un dato en prosa que no se conoce deja el texto tal cual");
        assert_eq!(traducir_con(&d, "Estado: Pendiente"), "Status: Pending", "los datos conocidos también se traducen");
        assert_eq!(traducir_con(&d, "12 archivos"), "12 files");
        assert_eq!(traducir_con(&d, "Ya está aprobada"), "Already aprobada");
        assert_eq!(traducir_con(&d, "Algo que no conoce"), "Algo que no conoce");
        assert_eq!(traducir_con(&d, "«nas» borrado."), "«nas» deleted.", "fijo pegado al dato al principio");
        assert_eq!(traducir_con(&d, "Ana (Pendiente)"), "Ana [Pending]", "dato al principio y fijo pegado al final");
        assert_eq!(traducir_con(&d, "512 MB de 4 GB"), "512 MB of 4 GB", "medidas");
        assert_eq!(traducir_con(&d, "casa de playa"), "casa de playa", "«de» suelto no es medida");
        assert_eq!(traducir_con(&d, "Motivo: sudo: a password is required"), "Reason: sudo: a password is required", "un error en inglés es un dato");
        assert_eq!(traducir_con(&d, "Motivo: Hola. Soy el bot."), "Reason: Hi. I am the bot.", "prosa que se traduce entera");
        assert_eq!(traducir_con(&d, "Estado: algo que no conoce"), "Estado: algo que no conoce", "un dato no puede ser prosa");
        assert_eq!(traducir_con(&d, "«mis notas de viaje» borrado."), "«mis notas de viaje» deleted.", "entre comillas sí");
    }

    #[test]
    fn lineas_y_frases() {
        let d = d();
        assert_eq!(traducir_con(&d, "Ana pide comandos en nas\nMotivo: limpiar\n\n  $ ls"), "Ana asks for commands on nas\nReason: limpiar\n\n  $ ls");
        assert_eq!(traducir_con(&d, "Aprobado. Rechazar"), "Approved. Reject");
        assert_eq!(traducir_con(&d, "Aprobado. Otra cosa"), "Aprobado. Otra cosa", "si no conoce todas las frases, no traduce a medias");
    }

    #[test]
    fn sin_diccionario() {
        assert_eq!(traducir("es", "Rechazar"), "Rechazar");
        assert_eq!(traducir("xx", "Rechazar"), "Rechazar");
    }
}
