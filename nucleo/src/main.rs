//! Crewdeck: tu servidor y tus agentes de IA, en un solo lugar.
//! Licencia AGPL v3. Órdenes: servir, codigo, diagnostico, version.

mod acceso_agente;
mod hora;
mod docker_vigilado;
mod salida;
mod tls;
mod portero;
mod firma;
mod accesos;
mod motores;
mod idiomas;
mod instalar;
mod actualizar;
mod agentes;
mod intermediario;
mod tunel;
mod traspaso;
mod monitor;
mod android;
mod android_apps;
mod avisos;
mod pwa;
mod emparejar;
mod archivos;
mod comprimidos;
mod estante;
mod indice;
mod etiquetas;
mod smb;
mod usuarios;
mod red;
mod raid;
mod tienda;
mod cortafuegos;
mod peticiones;
mod tipos_orden;
mod telegram;
mod monitoreo;
mod energia;
mod salud;
mod docker_equipos;
mod ups;
mod equipo_agente;
mod notas;
mod plataforma;
mod respaldos;
mod router;
mod tailscale;
mod forgejo;
mod vpn_ws;
mod vms;
mod vms_agentes;
mod vms_crear;
mod vms_importar;
mod vms_pantalla;
mod vms_instantaneas;
mod vpn;
mod sedes;
mod bitacora;
mod busqueda_ia;
mod modo_equipo;
mod ayudante;
mod boveda;
mod guardia;
mod quien;
mod columnas;
mod bajo;
mod crudo;
mod recuperacion;
mod seguridad;
mod api;
mod chat;
mod cierre;
mod cloudflare;
mod datos;
mod despliegues;
mod tareas;
mod chat_app;
mod computadoras;
mod copias;
mod personalizacion;
mod nfs;
mod remotas;
mod complementos;
mod herramientas;
mod codigo;
mod tienda_equipos;
mod codigo_versiones;
mod apps_remotas;
mod tienda_codigo;
mod codigo_agentes;
mod docker_agentes;
mod apps_agentes;
mod dispositivos;
mod sincronizar;
mod ia_local;
mod ia_equipo;
mod sshd;
mod nubes;
mod ocultos;
mod miniaturas;
mod discos;
mod dlna;
mod docker;
mod equipos;
mod git;
mod respaldo;
mod sistema;
mod terminal;
mod totp;
mod web;

use std::net::SocketAddr;
use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct Config {
    pub datos: PathBuf,
    pub puerto: u16,
}

fn uso() -> ! {
    eprintln!(
        "Crewdeck {VERSION}\n\n\
         Uso: crewdeck <orden> [opciones]\n\n\
         Órdenes:\n  \
         servir        Arranca el servicio web (lo usa crewdeck.service)\n  \
         codigo        Muestra el código de primer arranque\n  \
         diagnostico   Revisa el servicio, el puerto y los datos\n  \
         quitar-totp U Quita la verificación en dos pasos del usuario U (si perdió el móvil)\n  \
         abrir-respaldo A S  Descifra el respaldo A en el archivo S (.tar.gz); pide la contraseña\n  \
         desinstalar   Quita Crewdeck (pregunta antes de borrar los datos)\n  \
         instalar-cloudflared   Instala cloudflared para el acceso desde fuera (con sudo)\n  \
         instalar-vms  Instala QEMU y libvirt para las máquinas virtuales (con sudo)\n  \
         portero-olvidar-clave  Olvida la contraseña y el código que guardó el portero de Docker (con sudo)\n  \
         portero-codigo  Da de alta (o cambia) el código del portero de Docker, sin que lo vea el núcleo (con sudo)\n  \
         portero-anclas  Monta las anclas de carpetas de los contenedores (lo llama Docker al arrancar)\n  \
         blindado estado|activar|desactivar  Modo blindado (con sudo). «desactivar» es la salida de emergencia:\n  \
                       pide la contraseña de un administrador de Crewdeck y deja un aviso\n  \
         secretos abrir  Abre la bóveda bloqueada (PIN del TPM o clave de recuperación), desde el servidor (con sudo)\n  \
         tienda clave <carpeta>             Crea la clave para firmar una tienda de apps (fuera del repositorio)\n  \
         tienda firmar <repo> <clave>       Firma el índice de una tienda (crewdeck-indice.json y su .minisig)\n  \
         firmar-version <json> <clave>      Firma el version.json de una versión (version.json.minisig)\n  \
         equipo        Agente de equipo (otro equipo administrado desde Crewdeck):\n  \
           equipo codigo        Código de 6 números para vincularlo desde «Encontrados en tu red»\n  \
           equipo desconectar   Lo desvincula de su Crewdeck (vuelve a anunciarse)\n  \
           equipo desinstalar   Avisa a su Crewdeck y quita el agente\n  \
           equipo vincular URL CODIGO  Vincular a mano con un código del panel\n  \
         version       Muestra la versión\n\n\
         Opciones:\n  \
         --datos DIR   Carpeta de datos (por defecto /var/lib/crewdeck)\n  \
         --puerto N    Puerto web (por defecto 8080)"
    );
    std::process::exit(2)
}

