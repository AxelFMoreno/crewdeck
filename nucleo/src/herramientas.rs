//! Complementos con herramienta para los agentes (2026-12-24, decisión del proyecto): **Modelado 3D**, **Buscador** y
//! **Multimedia**. Se instalan en este servidor desde Ajustes → Complementos (la lista y el interruptor «los agentes
//! pueden usarlo» son los de `complementos.rs`).
//!
//! - **Modelado 3D**: 3dbuildllm (B3D, orgánico; github.com/o-bin/3dbuildllm, MIT) y Sculta (CAD en mm;
//!   github.com/wrong-nebula/sculta, GPL-3.0). Su código **no** va en Crewdeck: la imagen se construye al instalar
//!   desde sus repositorios, con el commit fijado; lo nuestro es el envoltorio (`recursos/herramientas`).
//!   Desde ene-2027 también OpenSCAD (GPL-2.0, de Ubuntu), CadQuery y build123d (Apache-2.0, de PyPI con versión
//!   fijada, cada uno en su carpeta porque piden motores OCP distintos); `malla.py` (nuestro) saca de su STL el GLB,
//!   el 3MF, la imagen y la revisión de impresión (A1 mini).
//! - **Multimedia**: rembg (quitar fondos), ffmpeg y poppler/qpdf (PDF), en una imagen que se construye al instalar.
//! - **Buscador**: SearXNG en un contenedor propio, sin puertos publicados; el núcleo le pregunta por la red de Docker.
//!
//! Cada trabajo de Modelado y Multimedia es un `docker run --rm` **sin red**, sin capacidades y con topes: la entrada
//! va por la entrada estándar (tar) y lo que sale vuelve por la salida estándar (tar); el informe, por la de errores.
//! Nada de lo que manda el agente llega a un shell: los nombres de archivo son nuestros y las opciones se validan.
//! El Buscador no abre páginas: abrir sitios sigue yendo por la lista de Salida a internet (si no, una búsqueda
//! serviría para sacar datos a cualquier sitio).

use crate::api::Estado;
use axum::http::StatusCode;
use base64::Engine;
use serde_json::{json, Value};
use std::time::Duration;

pub(crate) const MODELADO: &str = "modelado";
pub(crate) const BUSCADOR: &str = "buscador";
pub(crate) const MULTIMEDIA: &str = "multimedia";

const IMG_MODELADO: &str = "crewdeck-modelado:2";
/// La de antes (sin OpenSCAD, CadQuery ni build123d): sigue valiendo para B3D y Sculta hasta que se reinstale.
const IMG_MODELADO_1: &str = "crewdeck-modelado:1";
const CADQUERY: &str = "cadquery==2.8.0";
const BUILD123D: &str = "build123d==0.15.0";
const IMG_MULTIMEDIA: &str = "crewdeck-multimedia:3";
const IMG_BUSCADOR: &str = "crewdeck-buscador:1";
pub(crate) const CONT_BUSCADOR: &str = "crewdeck-buscador";
const COMMIT_3D: &str = "3dbe883ad61f2913ba60bbbbb2e483876c63e95a";
const COMMIT_SCULTA: &str = "e6abfe4393e367d77213e9663e30d0542ac92b38";
/// Lo más que se acepta de entrada (todos los archivos de un trabajo) y lo más que vuelve.
pub(crate) const MAX_ENTRADA: usize = 100 * 1024 * 1024;
const MAX_SALIDA: usize = 300 * 1024 * 1024;
const MAX_INFORME: usize = 64 * 1024;

const MODELO3D_MJS: &str = include_str!("../recursos/herramientas/modelo3d.mjs");
const STL_TS: &str = include_str!("../recursos/herramientas/stl.ts");
const MALLA_PY: &str = include_str!("../recursos/herramientas/malla.py");
const CAD_PY: &str = include_str!("../recursos/herramientas/cad.py");
pub(crate) const CONSEJOS_CAD: &str = include_str!("../recursos/herramientas/consejos-cad.md");
pub(crate) const CONSEJOS_B3D: &str = include_str!("../recursos/herramientas/consejos-b3d.md");

fn dockerfile_modelado() -> String {
    format!(
        "# Complemento «Modelado 3D» de Crewdeck. Se construye en tu servidor desde el código de cada proyecto:\n\
         # 3dbuildllm (github.com/o-bin/3dbuildllm, MIT) y Sculta (github.com/wrong-nebula/sculta, GPL-3.0);\n\
         # OpenSCAD (GPL-2.0, de Ubuntu), CadQuery y build123d (Apache-2.0, de PyPI).\n\
         FROM alpine:3.20 AS fuentes\n\
         RUN apk add --no-cache curl tar\n\
         WORKDIR /src\n\
         RUN mkdir 3d sculta \\\n \
          && curl -fsSL https://github.com/o-bin/3dbuildllm/archive/{COMMIT_3D}.tar.gz | tar xz --strip-components=1 -C 3d \\\n \
          && curl -fsSL https://github.com/wrong-nebula/sculta/archive/{COMMIT_SCULTA}.tar.gz | tar xz --strip-components=1 -C sculta\n\
         \n\
         FROM rust:1-alpine AS sculta\n\
         RUN apk add --no-cache musl-dev\n\
         COPY --from=fuentes /src/sculta /src\n\
         WORKDIR /src\n\
         RUN cargo build -j 2 --locked --profile static-release -p sculta-cli -p sculta-print\n\
         \n\
         FROM {imagen_pw}\n\
         LABEL crewdeck.complemento=modelado org.opencontainers.image.licenses=\"MIT AND GPL-3.0-only AND AGPL-3.0-only AND GPL-2.0-or-later AND Apache-2.0\"\n\
         RUN apt-get update && apt-get install -y --no-install-recommends imagemagick openscad python3 python3-pip && rm -rf /var/lib/apt/lists/* \\\n \
          && npm install -g --no-audit --no-fund playwright@1.49.1\n\
         COPY --from=fuentes /src/3d /opt/3dbuildllm\n\
         WORKDIR /opt/3dbuildllm\n\
         RUN npm ci --ignore-scripts --no-audit --no-fund && npm run build \\\n \
          && mkdir -p /opt/modelo3d \\\n \
          && sed -n '/^export const LLM_PROMPT = `/,/^`;/p' src/llmPrompt.ts | sed '1s/^export const LLM_PROMPT = `//;$d' > /opt/modelo3d/guia-b3d.txt\n\
         COPY stl.ts /opt/3dbuildllm/scripts/stl.ts\n\
         COPY modelo3d.mjs /opt/modelo3d/modelo3d.mjs\n\
         COPY --from=sculta /src/target/static-release/sculta /src/target/static-release/sculta-print /usr/local/bin/\n\
         COPY --from=sculta /src/LICENSE /opt/sculta/LICENSE\n\
         # CadQuery y build123d piden motores OCP distintos: cada uno en su carpeta (PYTHONPATH al usarlo).\n\
         RUN pip3 install --no-cache-dir --break-system-packages --target /opt/cadquery \"{CADQUERY}\" \\\n \
          && pip3 install --no-cache-dir --break-system-packages --target /opt/build123d \"{BUILD123D}\" \\\n \
          && PYTHONPATH=/opt/cadquery python3 -c 'import cadquery' && PYTHONPATH=/opt/build123d python3 -c 'import build123d'\n\
         COPY malla.py cad.py /opt/modelo3d/\n\
         RUN cp /opt/3dbuildllm/LICENSE.md /opt/modelo3d/LICENCIA-3dbuildllm.md && chown -R 1000:1000 /opt/3dbuildllm\n\
         ENV HOME=/tmp\n\
         WORKDIR /tmp\n",
        imagen_pw = crate::complementos::IMAGEN
    )
}

const DOCKERFILE_MULTIMEDIA: &str = "# Complemento «Multimedia» de Crewdeck: rembg (MIT), ffmpeg, poppler y qpdf.\n\
FROM python:3.12-slim\n\
LABEL crewdeck.complemento=multimedia\n\
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg poppler-utils qpdf && rm -rf /var/lib/apt/lists/*\n\
# numba (lo usa rembg) guarda su caché en /tmp/numba; esa carpeta no puede quedar en la imagen (sería de root).\n\
ENV U2NET_HOME=/opt/u2net NUMBA_CACHE_DIR=/tmp/numba HOME=/tmp\n\
RUN pip install --no-cache-dir \"rembg[cpu,cli]==2.0.59\" \\\n \
 && python -c \"from rembg import new_session; new_session('u2net')\" && chmod -R a+rX /opt/u2net && rm -rf /tmp/* /tmp/.[!.]*\n\
WORKDIR /tmp\n";

fn dockerfile_buscador() -> String {
    "# Complemento «Buscador» de Crewdeck: SearXNG (AGPL-3.0) con la búsqueda en JSON encendida.\n\
     FROM searxng/searxng:2026.12.26-34c191342@sha256:65fbc80818551d6709ec3e231a4c33fa10fa51102be750fae1cffa0f5d29103b\n\
     LABEL crewdeck.complemento=buscador\n\
     COPY settings.yml /etc/searxng/settings.yml\n"
        .to_string()
}

/// La configuración de SearXNG (con una clave propia de esta instalación).
fn ajustes_buscador() -> String {
    let clave = hex::encode(rand::random::<[u8; 32]>());
    format!(
        "use_default_settings: true\n\
         general:\n  instance_name: \"Crewdeck\"\n\
         server:\n  secret_key: \"{clave}\"\n  limiter: false\n  image_proxy: false\n  public_instance: false\n\
         search:\n  safe_search: 1\n  formats:\n    - html\n    - json\n"
    )
}

/// Un paso de la instalación.
pub(crate) enum Paso {
    Docker(Vec<String>),
    /// `docker build` con estos archivos (en una carpeta propia de la carpeta de datos).
    Construir { etiqueta: &'static str, archivos: Vec<(&'static str, Vec<u8>)> },
    /// Esperar a que el buscador conteste.
    EsperarBuscador,
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// Las órdenes de instalación de cada complemento: (qué se ve, paso, segundos como máximo).
pub(crate) fn pasos(que: &str) -> Vec<(&'static str, Paso, u64)> {
    match que {
        MODELADO => vec![
            (
                "Construyendo la imagen (baja 3dbuildllm, Sculta, OpenSCAD, CadQuery y build123d y compila Sculta; puede tardar más de media hora)…",
                Paso::Construir {
                    etiqueta: IMG_MODELADO,
                    archivos: vec![
                        ("Dockerfile", dockerfile_modelado().into_bytes()),
                        ("modelo3d.mjs", MODELO3D_MJS.as_bytes().to_vec()),
                        ("stl.ts", STL_TS.as_bytes().to_vec()),
                        ("malla.py", MALLA_PY.as_bytes().to_vec()),
                        ("cad.py", CAD_PY.as_bytes().to_vec()),
                    ],
                },
                3 * 3600,
            ),
            ("Comprobando OpenSCAD…", Paso::Docker(s(&["run", "--rm", "--network", "none", "--user", "1000:1000", IMG_MODELADO, "openscad", "--version"])), 120),
            (
                "Comprobando CadQuery y build123d…",
                Paso::Docker(s(&["run", "--rm", "--network", "none", "--user", "1000:1000", IMG_MODELADO, "sh", "-c", "PYTHONPATH=/opt/cadquery python3 -c 'import cadquery' && PYTHONPATH=/opt/build123d python3 -c 'import build123d'"])),
                300,
            ),
            ("Comprobando…", Paso::Docker(s(&["run", "--rm", "--network", "none", "--user", "1000:1000", IMG_MODELADO, "sculta", "--version"])), 120),
            ("Comprobando…", Paso::Docker(s(&["run", "--rm", "--network", "none", "--user", "1000:1000", IMG_MODELADO, "test", "-s", "/opt/modelo3d/guia-b3d.txt"])), 120),
        ],
        MULTIMEDIA => vec![
            ("Construyendo la imagen (unos 2 GB con el modelo para quitar fondos)…", Paso::Construir { etiqueta: IMG_MULTIMEDIA, archivos: vec![("Dockerfile", DOCKERFILE_MULTIMEDIA.as_bytes().to_vec())] }, 3600),
            ("Comprobando…", Paso::Docker(s(&["run", "--rm", "--network", "none", "--user", "1000:1000", IMG_MULTIMEDIA, "ffmpeg", "-hide_banner", "-version"])), 120),
            // Quitar un fondo de verdad, sin root ni red (como en cada trabajo): así se nota al instalar si falla.
            (
                "Comprobando que quita fondos…",
                Paso::Docker(s(&[
                    "run", "--rm", "--network", "none", "--cap-drop", "ALL", "--user", "1000:1000", IMG_MULTIMEDIA, "sh", "-c",
                    "python -c 'from PIL import Image; Image.new(\"RGB\", (64, 48), (200, 10, 10)).save(\"/tmp/a.png\")' && rembg i /tmp/a.png /tmp/b.png && test -s /tmp/b.png",
                ])),
                300,
            ),
        ],
        BUSCADOR => vec![
            ("Preparando SearXNG…", Paso::Construir { etiqueta: IMG_BUSCADOR, archivos: vec![("Dockerfile", dockerfile_buscador().into_bytes()), ("settings.yml", ajustes_buscador().into_bytes())] }, 1800),
            ("Arrancando el buscador…", Paso::Docker(s(&["rm", "-f", CONT_BUSCADOR])), 60),
            (
                "Arrancando el buscador…",
                Paso::Docker(s(&[
                    "run", "-d", "--name", CONT_BUSCADOR, "--restart", "unless-stopped", "--label", "crewdeck.complemento=buscador", "--memory", "768m", "--pids-limit", "256", "--cap-drop", "ALL", "--cap-add", "CHOWN", "--cap-add", "SETGID", "--cap-add",
                    "SETUID", "--security-opt", "no-new-privileges", IMG_BUSCADOR,
                ])),
                120,
            ),
            ("Comprobando que busca…", Paso::EsperarBuscador, 120),
        ],
        _ => vec![],
    }
}

/// Ejecuta un paso en este servidor: Ok o el motivo.
pub(crate) async fn ejecutar_paso(e: &Estado, paso: &Paso, segundos: u64) -> Result<(), String> {
    match paso {
        Paso::Docker(args) => {
            let (c, salida) = crate::complementos::docker_local(args, segundos).await;
            // «rm -f» de un contenedor que no existe falla y no importa.
            if c != 0 && args.first().map(String::as_str) != Some("rm") {
                return Err(crate::complementos::motivo(&salida));
            }
            Ok(())
        }
        Paso::Construir { etiqueta, archivos } => {
            let d = e.0.config.datos.join("imagenes").join(etiqueta.replace([':', '/'], "-"));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).map_err(|x| x.to_string())?;
            for (n, b) in archivos {
                std::fs::write(d.join(n), b).map_err(|x| x.to_string())?;
            }
            let (c, salida) = crate::complementos::docker_local(&s(&["build", "-q", "-t", etiqueta, &d.to_string_lossy()]), segundos).await;
            let _ = std::fs::remove_dir_all(&d);
            if c != 0 {
                return Err(crate::complementos::motivo(&salida));
            }
            Ok(())
        }
        Paso::EsperarBuscador => {
            let fin = std::time::Instant::now() + Duration::from_secs(segundos);
            let mut ultimo = String::new();
            while std::time::Instant::now() < fin {
                match buscar_en(CONT_BUSCADOR, "crewdeck", 1).await {
                    Ok(_) => return Ok(()),
                    Err(m) => ultimo = m,
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            Err(format!("El buscador no contestó: {ultimo}"))
        }
    }
}

/// Al quitar el complemento: lo que hay que borrar (las imágenes se quedan, por si se vuelve a instalar).
pub(crate) fn contenedor_de(que: &str) -> Option<&'static str> {
    (que == BUSCADOR).then_some(CONT_BUSCADOR)
}

// ---------- Trabajos sin red (Modelado y Multimedia) ----------

static CUPO: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub(crate) struct Resultado {
    pub codigo: i32,
    pub informe: String,
    pub archivos: Vec<(String, Vec<u8>)>,
}