fn leer_config(args: &[String]) -> Config {
    let mut c = Config {
        datos: std::env::var("CREWDECK_DATOS").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/var/lib/crewdeck")),
        puerto: std::env::var("CREWDECK_PUERTO").ok().and_then(|p| p.parse().ok()).unwrap_or(8080),
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--datos" => { i += 1; c.datos = PathBuf::from(args.get(i).unwrap_or_else(|| uso())); }
            "--puerto" => { i += 1; c.puerto = args.get(i).and_then(|p| p.parse().ok()).unwrap_or_else(|| uso()); }
            _ => uso(),
        }
        i += 1;
    }
    c
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let orden = args.first().cloned().unwrap_or_default();
    let resto = if args.is_empty() { &[][..] } else { &args[1..] };
    match orden.as_str() {
        "servir" => servir(leer_config(resto)),
        // Lo llama git (GIT_ASKPASS) para pedir el usuario o el token al núcleo (nunca por el entorno).
        "git-askpass" => std::process::exit(git::pide::cliente(resto.first().map(String::as_str).unwrap_or(""))),
        "ayudante" => ayudante::servir(),
        "equipo" => modo_equipo::main(resto),
        // El proxy de salida de los agentes (contenedor crewdeck-salida).
        "salida" => salida::main(resto),
        // Lo lanza el ayudante (root) con systemd-run: un trabajo de respaldo con restic.
        "respaldo-trabajo" => respaldos::trabajo_main(resto),
        // También lo lanza el ayudante: un botón «Instalar» del panel.
        "instalar-componente" => instalar::trabajo_main(resto),
        // También lo lanza el ayudante: «Actualizar» en Ajustes → Actualizaciones.
        "actualizar-trabajo" => actualizar::trabajo_main(resto),
        // Al preparar una versión: firma su version.json con la clave de las actualizaciones.
        "firmar-version" => match actualizar::firmar_cli(resto) {
            Ok(m) => println!("{m}"),
            Err(m) => { eprintln!("{m}"); std::process::exit(1) }
        },
        // Lo llama Samba antes de abrir una carpeta compartida: falla si su disco no está montado.
        // Con el nombre del recurso, también que su ruta siga siendo la carpeta real que se compartió.
        "smb-comprobar" => std::process::exit(if smb::comprobar_al_conectar(resto) { 0 } else { 1 }),
        "codigo" => codigo(leer_config(resto)),
        // Las unidades de systemd van dentro del binario (que el instalador ya comprobó con la suma fijada): antes se
        // bajaban por http sin comprobar y su ExecStart corre como root (segunda auditoría 2026-12).
        "unidad" => match resto.first().map(String::as_str) {
            Some("crewdeck.service") => print!("{}", include_str!("../../instalador/crewdeck.service")),
            Some("crewdeck-ayudante.service") => print!("{}", include_str!("../../instalador/crewdeck-ayudante.service")),
            _ => {
                eprintln!("Uso: crewdeck unidad crewdeck.service|crewdeck-ayudante.service");
                std::process::exit(2)
            }
        },
        // El mismo desinstalador que instalador/desinstalar.sh (pregunta antes de borrar los datos).
        "desinstalar" => {
            let st = std::process::Command::new("bash").arg("-c").arg(include_str!("../../instalador/desinstalar.sh")).status();
            std::process::exit(st.ok().and_then(|s| s.code()).unwrap_or(1))
        }
        "diagnostico" => diagnostico(leer_config(resto)),
        // El ayudante root no tiene red: cloudflared lo instala el administrador una vez con sudo (como WireGuard).
        "instalar-cloudflared" => instalar_con_root(
            "instalar-cloudflared",
            || tunel::atender_root("tunel_instalar", &serde_json::json!({})),
            |_| println!("cloudflared instalado. Vuelve a Crewdeck: Ajustes → Acceso desde fuera."),
        ),
        "instalar-vms" => instalar_con_root(
            "instalar-vms",
            || {
                println!("Instalando QEMU y libvirt (unos minutos)…");
                vms::atender_root("vm_instalar", &serde_json::json!({}))
            },
            |r| match r["ayuda"].as_str() {
                Some(a) => println!("QEMU y libvirt instalados, pero falta algo: {a}"),
                None => println!("Listo. Vuelve a Crewdeck: Máquinas virtuales."),
            },
        ),
        "quitar-totp" => {
            let Some(u) = resto.first().filter(|u| !u.starts_with("--")) else { uso() };
            let c = leer_config(&resto[1..]);
            match datos::Datos::abrir(&c.datos) {
                Ok(d) if d.totp_quitar(u) => println!("Listo: «{u}» ya puede entrar solo con su contraseña. Que vuelva a activarla en Ajustes."),
                Ok(_) => { eprintln!("No existe el usuario «{u}»."); std::process::exit(1) }
                Err(e) => { eprintln!("No se pudo abrir la carpeta de datos {}: {e}", c.datos.display()); std::process::exit(1) }
            }
        }
        "abrir-respaldo" => match (resto.first(), resto.get(1)) {
            (Some(a), Some(b)) => match respaldo::abrir_desde_terminal(a, b) {
                Ok(()) => println!("Listo: {b} (un .tar.gz con crewdeck.json, la memoria y lo demás)."),
                Err(m) => { eprintln!("{m}"); std::process::exit(1) }
            },
            _ => uso(),
        },
        // Por el ayudante (que tiene el estado en memoria); si no está en marcha, directamente en el archivo.
        "portero-olvidar-clave" => instalar_con_root(
            "portero-olvidar-clave",
            || match pedir_ayudante("portero_olvidar_clave", serde_json::json!({})) {
                Err(m) if m == "no está en marcha" => portero::olvidar_clave_root().map(|_| serde_json::Value::Null),
                x => x,
            },
            |_| println!("Listo: la próxima autorización de un permiso especial de Docker guardará la contraseña de quien la dé y volverá a dar de alta el código del portero."),
        ),
        // El código del portero (segunda auditoría): un TOTP cuyo secreto solo guarda el ayudante. Darlo de alta aquí
        // es lo más seguro: el núcleo no lo ve nunca.
        "portero-codigo" => instalar_con_root(
            "portero-codigo",
            || pedir_ayudante("portero_codigo_nuevo", serde_json::json!({})).map_err(|m| format!("El ayudante del sistema {m}")),
            |v| {
                println!("Código del portero de Docker (para autorizar permisos especiales de contenedores).");
                println!("Añádelo a tu app de autenticación (Aegis, Google Authenticator…) con este QR o con la clave:\n");
                if let Some(u) = v["uri"].as_str() {
                    if let Ok(q) = qrcode::QrCode::new(u.as_bytes()) {
                        println!("{}", q.render::<qrcode::render::unicode::Dense1x2>().quiet_zone(true).build());
                    }
                    println!("Clave: {}\nEnlace: {u}\n", v["secreto"].as_str().unwrap_or(""));
                }
                println!("Cada vez que Crewdeck pida «el código del portero», escribe el que te dé esa entrada. El código anterior (si lo había) ya no vale.");
            },
        ),
        // Lo llama el drop-in de docker.service (ExecStartPre) antes de que Docker arranque contenedores.
        "portero-anclas" => instalar_con_root("portero-anclas", portero::anclas_root, |_| ()),
        "blindado" => blindado_cli(resto),
        "secretos" => secretos_cli(resto),
        // Para quien mantiene una tienda de apps: crear su clave y firmar el índice (DISENO §5.18).
        "tienda" => match tienda::cli(resto) {
            Ok(m) => println!("{m}"),
            Err(m) => { eprintln!("{m}"); std::process::exit(1) }
        },
        "version" | "--version" | "-V" => println!("crewdeck {VERSION}"),
        _ => uso(),
    }
}