/// La entrada como tar (nombres nuestros, sin carpetas).
fn hacer_tar(entradas: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    let mut b = tar::Builder::new(Vec::new());
    for (n, d) in entradas {
        let mut h = tar::Header::new_gnu();
        h.set_size(d.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(0);
        h.set_cksum();
        b.append_data(&mut h, n, d.as_slice()).map_err(|x| x.to_string())?;
    }
    b.into_inner().map_err(|x| x.to_string())
}

/// Lo que vuelve: solo archivos normales, con su nombre sin carpetas (lo que no, se ignora).
pub(crate) fn leer_tar(t: &[u8]) -> Vec<(String, Vec<u8>)> {
    use std::io::Read;
    let mut v = vec![];
    let mut a = tar::Archive::new(t);
    let Ok(entradas) = a.entries() else { return v };
    for x in entradas.flatten().take(500) {
        let mut x = x;
        if x.header().entry_type() != tar::EntryType::Regular {
            continue;
        }
        let Some(n) = x.path().ok().and_then(|p| p.file_name().map(|f| f.to_string_lossy().to_string())) else { continue };
        if !nombre_salida_valido(&n) {
            continue;
        }
        let mut d = Vec::new();
        if x.read_to_end(&mut d).is_ok() {
            v.push((n, d));
        }
    }
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn nombre_salida_valido(n: &str) -> bool {
    !n.is_empty() && n.len() <= 120 && !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Lo que corre dentro: saca la entrada, ejecuta la orden (sus argumentos llegan tal cual, sin shell) con su salida a
/// la de errores y devuelve `out/` en tar por la salida estándar.
const GUION: &str = "mkdir -p /tmp/t/out && cd /tmp/t && tar -xf - && \"$@\" 1>&2; c=$?; tar -C /tmp/t/out -cf - .; exit $c";

/// `docker run --rm -i` sin red y con topes.
async fn trabajo(imagen: &str, memoria: &str, orden: Vec<String>, entradas: &[(String, Vec<u8>)], segundos: u64) -> Result<Resultado, String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let _cupo = CUPO.acquire().await.map_err(|_| "Crewdeck se está cerrando".to_string())?;
    let tar = hacer_tar(entradas)?;
    let mut args = s(&[
        "run", "--rm", "-i", "--network", "none", "--memory", memoria, "--cpus", "2", "--pids-limit", "512", "--shm-size", "512m", "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--user", "1000:1000", "-e", "HOME=/tmp",
        "--label", "crewdeck.trabajo=1", "--entrypoint", "sh", imagen, "-c", GUION, "sh",
    ]);
    args.extend(orden);
    let mut h = tokio::process::Command::new("docker")
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Docker no está instalado en este servidor".to_string())?;
    let mut entrada = h.stdin.take().ok_or("sin entrada")?;
    let mut out = h.stdout.take().ok_or("sin salida")?;
    let mut err = h.stderr.take().ok_or("sin errores")?;
    let escribir = async move {
        let _ = entrada.write_all(&tar).await;
        let _ = entrada.shutdown().await;
    };
    let leer_out = async move {
        let mut v = Vec::new();
        let mut b = [0u8; 65536];
        loop {
            match out.read(&mut b).await {
                Ok(0) | Err(_) => break,
                Ok(n) if v.len() + n <= MAX_SALIDA => v.extend_from_slice(&b[..n]),
                Ok(_) => return Err("Lo que salió es demasiado grande".to_string()),
            }
        }
        Ok(v)
    };
    let leer_err = async move {
        let mut v = Vec::new();
        let mut b = [0u8; 8192];
        while let Ok(n) = err.read(&mut b).await {
            if n == 0 {
                break;
            }
            if v.len() < MAX_INFORME {
                v.extend_from_slice(&b[..n.min(MAX_INFORME - v.len())]);
            }
        }
        v
    };
    let todo = async {
        let (_, o, e) = tokio::join!(escribir, leer_out, leer_err);
        let st = h.wait().await.map_err(|x| x.to_string())?;
        Ok::<_, String>((st.code().unwrap_or(-1), o?, e))
    };
    let (codigo, o, e) = tokio::time::timeout(Duration::from_secs(segundos), todo).await.map_err(|_| format!("Tardó más de {segundos} s y se cortó"))??;
    let informe = String::from_utf8_lossy(&e).trim().to_string();
    // 125-127: Docker no pudo ni empezar (imagen borrada, sin permiso…).
    if (125..=127).contains(&codigo) && o.is_empty() {
        return Err(crate::complementos::motivo(&informe));
    }
    Ok(Resultado { codigo, informe, archivos: leer_tar(&o) })
}

/// La extensión de un nombre de archivo, si es de las que se aceptan.
fn extension(nombre: &str, validas: &[&str]) -> Option<String> {
    let e = nombre.rsplit_once('.')?.1.to_ascii_lowercase();
    validas.contains(&e.as_str()).then_some(e)
}

/// Un archivo que manda el agente: (nombre que puso, bytes).
pub(crate) fn archivo_de(v: &Value) -> Result<(String, Vec<u8>), String> {
    let nombre = v["nombre"].as_str().unwrap_or("").to_string();
    let d = base64::engine::general_purpose::STANDARD.decode(v["datos"].as_str().unwrap_or("")).map_err(|_| "Archivo mal codificado".to_string())?;
    if d.is_empty() {
        return Err(format!("«{nombre}» está vacío"));
    }
    Ok((nombre, d))
}

// ---------- Modelado 3D ----------

#[derive(Debug, PartialEq)]
pub(crate) enum Modelar {
    /// B3D: (alto en mm o mm por unidad, sin imagen).
    B3d { alto_mm: Option<f64>, mm_por_unidad: Option<f64>, sin_imagen: bool },
    /// Sculta: unidad.
    Sculta { unidad: String },
    /// OpenSCAD (.scad).
    Scad { sin_imagen: bool },
    /// CadQuery o build123d (.py; se elige por lo que importa el script).
    Python { sin_imagen: bool },
    Revisar(String),
    GuiaB3d(String),
    GuiaSculta(Option<String>),
}

const TEMAS_SCULTA: [&str; 5] = ["deform", "curves", "uv", "remesh", "scene"];
const UNIDADES: [&str; 4] = ["mm", "cm", "m", "in"];

fn numero_positivo(v: &Value, que: &str) -> Result<Option<f64>, String> {
    match v {
        Value::Null => Ok(None),
        x => x.as_f64().filter(|n| n.is_finite() && *n > 0.0 && *n <= 100_000.0).map(Some).ok_or_else(|| format!("{que}: un número mayor que 0")),
    }
}

/// Lee lo que pide `crewdeck-modelar` (el archivo va aparte).
pub(crate) fn leer_modelar(p: &Value, nombre_archivo: Option<&str>) -> Result<Modelar, String> {
    match p["accion"].as_str().unwrap_or("modelar") {
        "guia" => match p["de"].as_str().unwrap_or("b3d") {
            "b3d" => Ok(Modelar::GuiaB3d(p["texto"].as_str().unwrap_or("").chars().take(100).collect())),
            "sculta" => {
                let t = p["tema"].as_str().filter(|x| !x.is_empty()).map(String::from);
                if t.as_deref().is_some_and(|x| !TEMAS_SCULTA.contains(&x)) {
                    return Err(format!("Temas de la guía de Sculta: {}", TEMAS_SCULTA.join(", ")));
                }
                Ok(Modelar::GuiaSculta(t))
            }
            _ => Err("Guías: b3d o sculta".into()),
        },
        "revisar" => {
            let n = nombre_archivo.ok_or("Falta la malla (.glb, .stl u .obj)")?;
            Ok(Modelar::Revisar(extension(n, &["glb", "stl", "obj"]).ok_or("Para revisar: una malla .glb, .stl u .obj")?))
        }
        "modelar" => {
            let n = nombre_archivo.ok_or("Falta el archivo (.b3d, .sculta, .scad o .py)")?;
            let sin_imagen = p["sin_imagen"].as_bool().unwrap_or(false);
            match extension(n, &["b3d", "sculta", "scad", "py"]).as_deref() {
                Some("scad") => Ok(Modelar::Scad { sin_imagen }),
                Some("py") => Ok(Modelar::Python { sin_imagen }),
                Some("b3d") => {
                    let (alto_mm, mm_por_unidad) = (numero_positivo(&p["alto_mm"], "--alto-mm")?, numero_positivo(&p["mm_por_unidad"], "--mm-por-unidad")?);
                    if alto_mm.is_some() && mm_por_unidad.is_some() {
                        return Err("Usa --alto-mm o --mm-por-unidad, no los dos".into());
                    }
                    Ok(Modelar::B3d { alto_mm, mm_por_unidad, sin_imagen })
                }
                Some(_) => {
                    let u = p["unidad"].as_str().unwrap_or("mm").to_string();
                    if !UNIDADES.contains(&u.as_str()) {
                        return Err(format!("--unidad: {}", UNIDADES.join(", ")));
                    }
                    Ok(Modelar::Sculta { unidad: u })
                }
                None => Err("El archivo tiene que ser .b3d (3dbuildllm, formas orgánicas), .sculta (Sculta, piezas en mm), .scad (OpenSCAD) o .py (CadQuery o build123d)".into()),
            }
        }
        _ => Err("Acción no válida".into()),
    }
}

/// La orden dentro del contenedor (todo nuestro: el archivo se llama siempre `modelo.<ext>`).
pub(crate) fn orden_modelar(m: &Modelar) -> Vec<String> {
    let num = |x: f64| format!("{x}");
    match m {
        Modelar::B3d { alto_mm, mm_por_unidad, sin_imagen } => {
            let mut v = s(&["node", "/opt/modelo3d/modelo3d.mjs", "/tmp/t/modelo.b3d", "--salida", "/tmp/t/out"]);
            if let Some(a) = alto_mm {
                v.extend(["--alto-mm".into(), num(*a)]);
            }
            if let Some(a) = mm_por_unidad {
                v.extend(["--mm-por-unidad".into(), num(*a)]);
            }
            if *sin_imagen {
                v.push("--sin-imagen".into());
            }
            v
        }
        Modelar::Sculta { unidad } => s(&[
            "sculta", "eval", "--scene", "--strict", "--critique", "--unit", unidad, "--out", "/tmp/t/out/modelo.glb,/tmp/t/out/modelo.stl,/tmp/t/out/modelo.3mf", "--render", "/tmp/t/out/modelo.png", "--size", "900", "--draw", "/tmp/t/out/modelo.svg",
            "/tmp/t/modelo.sculta",
        ]),
        // Guiones fijos (nada del agente pasa por el shell: el archivo siempre se llama modelo.<ext>).
        Modelar::Scad { sin_imagen } => vec![
            "sh".into(),
            "-c".into(),
            format!(
                "openscad --export-format binstl -o /tmp/t/out/modelo.stl /tmp/t/modelo.scad 2>/tmp/t/scad.log; c=$?; \
                 grep -vE '^(Geometries in cache|Geometry cache|CGAL|Total rendering|Rendering|   |Normalized|Simple:|Top level|Current top)' /tmp/t/scad.log; \
                 if [ $c != 0 ] || [ ! -s /tmp/t/out/modelo.stl ]; then rm -f /tmp/t/out/modelo.stl; echo; echo 'RESULTADO: error en el .scad (no se generaron archivos)'; exit 1; fi; \
                 echo 'OpenSCAD: pieza exportada a STL'; PYTHONPATH=/opt/build123d exec python3 /opt/modelo3d/malla.py /tmp/t/out/modelo.stl{}",
                if *sin_imagen { " --sin-imagen" } else { "" }
            ),
        ],
        Modelar::Python { sin_imagen } => vec![
            "sh".into(),
            "-c".into(),
            format!(
                "if grep -q build123d /tmp/t/modelo.py; then export PYTHONPATH=/opt/build123d; else export PYTHONPATH=/opt/cadquery; fi; \
                 exec python3 /opt/modelo3d/cad.py /tmp/t/modelo.py /tmp/t/out{}",
                if *sin_imagen { " --sin-imagen" } else { "" }
            ),
        ],
        Modelar::Revisar(ext) => vec!["sculta".into(), "inspect".into(), format!("/tmp/t/malla.{ext}")],
        Modelar::GuiaB3d(_) => s(&["cat", "/opt/modelo3d/guia-b3d.txt"]),
        Modelar::GuiaSculta(t) => {
            let mut v = s(&["sculta", "spec"]);
            if let Some(t) = t {
                v.extend(["--topic".into(), t.clone()]);
            }
            v
        }
    }
}

/// Hace el trabajo. La entrada (si hay) es el archivo que mandó el agente.
pub(crate) async fn modelar(m: &Modelar, archivo: Option<Vec<u8>>) -> Result<Resultado, String> {
    let entradas: Vec<(String, Vec<u8>)> = match (m, archivo) {
        (Modelar::B3d { .. }, Some(d)) => vec![("modelo.b3d".into(), d)],
        (Modelar::Sculta { .. }, Some(d)) => vec![("modelo.sculta".into(), d)],
        (Modelar::Scad { .. }, Some(d)) => vec![("modelo.scad".into(), d)],
        (Modelar::Python { .. }, Some(d)) => vec![("modelo.py".into(), d)],
        (Modelar::Revisar(ext), Some(d)) => vec![(format!("malla.{ext}"), d)],
        _ => vec![],
    };
    let img = imagen_modelado().await;
    if img == IMG_MODELADO_1 && matches!(m, Modelar::Scad { .. } | Modelar::Python { .. }) {
        return Err("Este servidor tiene la versión anterior del Modelado 3D, sin OpenSCAD, CadQuery ni build123d. Pide al administrador que lo vuelva a instalar (Ajustes → Complementos). Mientras, usa .b3d o .sculta.".into());
    }
    let mut r = trabajo(img, "3g", orden_modelar(m), &entradas, 300).await?;
    if let Modelar::GuiaB3d(t) = m {
        if !t.trim().is_empty() {
            let b = t.to_lowercase();
            let lineas: Vec<&str> = r.informe.lines().filter(|l| l.to_lowercase().contains(&b)).collect();
            r.informe = if lineas.is_empty() { format!("Ninguna línea de la guía tiene «{t}».") } else { lineas.join("\n") };
        }
    }
    Ok(r)
}

/// La imagen del Modelado 3D: la nueva si ya se construyó; si no, la de antes (se instaló antes de ene-2027).
async fn imagen_modelado() -> &'static str {
    let nueva = tokio::process::Command::new("docker").args(["image", "inspect", "--format", "{{.Id}}", IMG_MODELADO]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().await;
    if nueva.is_ok_and(|s| s.success()) { IMG_MODELADO } else { IMG_MODELADO_1 }
}

// ---------- Multimedia ----------

#[derive(Debug, PartialEq)]
pub(crate) enum Media {
    QuitarFondo,
    Convertir(String),
    Recortar { inicio: String, duracion: String },
    Fotograma(String),
    PdfTexto,
    PdfImagenes(u32),
    PdfUnir,
}

const IMAGENES: [&str; 5] = ["png", "jpg", "jpeg", "webp", "bmp"];
const MEDIOS: [&str; 15] = ["mp4", "webm", "mkv", "mov", "avi", "mp3", "ogg", "opus", "wav", "flac", "m4a", "gif", "png", "jpg", "webp"];
const FORMATOS: [&str; 13] = ["mp4", "webm", "mkv", "mp3", "ogg", "opus", "wav", "flac", "m4a", "gif", "png", "jpg", "webp"];

/// `90`, `1:30`, `00:01:30.5`.
fn tiempo_valido(t: &str) -> bool {
    let (ent, dec) = t.split_once('.').unwrap_or((t, ""));
    let p: Vec<&str> = ent.split(':').collect();
    !t.is_empty() && t.len() <= 12 && p.len() <= 3 && p.iter().all(|x| !x.is_empty() && x.len() <= 3 && x.bytes().all(|b| b.is_ascii_digit())) && dec.bytes().all(|b| b.is_ascii_digit()) && dec.len() <= 3
}

/// Lee lo que pide `crewdeck-multimedia` y comprueba los archivos (cuántos y de qué tipo). Devuelve las extensiones.
pub(crate) fn leer_media(p: &Value, nombres: &[String]) -> Result<(Media, Vec<String>), String> {
    let uno = |validas: &[&str], que: &str| -> Result<Vec<String>, String> {
        match nombres {
            [n] => Ok(vec![extension(n, validas).ok_or_else(|| format!("{que}: {}", validas.join(", ")))?]),
            _ => Err(format!("Va un solo archivo ({que})")),
        }
    };
    let m = match p["accion"].as_str().unwrap_or("") {
        "quitar-fondo" => (Media::QuitarFondo, uno(&IMAGENES, "una imagen")?),
        "convertir" => {
            let f = p["formato"].as_str().unwrap_or("").to_ascii_lowercase();
            if !FORMATOS.contains(&f.as_str()) {
                return Err(format!("Formatos: {}", FORMATOS.join(", ")));
            }
            (Media::Convertir(f), uno(&MEDIOS, "video, audio o imagen")?)
        }
        "recortar" => {
            let (i, d) = (p["inicio"].as_str().unwrap_or(""), p["duracion"].as_str().unwrap_or(""));
            if !tiempo_valido(i) || !tiempo_valido(d) {
                return Err("Inicio y duración en segundos o como 1:30 / 00:01:30".into());
            }
            (Media::Recortar { inicio: i.into(), duracion: d.into() }, uno(&MEDIOS[..11], "video o audio")?)
        }
        "fotograma" => {
            let t = p["en"].as_str().unwrap_or("0");
            if !tiempo_valido(t) {
                return Err("El momento en segundos o como 1:30".into());
            }
            (Media::Fotograma(t.into()), uno(&MEDIOS[..5], "un video")?)
        }
        "pdf-texto" => (Media::PdfTexto, uno(&["pdf"], "un PDF")?),
        "pdf-imagenes" => {
            let dpi = p["dpi"].as_u64().unwrap_or(110);
            if !(30..=300).contains(&dpi) {
                return Err("--dpi entre 30 y 300".into());
            }
            (Media::PdfImagenes(dpi as u32), uno(&["pdf"], "un PDF")?)
        }
        "pdf-unir" => {
            if !(2..=50).contains(&nombres.len()) {
                return Err("Para unir: entre 2 y 50 PDF".into());
            }
            let v: Option<Vec<String>> = nombres.iter().map(|n| extension(n, &["pdf"])).collect();
            (Media::PdfUnir, v.ok_or("Para unir: solo PDF")?)
        }
        _ => return Err("Acciones: quitar-fondo, convertir, recortar, fotograma, pdf-texto, pdf-imagenes, pdf-unir".into()),
    };
    Ok(m)
}

/// La orden dentro del contenedor (los archivos se llaman `entrada1.<ext>`, `entrada2.<ext>`…).
pub(crate) fn orden_media(m: &Media, exts: &[String]) -> Vec<String> {
    let e1 = format!("/tmp/t/entrada1.{}", exts.first().map(String::as_str).unwrap_or("bin"));
    let ff = |v: &[&str]| -> Vec<String> { s(&["ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y"]).into_iter().chain(v.iter().map(|x| x.to_string())).collect() };
    match m {
        Media::QuitarFondo => s(&["rembg", "i", &e1, "/tmp/t/out/sin-fondo.png"]),
        Media::Convertir(f) => ff(&["-i", &e1, &format!("/tmp/t/out/convertido.{f}")]),
        Media::Recortar { inicio, duracion } => ff(&["-ss", inicio, "-t", duracion, "-i", &e1, &format!("/tmp/t/out/recorte.{}", exts.first().map(String::as_str).unwrap_or("mp4"))]),
        Media::Fotograma(t) => ff(&["-ss", t, "-i", &e1, "-frames:v", "1", "/tmp/t/out/fotograma.png"]),
        Media::PdfTexto => s(&["pdftotext", "-layout", &e1, "/tmp/t/out/texto.txt"]),
        Media::PdfImagenes(dpi) => s(&["pdftoppm", "-png", "-r", &dpi.to_string(), &e1, "/tmp/t/out/pagina"]),
        Media::PdfUnir => {
            let mut v = s(&["qpdf", "--empty", "--pages"]);
            v.extend((1..=exts.len()).map(|i| format!("/tmp/t/entrada{i}.pdf")));
            v.extend(s(&["--", "/tmp/t/out/unido.pdf"]));
            v
        }
    }
}

pub(crate) async fn multimedia(m: &Media, exts: &[String], archivos: Vec<Vec<u8>>) -> Result<Resultado, String> {
    let entradas: Vec<(String, Vec<u8>)> = archivos.into_iter().zip(exts).enumerate().map(|(i, (d, e))| (format!("entrada{}.{e}", i + 1), d)).collect();
    trabajo(IMG_MULTIMEDIA, "2g", orden_media(m, exts), &entradas, 900).await
}

// ---------- Buscador ----------

/// Codifica todo lo que no sea letra o número (la consulta nunca llega a un shell, pero así va limpia en la URL).
fn codificar(q: &str) -> String {
    q.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

async fn ip_de(contenedor: &str) -> Result<String, String> {
    let (c, s) = crate::complementos::docker_local(&s(&["inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}", contenedor]), 20).await;
    if c != 0 {
        return Err("El buscador no está en marcha".into());
    }
    s.split_whitespace().find(|x| x.parse::<std::net::Ipv4Addr>().is_ok()).map(String::from).ok_or_else(|| "El buscador no tiene dirección".into())
}

/// Busca en el SearXNG del complemento: hasta `n` resultados (título, dirección, resumen).
pub(crate) async fn buscar_en(contenedor: &str, q: &str, n: usize) -> Result<Vec<Value>, String> {
    let ip = ip_de(contenedor).await?;
    let url = format!("http://{ip}:8080/search?q={}&format=json&safesearch=1", codificar(q));
    let o = tokio::time::timeout(Duration::from_secs(30), tokio::process::Command::new("curl").args(["-sS", "--max-time", "25", "--max-filesize", "4000000", "-H", "Accept: application/json", &url]).stdin(std::process::Stdio::null()).output())
        .await
        .map_err(|_| "El buscador tardó demasiado".to_string())?
        .map_err(|_| "Falta curl en el servidor".to_string())?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("el buscador no respondió").chars().take(200).collect());
    }
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| "El buscador no devolvió JSON (¿formato json desactivado?)".to_string())?;
    Ok(resultados(&v, n))
}