fn instalar_con_root(orden: &str, hacer: impl FnOnce() -> Result<serde_json::Value, String>, bien: impl FnOnce(&serde_json::Value)) {
    if !std::fs::read_to_string("/proc/self/status").is_ok_and(|s| s.lines().any(|l| l.starts_with("Uid:") && l.split_whitespace().nth(1) == Some("0"))) {
        eprintln!("Hace falta root: sudo crewdeck {orden}");
        std::process::exit(1)
    }
    match hacer() {
        Ok(v) => bien(&v),
        Err(m) => { eprintln!("{m}"); std::process::exit(1) }
    }
}

fn servir(c: Config) {
    // Nadie (ni root) puede volcar la memoria del núcleo: ni core dumps ni /proc/<pid>/mem (siempre; no cuesta nada).
    guardia::no_volcable();
    seguridad::perro_guardian();
    portero::usar_si_hay();
    // Bóveda de secretos: espera al ayudante y mira si el TPM entregó la llave (si no, modo bloqueado).
    seguridad::esperar_boveda(&c.datos);
    let bd = match datos::Datos::abrir(&c.datos) {
        Ok(b) => b,
        Err(e) => { eprintln!("No se pudo abrir la carpeta de datos {}: {e}", c.datos.display()); std::process::exit(1) }
    };
    if let Err(e) = bd.preparar_primer_arranque(&c.datos) {
        eprintln!("No se pudo preparar el primer arranque: {e}");
        std::process::exit(1)
    }
    // Secretos de la base de datos (TOTP, claves de equipos, sede central) cifrados con la llave de la bóveda.
    let n = columnas::migrar(&bd.c());
    if n > 0 {
        eprintln!("Se cifraron {n} secretos que estaban en claro en la base de datos");
    }
    let ip = match plataforma::escucha(std::env::var("CREWDECK_ESCUCHA").ok().as_deref(), plataforma::es_android(), bd.hay_usuarios()) {
        Ok(ip) => ip,
        Err(e) => { eprintln!("{e}"); std::process::exit(1) }
    };
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
    rt.block_on(async move {
        let estado = api::Estado::nuevo(c.clone(), bd);
        api::al_arrancar(estado.clone());
        miniaturas::limpieza(estado.clone());
        intermediario::arrancar(estado.clone(), ip);
        // Ninguna otra página puede meter el panel en un marco (clickjacking); dentro del propio panel sí.
        let est_chat = estado.clone();
        let est_apagar = estado.clone();
        let est_web = estado.clone();
        let app = api::rutas(estado)
            .fallback(move |uri: axum::http::Uri, h: axum::http::HeaderMap| {
                let d = est_web.0.datos.ajuste("tunel_dominio_apps").filter(|d| !d.is_empty());
                let pwa = pwa::instalable_aqui(&est_web, &h);
                web::servir(uri, h, d, pwa)
            })
            .layer(axum::middleware::map_response(|mut r: axum::response::Response| async move {
                r.headers_mut().entry(axum::http::header::X_FRAME_OPTIONS).or_insert(axum::http::HeaderValue::from_static("SAMEORIGIN"));
                r
            }))
            // Las apps de «Mis apps» viven en otro puerto del mismo sitio: nada que cambie algo puede venir de ellas.
            .layer(axum::middleware::from_fn(plataforma::capa))
            // Por el dominio de Crewdeck Chat, solo el chat (encargo 52).
            .layer(axum::middleware::from_fn_with_state(est_chat, chat_app::capa))
            .layer(axum::middleware::from_fn(intermediario::mismo_origen))
            // Detrás del túnel, la IP real del visitante (para los intentos fallidos).
            .layer(axum::middleware::from_fn(tunel::ip_real))
            .layer(axum::middleware::from_fn(cierre::capa))
            // Lo primero: marcar si la conexión va cifrada y llevar las páginas de http a https.
            .layer(axum::middleware::from_fn(tls::capa));
        let dir = SocketAddr::new(ip, c.puerto);
        let escucha = match tokio::net::TcpListener::bind(dir).await {
            Ok(l) => l,
            Err(e) => { eprintln!("No se pudo usar el puerto {}: {e}", c.puerto); std::process::exit(1) }
        };
        // HTTPS y HTTP en el mismo puerto (revisión externa, punto 7). Si no se puede preparar, solo HTTP como antes.
        let tls = match tls::preparar(&c.datos) {
            Ok(t) => Some(t),
            Err(m) => {
                eprintln!("HTTPS no disponible ({m}): el panel sigue solo por http");
                None
            }
        };
        // tap_io: así axum da la IP de quien conecta (ConnectInfo) también con esta escucha propia.
        let escucha = axum::serve::ListenerExt::tap_io(tls::Doble::nuevo(escucha, tls), |_| {});
        println!("Crewdeck {VERSION} escuchando en https://{dir} (y http, que lleva a https)");
        // systemd detiene el servicio con SIGTERM; Ctrl+C (SIGINT) al probar a mano.
        let datos_dir = c.datos.clone();
        let apagar = async move {
            let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("señal");
            tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = term.recv() => {} }
            seguridad::al_detener(&est_apagar).await;
            if let Err(m) = git::guardar_memoria(&datos_dir, "Guardado al detener Crewdeck").await {
                eprintln!("No se pudo guardar la memoria: {m}");
            }
            cierre::empezar();
        };
        axum::serve(escucha, app.into_make_service_with_connect_info::<SocketAddr>())
            .with_graceful_shutdown(apagar)
            .await
            .expect("servidor");
    });
}

/// Lee una línea de la terminal sin enseñarla (contraseñas).
fn leer_oculto(pregunta: &str) -> String {
    use std::io::Write;
    eprint!("{pregunta}");
    let _ = std::io::stderr().flush();
    let tty = std::process::Command::new("stty").arg("-echo").stdin(std::process::Stdio::inherit()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    let mut l = String::new();
    let _ = std::io::stdin().read_line(&mut l);
    if tty {
        let _ = std::process::Command::new("stty").arg("echo").stdin(std::process::Stdio::inherit()).status();
        eprintln!();
    }
    l.trim_end_matches(['\n', '\r']).to_string()
}

fn leer_linea(pregunta: &str) -> String {
    use std::io::Write;
    eprint!("{pregunta}");
    let _ = std::io::stderr().flush();
    let mut l = String::new();
    let _ = std::io::stdin().read_line(&mut l);
    l.trim().to_string()
}

/// Pedido al ayudante desde la terminal (root): sin tokio.
fn pedir_ayudante(accion: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
    use std::io::{BufRead, BufReader, Write};
    let mut s = std::os::unix::net::UnixStream::connect(ayudante::SOCKET).map_err(|_| "no está en marcha".to_string())?;
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(180)));
    s.write_all(format!("{}\n", serde_json::json!({ "accion": accion, "args": args })).as_bytes()).map_err(|e| e.to_string())?;
    let mut l = String::new();
    BufReader::new(s).read_line(&mut l).map_err(|e| e.to_string())?;
    let v: serde_json::Value = serde_json::from_str(&l).map_err(|_| "respuesta no válida".to_string())?;
    match v["error"].as_str() {
        Some(m) => Err(m.to_string()),
        None => Ok(v["ok"].clone()),
    }
}