pub(crate) fn resultados(v: &Value, n: usize) -> Vec<Value> {
    let corta = |x: &Value, max: usize| -> String { x.as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect() };
    v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["url"].as_str().is_some_and(|u| u.starts_with("http://") || u.starts_with("https://")))
        .take(n)
        .map(|r| json!({ "titulo": corta(&r["title"], 200), "url": corta(&r["url"], 1000), "resumen": corta(&r["content"], 500), "motor": r["engine"] }))
        .collect()
}

// ---------- Desde el socket de cada agente ----------

fn no_hay(nombre: &str) -> (StatusCode, Value) {
    (StatusCode::CONFLICT, json!({ "error": format!("No hay {nombre} para los agentes: el administrador lo instala en Ajustes → Complementos") }))
}

fn resultado_json(r: Resultado) -> Value {
    let archivos: Vec<Value> = r.archivos.iter().map(|(n, d)| json!({ "nombre": n, "datos": base64::engine::general_purpose::STANDARD.encode(d) })).collect();
    json!({ "codigo": r.codigo, "informe": r.informe, "archivos": archivos })
}

pub(crate) async fn modelar_de_agente(e: &Estado, agente: i64, nombre: &str, p: &Value) -> (StatusCode, Value) {
    if crate::complementos::para_agentes(e, MODELADO).is_none() {
        return no_hay("Modelado 3D");
    }
    let archivo = match p.get("archivo").filter(|x| !x.is_null()).map(archivo_de).transpose() {
        Ok(a) => a,
        Err(m) => return (StatusCode::BAD_REQUEST, json!({ "error": m })),
    };
    let m = match leer_modelar(p, archivo.as_ref().map(|a| a.0.as_str())) {
        Ok(m) => m,
        Err(m) => return (StatusCode::BAD_REQUEST, json!({ "error": m })),
    };
    let quien = match &m {
        Modelar::B3d { .. } | Modelar::Sculta { .. } | Modelar::Scad { .. } | Modelar::Python { .. } => Some(format!("{nombre} modeló «{}» en el Modelado 3D", archivo.as_ref().map(|a| a.0.as_str()).unwrap_or(""))),
        Modelar::Revisar(_) => Some(format!("{nombre} revisó una malla en el Modelado 3D")),
        _ => None,
    };
    match modelar(&m, archivo.map(|a| a.1)).await {
        Ok(r) => {
            if let Some(t) = quien {
                crate::bitacora::anotar(e, "agente", &t, json!({ "complemento": MODELADO }));
            }
            let mut v = resultado_json(r);
            // «--enviar»: si salió bien, lo publica en la sala del turno (imagen, GLB y STL).
            if let (Some(texto), Some(0)) = (p["enviar"].as_str().filter(|t| !t.trim().is_empty()), v["codigo"].as_i64()) {
                v["enviado"] = json!(enviar_a_sala(e, agente, nombre, texto, &v["archivos"]));
            }
            (StatusCode::OK, v)
        }
        Err(m) => (StatusCode::BAD_GATEWAY, json!({ "error": m })),
    }
}