/// `sudo crewdeck secretos abrir`: con la bóveda bloqueada (PIN del TPM al arrancar, o el TPM no entregó la llave),
/// la abre desde la terminal del servidor con el PIN o la clave de recuperación. Para cuando ningún administrador puede
/// entrar en la web (su código TOTP también está en la bóveda).
fn secretos_cli(resto: &[String]) {
    if resto.first().map(String::as_str) != Some("abrir") {
        uso();
    }
    if !std::fs::read_to_string("/proc/self/status").is_ok_and(|s| s.lines().any(|l| l.starts_with("Uid:") && l.split_whitespace().nth(1) == Some("0"))) {
        eprintln!("Hace falta root: sudo crewdeck secretos abrir");
        std::process::exit(1)
    }
    let est = pedir_ayudante("boveda_estado", serde_json::json!({})).unwrap_or_default();
    if !est["bloqueada"].is_string() {
        println!("Los secretos no están bloqueados.");
        return;
    }
    let r = if est["pide_pin"] == true {
        let pin = leer_oculto("PIN del TPM (vacío para usar la clave de recuperación): ");
        if pin.is_empty() {
            pedir_ayudante("boveda_desbloquear", serde_json::json!({ "palabras": leer_oculto("Las 24 palabras de la clave de recuperación: ") }))
        } else {
            pedir_ayudante("boveda_pin", serde_json::json!({ "pin": pin }))
        }
    } else {
        pedir_ayudante("boveda_desbloquear", serde_json::json!({ "palabras": leer_oculto("Las 24 palabras de la clave de recuperación: ") }))
    };
    match r {
        Ok(_) => {
            println!("Secretos abiertos. Crewdeck se reinicia para verlos.");
            let _ = std::process::Command::new("systemctl").args(["restart", "crewdeck"]).status();
        }
        Err(m) => {
            eprintln!("No se pudieron abrir: {m}");
            std::process::exit(1)
        }
    }
}

/// `sudo crewdeck blindado estado|activar|desactivar`. «desactivar» es la salida de emergencia para que el dueño no se
/// quede fuera: pide la contraseña de un administrador de Crewdeck (la comprueba el ayudante con su propia copia) y
/// deja un aviso en el historial de seguridad, por Telegram y en el teléfono.
fn blindado_cli(resto: &[String]) {
    let que = resto.first().map(String::as_str).unwrap_or("estado");
    if !std::fs::read_to_string("/proc/self/status").is_ok_and(|s| s.lines().any(|l| l.starts_with("Uid:") && l.split_whitespace().nth(1) == Some("0"))) {
        eprintln!("Hace falta root: sudo crewdeck blindado {que}");
        std::process::exit(1)
    }
    match que {
        "estado" => match pedir_ayudante("guardia_estado", serde_json::json!({})) {
            Ok(v) => {
                let b = &v["blindado"];
                let s = &v["boveda"];
                println!("Modo blindado: {}", if b["activo"] == true { "activado" } else { "desactivado" });
                if b["activo"] == true {
                    println!("  Guardia: {} · marca de la bóveda: {} · marcas: {} · denegadas: {}", if b["guardia"] == true { "en marcha" } else { "PARADO" }, if b["marca_boveda"] == true { "sí" } else { "no" }, b["marcas"], b["denegadas"]);
                    println!("  kernel.yama.ptrace_scope = {} (3 = nadie lee la memoria de otro proceso hasta reiniciar)", b["ptrace_scope"]);
                }
                println!("Secretos: {}{}", match s["tipo"].as_str() { Some("luks") => "bóveda cifrada con TPM", Some("ext4") => "bóveda propia (ext4)", _ => "carpeta normal" }, if s["bloqueada"].is_string() { " · BLOQUEADA (escribe la clave de recuperación en la web)" } else { "" });
            }
            Err(m) => {
                eprintln!("El ayudante del sistema {m}: el guardia no está protegiendo nada ahora mismo.");
                std::process::exit(1)
            }
        },
        "activar" => {
            let mut args = serde_json::json!({ "usuario": "", "contrasena": "" });
            let mut r = pedir_ayudante("blindado_activar", args.clone());
            if r.as_ref().is_err_and(|m| m.contains("conoce") || m.contains("contraseña") || m.contains("Falta")) {
                args["usuario"] = serde_json::json!(leer_linea("Usuario administrador de Crewdeck: "));
                args["contrasena"] = serde_json::json!(leer_oculto("Contraseña: "));
                r = pedir_ayudante("blindado_activar", args);
            }
            match r {
                Ok(_) => println!("Modo blindado activado. Ni root ni sudo podrán abrir los archivos de Crewdeck mientras el equipo esté encendido.\nSalida de emergencia: sudo crewdeck blindado desactivar"),
                Err(m) => {
                    eprintln!("No se pudo activar: {m}");
                    std::process::exit(1)
                }
            }
        }
        "desactivar" => {
            eprintln!("Salida de emergencia del modo blindado. Quedará avisado en Crewdeck (historial de seguridad, Telegram y teléfono).");
            let usuario = leer_linea("Usuario administrador de Crewdeck: ");
            let contrasena = leer_oculto("Contraseña: ");
            match pedir_ayudante("blindado_desactivar", serde_json::json!({ "usuario": usuario, "contrasena": contrasena, "admins": {} })) {
                Ok(_) => println!("Modo blindado desactivado. Se vuelve a activar en Ajustes → Seguridad."),
                Err(m) if m == "no está en marcha" => {
                    // El ayudante está parado: el guardia ya no protege. Se apaga en el archivo para que no vuelva al arrancar.
                    if portero::conoce_admins() {
                        if let Err(m) = portero::verificar_admin(&usuario, &contrasena, &serde_json::json!({})) {
                            eprintln!("{m}");
                            std::process::exit(1)
                        }
                    }
                    guardia::desactivar_sin_ayudante(&usuario);
                    println!("El ayudante no estaba en marcha. Modo blindado desactivado para el próximo arranque.");
                }
                Err(m) => {
                    eprintln!("No se pudo desactivar: {m}");
                    std::process::exit(1)
                }
            }
        }
        _ => uso(),
    }
}