/// Publica el modelo en la sala del turno del agente. Devuelve si se pudo.
fn enviar_a_sala(e: &Estado, agente: i64, nombre: &str, texto: &str, archivos: &Value) -> bool {
    let Some(sala) = crate::peticiones::sala_en_turno(agente) else { return false };
    let mut ids = vec![];
    for a in archivos.as_array().into_iter().flatten() {
        let n = a["nombre"].as_str().unwrap_or("");
        if !["png", "glb", "stl", "3mf", "step"].iter().any(|x| n.ends_with(&format!(".{x}"))) {
            continue;
        }
        let Ok(d) = base64::engine::general_purpose::STANDARD.decode(a["datos"].as_str().unwrap_or("")) else { continue };
        if let Ok(id) = crate::chat::adjunto_interno(e, n, &d) {
            ids.push(id);
        }
    }
    let texto: String = texto.trim().chars().take(4000).collect();
    !ids.is_empty() && crate::chat::publicar_de_agente(e, sala, agente, nombre, &texto, &ids)
}

pub(crate) async fn multimedia_de_agente(e: &Estado, nombre: &str, p: &Value) -> (StatusCode, Value) {
    if crate::complementos::para_agentes(e, MULTIMEDIA).is_none() {
        return no_hay("Multimedia");
    }
    let mut nombres = vec![];
    let mut datos = vec![];
    let mut total = 0usize;
    for a in p["archivos"].as_array().into_iter().flatten().take(50) {
        match archivo_de(a) {
            Ok((n, d)) => {
                total += d.len();
                nombres.push(n);
                datos.push(d);
            }
            Err(m) => return (StatusCode::BAD_REQUEST, json!({ "error": m })),
        }
    }
    if total > MAX_ENTRADA {
        return (StatusCode::PAYLOAD_TOO_LARGE, json!({ "error": format!("Como mucho {} MB por trabajo", MAX_ENTRADA / 1024 / 1024) }));
    }
    let (m, exts) = match leer_media(p, &nombres) {
        Ok(x) => x,
        Err(m) => return (StatusCode::BAD_REQUEST, json!({ "error": m })),
    };
    match multimedia(&m, &exts, datos).await {
        Ok(r) => {
            crate::bitacora::anotar(e, "agente", &format!("{nombre} usó Multimedia ({}) con {}", p["accion"].as_str().unwrap_or(""), nombres.join(", ")), json!({ "complemento": MULTIMEDIA }));
            (StatusCode::OK, resultado_json(r))
        }
        Err(m) => (StatusCode::BAD_GATEWAY, json!({ "error": m })),
    }
}

pub(crate) async fn buscar_de_agente(e: &Estado, nombre: &str, p: &Value) -> (StatusCode, Value) {
    if crate::complementos::para_agentes(e, BUSCADOR).is_none() {
        return no_hay("Buscador");
    }
    let q: String = p["q"].as_str().unwrap_or("").trim().chars().filter(|c| !c.is_control()).take(300).collect();
    if q.is_empty() {
        return (StatusCode::BAD_REQUEST, json!({ "error": "Escribe qué buscar" }));
    }
    let n = p["n"].as_u64().unwrap_or(8).clamp(1, 20) as usize;
    match buscar_en(CONT_BUSCADOR, &q, n).await {
        Ok(v) => {
            crate::bitacora::anotar(e, "agente", &format!("{nombre} buscó «{q}»"), json!({ "complemento": BUSCADOR }));
            (StatusCode::OK, json!({ "resultados": v }))
        }
        Err(m) => (StatusCode::BAD_GATEWAY, json!({ "error": m })),
    }
}

// ---------- Programas de los agentes ----------

/// Lo común de los tres clientes: hablar con el socket.
const PEDIR_JS: &str = r#"function pedir(ruta, cuerpo) {
  return new Promise((ok, mal) => {
    const d = JSON.stringify(cuerpo);
    const r = http.request({ socketPath: '/run/crewdeck/nucleo.sock', path: ruta, method: 'POST',
      headers: { 'content-type': 'application/json', 'content-length': Buffer.byteLength(d) } }, (res) => {
      const partes = [];
      res.on('data', (c) => partes.push(c));
      res.on('end', () => { try { ok(JSON.parse(Buffer.concat(partes).toString())); } catch { ok({ error: 'HTTP ' + res.statusCode }); } });
    });
    r.on('error', mal);
    r.write(d);
    r.end();
  });
}
function leer(f) {
  if (!fs.existsSync(f) || !fs.statSync(f).isFile()) { console.error('No existe: ' + f); process.exit(2); }
  return { nombre: path.basename(f), datos: fs.readFileSync(f).toString('base64') };
}
function guardar(archivos, dir, base) {
  fs.mkdirSync(dir, { recursive: true });
  const hechos = [];
  for (const a of archivos || []) {
    const n = base ? a.nombre.replace(/^(modelo|malla)(?=\.)/, base) : a.nombre;
    fs.writeFileSync(path.join(dir, n), Buffer.from(a.datos, 'base64'));
    hechos.push(path.join(dir, n));
  }
  return hechos;
}
"#;

pub(crate) fn cliente_modelar() -> String {
    format!(
        r#"#!/usr/bin/env node
// crewdeck-modelar: modelos 3D con el complemento «Modelado 3D» de Crewdeck (3dbuildllm, Sculta, OpenSCAD, CadQuery
// y build123d), sin red.
const http = require('http'), fs = require('fs'), path = require('path');
{PEDIR_JS}
const CONSEJOS = {consejos};
const CONSEJOS_CAD = {consejos_cad};
function uso() {{
  console.error([
    'Uso: crewdeck-modelar <archivo.b3d> [--alto-mm N | --mm-por-unidad N] [--sin-imagen] [--salida <carpeta>] [--enviar "texto"]',
    '     crewdeck-modelar <archivo.sculta> [--unidad mm|cm|m|in] [--salida <carpeta>] [--enviar "texto"]',
    '     crewdeck-modelar <archivo.scad | archivo.py> [--sin-imagen] [--salida <carpeta>] [--enviar "texto"]   (OpenSCAD; CadQuery o build123d)',
    '     crewdeck-modelar revisar <malla.glb|.stl|.obj>',
    '     crewdeck-modelar guia b3d [texto]      (guía del lenguaje B3D, o solo las líneas con ese texto)',
    '     crewdeck-modelar guia sculta [tema]    (temas: deform, curves, uv, remesh, scene)',
    '     crewdeck-modelar consejos [cad]        (cad: OpenSCAD, CadQuery y build123d)',
  ].join('\n'));
  process.exit(2);
}}
const a = process.argv.slice(2);
if (!a.length) uso();
(async () => {{
  if (a[0] === 'consejos') return console.log(a[1] === 'cad' ? CONSEJOS_CAD : CONSEJOS);
  if (a[0] === 'guia') {{
    const r = await pedir('/modelar', {{ accion: 'guia', de: a[1] || 'b3d', texto: a[1] === 'b3d' ? a.slice(2).join(' ') : '', tema: a[1] === 'sculta' ? (a[2] || '') : '' }});
    if (r.error) {{ console.error(r.error); process.exit(1); }}
    return console.log(r.informe);
  }}
  if (a[0] === 'revisar') {{
    if (!a[1]) uso();
    const r = await pedir('/modelar', {{ accion: 'revisar', archivo: leer(a[1]) }});
    if (r.error) {{ console.error(r.error); process.exit(1); }}
    console.log(r.informe);
    process.exit(r.codigo === 0 ? 0 : 1);
  }}
  const p = {{ accion: 'modelar' }};
  let salida = '', archivo = '';
  for (let i = 0; i < a.length; i++) {{
    const x = a[i];
    if (x === '--alto-mm') p.alto_mm = Number(a[++i]);
    else if (x === '--mm-por-unidad') p.mm_por_unidad = Number(a[++i]);
    else if (x === '--sin-imagen') p.sin_imagen = true;
    else if (x === '--unidad') p.unidad = a[++i];
    else if (x === '--salida') salida = a[++i] || '';
    else if (x === '--enviar') p.enviar = a[++i] || '';
    else if (!archivo && !x.startsWith('--')) archivo = x;
    else uso();
  }}
  if (!archivo) uso();
  p.archivo = leer(archivo);
  console.error('Modelando en Crewdeck (sin red)…');
  const r = await pedir('/modelar', p);
  if (r.error) {{ console.error(r.error); process.exit(1); }}
  console.log(r.informe);
  const base = path.basename(archivo).replace(/\.[^.]+$/, '');
  const hechos = guardar(r.archivos, salida || path.dirname(archivo), base);
  if (hechos.length) console.log('\nArchivos: ' + hechos.join(', '));
  if (p.enviar) console.log(r.enviado ? 'Publicado en la sala.' : 'No se publicó en la sala (solo durante un turno y si salió bien).');
  if (r.codigo === 3 && /\.sculta$/i.test(archivo)) console.log('RESULTADO: la malla no es cerrada o un corte quedó aproximado (no se exportó)');
  process.exit(r.codigo === 0 ? 0 : 1);
}})().catch((e) => {{ console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); }});
"#,
        consejos = serde_json::to_string(CONSEJOS_B3D).unwrap_or_default(),
        consejos_cad = serde_json::to_string(CONSEJOS_CAD).unwrap_or_default()
    )
}