fn codigo(c: Config) {
    match std::fs::read_to_string(c.datos.join("primer-arranque")) {
        Ok(s) => println!("Código de primer arranque: {}", s.trim()),
        Err(_) => {
            eprintln!("No hay código pendiente: el primer arranque ya se hizo, o el servicio todavía no ha arrancado.");
            std::process::exit(1)
        }
    }
}

fn diagnostico(c: Config) {
    let mut fallos = 0;
    let mut linea = |ok: bool, texto: String| {
        println!("{} {texto}", if ok { "[ok]   " } else { "[fallo]" });
        if !ok { fallos += 1; }
    };
    linea(true, format!("Crewdeck {VERSION}"));
    linea(c.datos.is_dir(), format!("Carpeta de datos: {}", c.datos.display()));
    linea(c.datos.join("crewdeck.db").is_file(), "Base de datos creada".into());
    let salud = std::net::TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], c.puerto)), std::time::Duration::from_secs(2)).is_ok();
    linea(salud, format!("Servicio respondiendo en el puerto {}", c.puerto));
    let docker = std::process::Command::new("docker").arg("info").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
    linea(docker, "Docker disponible".into());
    let s = sistema::resumen();
    linea(true, format!("Sistema: {} · {} · {} GB de RAM", s.so, if s.cpu.nucleos > 0 { format!("{} núcleos", s.cpu.nucleos) } else { "CPU sin dato".into() }, s.ram.total / 1_073_741_824));
    if fallos > 0 { std::process::exit(1) }
}

/// La ruta del propio binario. Tras actualizarlo (instalar otro encima) Linux la da como «… (deleted)»: se usa la
/// ruta de siempre, que ya tiene el binario nuevo (si no, systemd-run y compañía fallan hasta reiniciar el servicio).
pub(crate) fn ejecutable() -> std::io::Result<std::path::PathBuf> {
    let p = std::env::current_exe()?;
    Ok(match p.to_str().and_then(|s| s.strip_suffix(" (deleted)")) { Some(s) => std::path::PathBuf::from(s), None => p })
}