pub(crate) fn cliente_multimedia() -> String {
    format!(
        r#"#!/usr/bin/env node
// crewdeck-multimedia: imágenes, video, audio y PDF con el complemento «Multimedia» de Crewdeck, sin red.
const http = require('http'), fs = require('fs'), path = require('path');
{PEDIR_JS}
function uso() {{
  console.error([
    'Uso: crewdeck-multimedia quitar-fondo <imagen>',
    '     crewdeck-multimedia convertir <archivo> <formato>      (mp4, webm, mkv, mp3, ogg, opus, wav, flac, m4a, gif, png, jpg, webp)',
    '     crewdeck-multimedia recortar <video|audio> <inicio> <duración>   (segundos o 1:30)',
    '     crewdeck-multimedia fotograma <video> <momento>',
    '     crewdeck-multimedia pdf-texto <pdf>',
    '     crewdeck-multimedia pdf-imagenes <pdf> [--dpi N]',
    '     crewdeck-multimedia pdf-unir <a.pdf> <b.pdf> […]',
    '     Opción común: --salida <carpeta> (por defecto, la del primer archivo)',
  ].join('\n'));
  process.exit(2);
}}
let a = process.argv.slice(2);
let salida = '';
const i = a.indexOf('--salida');
if (i >= 0) {{ salida = a[i + 1] || ''; if (!salida) uso(); a.splice(i, 2); }}
const accion = a.shift();
if (!accion) uso();
const p = {{ accion }};
let archivos = [];
if (accion === 'convertir') {{ archivos = [a[0]]; p.formato = a[1]; if (!a[1] || a.length !== 2) uso(); }}
else if (accion === 'recortar') {{ archivos = [a[0]]; p.inicio = a[1]; p.duracion = a[2]; if (a.length !== 3) uso(); }}
else if (accion === 'fotograma') {{ archivos = [a[0]]; p.en = a[1] || '0'; if (a.length < 1 || a.length > 2) uso(); }}
else if (accion === 'pdf-imagenes') {{ const d = a.indexOf('--dpi'); if (d >= 0) {{ p.dpi = Number(a[d + 1]); a.splice(d, 2); }} archivos = a; if (a.length !== 1) uso(); }}
else if (accion === 'pdf-unir') archivos = a;
else {{ archivos = a; if (a.length !== 1) uso(); }}
if (!archivos.length || archivos.some((x) => !x)) uso();
(async () => {{
  p.archivos = archivos.map(leer);
  console.error('Trabajando en Crewdeck (sin red)…');
  const r = await pedir('/multimedia', p);
  if (r.error) {{ console.error(r.error); process.exit(1); }}
  if (r.informe) console.log(r.informe);
  const base = path.basename(archivos[0]).replace(/\.[^.]+$/, '');
  const dir = salida || path.dirname(archivos[0]);
  const hechos = guardar((r.archivos || []).map((x) => ({{ ...x, nombre: base + '-' + x.nombre }})), dir, '');
  console.log(hechos.length ? 'Archivos: ' + hechos.join(', ') : 'No salió ningún archivo.');
  process.exit(r.codigo === 0 && hechos.length ? 0 : 1);
}})().catch((e) => {{ console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); }});
"#
    )
}

pub(crate) const CLIENTE_BUSCAR: &str = r#"#!/usr/bin/env node
// crewdeck-buscar: busca en internet con el buscador de Crewdeck (SearXNG). Solo da resultados; no abre páginas.
const http = require('http');
const a = process.argv.slice(2);
let n = 8, json = false;
const q = [];
for (let i = 0; i < a.length; i++) {
  if (a[i] === '-n') n = Number(a[++i]) || 8;
  else if (a[i] === '--json') json = true;
  else q.push(a[i]);
}
if (!q.length) { console.error('Uso: crewdeck-buscar "<qué buscar>" [-n 8] [--json]'); process.exit(2); }
const d = JSON.stringify({ q: q.join(' '), n });
const r = http.request({ socketPath: '/run/crewdeck/nucleo.sock', path: '/buscar', method: 'POST',
  headers: { 'content-type': 'application/json', 'content-length': Buffer.byteLength(d) } }, (res) => {
  const partes = [];
  res.on('data', (c) => partes.push(c));
  res.on('end', () => {
    let v;
    try { v = JSON.parse(Buffer.concat(partes).toString()); } catch { v = { error: 'HTTP ' + res.statusCode }; }
    if (v.error) { console.error(v.error); process.exit(1); }
    if (json) return console.log(JSON.stringify(v.resultados, null, 2));
    if (!v.resultados.length) return console.log('Sin resultados.');
    v.resultados.forEach((x, i) => console.log(`${i + 1}. ${x.titulo}\n   ${x.url}${x.resumen ? '\n   ' + x.resumen : ''}\n`));
  });
});
r.on('error', (e) => { console.error('No se pudo hablar con Crewdeck: ' + e.message); process.exit(1); });
r.write(d);
r.end();
"#;

/// La sección de las reglas de los agentes para cada herramienta que tengan.
pub(crate) fn instrucciones(modelado: bool, buscador: bool, multimedia: bool) -> String {
    let mut s = String::new();
    if modelado {
        s.push_str("\n# Modelado 3D\n\nPara hacer modelos 3D escribe el modelo en código y procésalo con `/run/crewdeck/crewdeck-modelar <archivo>`: `.b3d` (3dbuildllm: formas orgánicas y decorativas), `.sculta` (Sculta: piezas mecánicas en milímetros), `.scad` (OpenSCAD) o `.py` con CadQuery o build123d (piezas en mm que además salen en STEP; deja la pieza en `resultado = ...`; `crewdeck-modelar consejos cad`). Con OpenSCAD, CadQuery y build123d también salen el `.3mf` y una revisión para la impresora A1 mini (medidas, malla cerrada, si cabe). Te devuelve el informe (errores, avisos y contratos) y deja junto al archivo la imagen `.png` y las mallas (`.glb`, `.stl`; Sculta también `.3mf` y un plano `.svg`). Antes de empezar lee la guía (`crewdeck-modelar guia b3d [texto]` o `guia sculta [tema]`) y `crewdeck-modelar consejos`. Corrige hasta que no haya fallos y mira la imagen antes de decir que está listo. Con `--enviar \"texto\"` lo publica en la sala (imagen, GLB y STL) si salió bien. Corre sin red.\n");
    }
    if buscador {
        s.push_str("\n# Buscador\n\nPara buscar en internet usa `/run/crewdeck/crewdeck-buscar \"<qué buscar>\" [-n 8]`: te da títulos, direcciones y un resumen de cada resultado. No abre páginas: para leer una, el sitio tiene que estar en Salida a internet (si no lo está, pídeselo al usuario). No busques datos privados de la casa ni de nadie.\n");
    }
    if multimedia {
        s.push_str("\n# Multimedia\n\nPara imágenes, video, audio y PDF usa `/run/crewdeck/crewdeck-multimedia`: `quitar-fondo <imagen>`, `convertir <archivo> <formato>`, `recortar <archivo> <inicio> <duración>`, `fotograma <video> <momento>`, `pdf-texto <pdf>`, `pdf-imagenes <pdf>` y `pdf-unir <a.pdf> <b.pdf>…` (opción `--salida <carpeta>`). Corre sin red, hasta 100 MB por trabajo; el resultado queda junto al primer archivo.\n");
    }
    s
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Para probar la imagen a mano: `cargo test volcar_dockerfile_modelado -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn volcar_dockerfile_modelado() {
        println!("-----8<-----\n{}-----8<-----", dockerfile_modelado());
    }

    #[test]
    fn modelar_ordenes_fijas() {
        let m = leer_modelar(&json!({ "accion": "modelar", "alto_mm": 50 }), Some("gato.B3D")).unwrap();
        assert_eq!(m, Modelar::B3d { alto_mm: Some(50.0), mm_por_unidad: None, sin_imagen: false });
        assert_eq!(orden_modelar(&m), s(&["node", "/opt/modelo3d/modelo3d.mjs", "/tmp/t/modelo.b3d", "--salida", "/tmp/t/out", "--alto-mm", "50"]));
        let m = leer_modelar(&json!({}), Some("soporte.sculta")).unwrap();
        assert_eq!(m, Modelar::Sculta { unidad: "mm".into() });
        assert!(orden_modelar(&m).ends_with(&["/tmp/t/modelo.sculta".to_string()]));
        assert_eq!(orden_modelar(&leer_modelar(&json!({ "accion": "revisar" }), Some("a.STL")).unwrap()), s(&["sculta", "inspect", "/tmp/t/malla.stl"]));
        // OpenSCAD y Python: guion fijo, el nombre del agente no aparece.
        let m = leer_modelar(&json!({ "sin_imagen": true }), Some("taza; rm -rf.scad")).unwrap();
        assert_eq!(m, Modelar::Scad { sin_imagen: true });
        let o = orden_modelar(&m);
        assert!(o[2].contains("/tmp/t/modelo.scad") && o[2].ends_with(" --sin-imagen") && !o[2].contains("taza"));
        let m = leer_modelar(&json!({}), Some("pieza.PY")).unwrap();
        assert_eq!(m, Modelar::Python { sin_imagen: false });
        assert!(orden_modelar(&m)[2].contains("cad.py /tmp/t/modelo.py /tmp/t/out"));
        assert_eq!(orden_modelar(&leer_modelar(&json!({ "accion": "guia", "de": "sculta", "tema": "uv" }), None).unwrap()), s(&["sculta", "spec", "--topic", "uv"]));
        for (p, n) in [
            (json!({ "accion": "modelar" }), Some("a.txt")),
            (json!({ "accion": "modelar" }), None),
            (json!({ "accion": "modelar", "alto_mm": -1 }), Some("a.b3d")),
            (json!({ "accion": "modelar", "alto_mm": "50; rm -rf /" }), Some("a.b3d")),
            (json!({ "accion": "modelar", "alto_mm": 5, "mm_por_unidad": 4 }), Some("a.b3d")),
            (json!({ "accion": "modelar", "unidad": "--help" }), Some("a.sculta")),
            (json!({ "accion": "guia", "de": "sculta", "tema": "--out=/etc" }), None),
            (json!({ "accion": "revisar" }), Some("a.b3d")),
            (json!({ "accion": "otra" }), Some("a.b3d")),
        ] {
            assert!(leer_modelar(&p, n).is_err(), "{p} {n:?}");
        }
    }

    #[test]
    fn multimedia_ordenes_fijas() {
        let (m, e) = leer_media(&json!({ "accion": "convertir", "formato": "MP3" }), &["vid eo;rm.mov".into()]).unwrap();
        assert_eq!(m, Media::Convertir("mp3".into()));
        assert_eq!(orden_media(&m, &e), s(&["ffmpeg", "-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i", "/tmp/t/entrada1.mov", "/tmp/t/out/convertido.mp3"]));
        let (m, e) = leer_media(&json!({ "accion": "pdf-unir" }), &["a.pdf".into(), "b.PDF".into()]).unwrap();
        assert_eq!(orden_media(&m, &e), s(&["qpdf", "--empty", "--pages", "/tmp/t/entrada1.pdf", "/tmp/t/entrada2.pdf", "--", "/tmp/t/out/unido.pdf"]));
        let (m, _) = leer_media(&json!({ "accion": "recortar", "inicio": "1:30", "duracion": "10.5" }), &["x.mp4".into()]).unwrap();
        assert_eq!(m, Media::Recortar { inicio: "1:30".into(), duracion: "10.5".into() });
        for (p, n) in [
            (json!({ "accion": "convertir", "formato": "exe" }), vec!["a.mp4"]),
            (json!({ "accion": "convertir", "formato": "mp3" }), vec!["a.exe"]),
            (json!({ "accion": "quitar-fondo" }), vec!["a.png", "b.png"]),
            (json!({ "accion": "recortar", "inicio": "-1", "duracion": "5" }), vec!["a.mp4"]),
            (json!({ "accion": "recortar", "inicio": "1", "duracion": "5 -f" }), vec!["a.mp4"]),
            (json!({ "accion": "fotograma", "en": "1;reboot" }), vec!["a.mp4"]),
            (json!({ "accion": "pdf-imagenes", "dpi": 5000 }), vec!["a.pdf"]),
            (json!({ "accion": "pdf-unir" }), vec!["a.pdf"]),
            (json!({ "accion": "pdf-unir" }), vec!["a.pdf", "b.txt"]),
            (json!({ "accion": "borrar" }), vec!["a.pdf"]),
        ] {
            let n: Vec<String> = n.into_iter().map(String::from).collect();
            assert!(leer_media(&p, &n).is_err(), "{p} {n:?}");
        }
        assert!(tiempo_valido("90") && tiempo_valido("00:01:30.5") && !tiempo_valido("") && !tiempo_valido("1:2:3:4") && !tiempo_valido("1e3"));
    }

    #[test]
    fn tar_de_ida_y_vuelta() {
        let t = hacer_tar(&[("modelo.b3d".into(), b"box".to_vec())]).unwrap();
        assert_eq!(leer_tar(&t), vec![("modelo.b3d".to_string(), b"box".to_vec())]);
        // Lo que vuelve: solo archivos normales y con nombres limpios.
        let mut b = tar::Builder::new(Vec::new());
        for (n, d) in [("./ok.png", "x"), ("sub/dos.stl", "y"), (".oculto", "z"), ("mal nombre.png", "w")] {
            let mut h = tar::Header::new_gnu();
            h.set_size(d.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, n, d.as_bytes()).unwrap();
        }
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        b.append_link(&mut h, "enlace.png", "/etc/passwd").unwrap();
        let v = leer_tar(&b.into_inner().unwrap());
        let n: Vec<&str> = v.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(n, vec!["dos.stl", "ok.png"]);
        assert!(leer_tar(b"no es un tar").is_empty());
    }

    #[test]
    fn buscador() {
        assert_eq!(codificar("gatos y 'perros'&x=1"), "gatos%20y%20%27perros%27%26x%3D1");
        let v = json!({ "results": [
            { "title": "Uno", "url": "https://a.com", "content": "hola   mundo", "engine": "ddg" },
            { "title": "Malo", "url": "javascript:alert(1)" },
            { "title": "Dos", "url": "http://b.com" },
        ] });
        let r = resultados(&v, 10);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0]["resumen"], "hola mundo");
        assert_eq!(resultados(&v, 1).len(), 1);
        assert!(ajustes_buscador().contains("- json") && ajustes_buscador() != ajustes_buscador(), "cada instalación con su clave");
    }

    #[test]
    fn imagenes_desde_su_codigo() {
        let d = dockerfile_modelado();
        assert!(d.contains(COMMIT_3D) && d.contains(COMMIT_SCULTA) && d.contains("github.com/o-bin/3dbuildllm") && d.contains("github.com/wrong-nebula/sculta"));
        assert!(!d.contains("local/caja") && !d.contains("local/sculta") && !d.contains("local/modelo3d"), "no depende de imágenes de casa");
        assert!(matches!(pasos(MODELADO)[0].1, Paso::Construir { .. }) && pasos("otra").is_empty());
        assert!(instrucciones(true, false, true).contains("crewdeck-modelar") && !instrucciones(true, false, true).contains("crewdeck-buscar"));
        assert!(cliente_modelar().contains("Consejos para modelar con B3D") && cliente_multimedia().starts_with("#!/usr/bin/env node"));
    }
}
