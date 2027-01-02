//! API HTTP (contrato en PLAN-FASE1.md).

use crate::datos::{Datos, Usuario, TEMAS};
use crate::totp;
use crate::{sistema, Config, VERSION};
use argon2::password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

const COOKIE: &str = "crewdeck_sesion";
const MAX_FALLOS: u32 = 8;
const BLOQUEO_SEG: i64 = 15 * 60;
/// Fallos seguidos contra una misma cuenta (desde cualquier IP) antes de bloquearla 15 min.
const MAX_FALLOS_CUENTA: u32 = 10;
/// Tope de entradas del contador de fallos (memoria): al pasarlo se olvidan las caducadas.
const MAX_ENTRADAS_FALLOS: usize = 4096;

#[derive(Clone)]
pub struct Estado(pub Arc<Interno>);

pub struct Interno {
    pub config: Config,
    pub datos: Datos,
    pub agentes: crate::agentes::Agentes,
    pub chat: crate::chat::Chat,
    /// «ip:…» (las IPv6 por su /64) y «cuenta:<id>» / «pin:<id>» → (fallos, desde).
    fallos: Mutex<HashMap<String, (u32, i64)>>,
}

impl Estado {
    pub fn nuevo(config: Config, datos: Datos) -> Self {
        Self(Arc::new(Interno { config, datos, agentes: Default::default(), chat: Default::default(), fallos: Mutex::new(HashMap::new()) }))
    }
}

pub fn rutas(e: Estado) -> Router {
    Router::new()
        .route("/api/salud", get(salud))
        .route("/api/estado", get(estado))
        .route("/api/primer-arranque", post(primer_arranque))
        .route("/api/sesion", post(iniciar).delete(cerrar))
        .route("/api/yo", get(yo).patch(cambiar_yo))
        .route("/api/yo/fondo", get(crate::personalizacion::fondo_ver).put(crate::personalizacion::fondo_subir).delete(crate::personalizacion::fondo_quitar).layer(axum::extract::DefaultBodyLimit::max(5 * 1024 * 1024)))
        .route("/api/personalizacion/equipo", get(crate::personalizacion::equipo_ver).put(crate::personalizacion::equipo_subir).delete(crate::personalizacion::equipo_quitar).layer(axum::extract::DefaultBodyLimit::max(3 * 1024 * 1024)))
        .route("/api/yo/contrasena", post(cambiar_contrasena))
        .route("/api/yo/totp", axum::routing::delete(quitar_totp))
        .route("/api/yo/totp/preparar", post(preparar_totp))
        .route("/api/yo/totp/activar", post(activar_totp))
        .route("/api/yo/sesiones", get(sesiones).delete(cerrar_otras))
        .route("/api/yo/avisos", get(crate::avisos::ver).put(crate::avisos::cambiar))
        .route("/api/yo/fijadas", get(crate::chat::ver_fijadas).put(crate::chat::fijar))
        .route("/api/certificado", get(certificado))
        .route("/api/yo/pin", get(crate::chat_app::ver_pin).put(crate::chat_app::poner_pin).delete(crate::chat_app::quitar_pin))
        .route("/api/chat/app", get(crate::chat_app::app))
        .route("/api/nubes", get(crate::nubes::lista).post(crate::nubes::crear))
        .route("/api/nubes/oauth", post(crate::nubes::oauth_empezar).delete(crate::nubes::oauth_cancelar))
        .route("/api/nubes/oauth/terminar", post(crate::nubes::oauth_terminar))
        .route("/api/nubes/{id}", put(crate::nubes::cambiar).delete(crate::nubes::quitar))
        .route("/api/nubes/{id}/comprobar", post(crate::nubes::comprobar))
        .route("/api/nubes/{id}/montaje", put(crate::nubes::poner_montaje))
        .route("/api/copias", get(crate::copias::lista).post(crate::copias::crear))
        .route("/api/copias/{id}", get(crate::copias::ver).delete(crate::copias::quitar))
        .route("/api/avisos/eventos", get(crate::avisos::eventos))
        .route("/api/pwa", get(crate::pwa::ver).put(crate::pwa::cambiar))
        .route("/api/push/clave", get(crate::pwa::clave))
        .route("/api/push/suscripcion", post(crate::pwa::suscribir).delete(crate::pwa::quitar))
        .route("/api/push/probar", post(crate::pwa::probar))
        .route("/api/seguridad", get(crate::seguridad::ver))
        .route("/api/seguridad/eventos", get(crate::seguridad::eventos))
        .route("/api/seguridad/revisado", post(crate::seguridad::revisado))
        .route("/api/seguridad/blindado", post(crate::seguridad::blindado))
        .route("/api/seguridad/cuotas", post(crate::seguridad::cuotas))
        .route("/api/seguridad/tpm/preparar", post(crate::seguridad::tpm_preparar))
        .route("/api/seguridad/tpm/confirmar", post(crate::seguridad::tpm_confirmar))
        .route("/api/seguridad/tpm/desactivar", post(crate::seguridad::tpm_desactivar))
        .route("/api/seguridad/tpm/pin", post(crate::seguridad::tpm_pin))
        .route("/api/seguridad/tpm/quitar-pin", post(crate::seguridad::tpm_quitar_pin))
        .route("/api/seguridad/desbloquear", post(crate::seguridad::desbloquear))
        .route("/api/seguridad/descartar", post(crate::seguridad::descartar))
        .route("/api/seguridad/bloqueo", get(crate::seguridad::estado_publico))
        .route("/api/eventos", get(crate::chat::eventos_unidos))
        .route("/api/yo/sesiones/{id}", axum::routing::delete(cerrar_una))
        .route("/api/sistema", get(sistema_info))
        .route("/api/sistema/red", get(crate::red::estado))
        .route("/api/sistema/red/cambiar", post(crate::red::cambiar))
        .route("/api/sistema/red/confirmar", post(crate::red::confirmar))
        .route("/api/sistema/red/deshacer", post(crate::red::deshacer_ya))
        .route("/api/sistema/red/nombre", post(crate::red::cambiar_nombre))
        .route("/api/sistema/hora", get(crate::hora::ver).post(crate::hora::cambiar))
        .route("/api/sistema/discos", get(crate::discos::lista))
        .route("/api/sistema/discos/montar", post(crate::discos::montar))
        .route("/api/sistema/discos/desmontar", post(crate::discos::desmontar))
        .route("/api/sistema/discos/formatear", post(crate::discos::formatear))
        .route("/api/sistema/discos/{nombre}/smart", get(crate::discos::smart))
        .route("/api/sistema/raid", get(crate::raid::estado).post(crate::raid::crear))
        .route("/api/sistema/raid/{md}", delete(crate::raid::quitar))
        .route("/api/sistema/raid/{md}/anadir", post(crate::raid::anadir))
        .route("/api/agentes", get(lista_agentes).post(crear_agente))
        .route("/api/agentes/tipos", get(tipos_agente))
        .route("/api/agentes/{id}", get(ver_agente).delete(borrar_agente))
        .route("/api/agentes/{id}/encender", post(encender_agente))
        .route("/api/agentes/{id}/reintentar", post(reintentar_agente))
        .route("/api/agentes/{id}/apagar", post(apagar_agente))
        .route("/api/agentes/{id}/acceso", get(estado_acceso).post(empezar_acceso).delete(cancelar_acceso))
        .route("/api/agentes/{id}/acceso/codigo", post(terminar_acceso))
        .route("/api/agentes/{id}/vincular", post(vincular_agente).delete(desvincular_agente))
        .route("/api/agentes/{id}/preguntar", post(preguntar_agente))
        .route("/api/agentes/{id}/reglas", axum::routing::put(reglas_agente))
        .route("/api/agentes/{id}/topes", axum::routing::put(topes_agente))
        .route("/api/agentes/{id}/eleccion", axum::routing::put(eleccion_agente))
        .route("/api/agentes/{id}/opciones", get(opciones_agente))
        .route("/api/agentes/{id}/icono", put(icono_agente))
        .route("/api/agentes/{id}/internet", axum::routing::put(internet_agente))
        .route("/api/agentes-salida", get(ver_salida).put(poner_salida))
        .route("/api/reglas", get(ver_reglas).put(poner_reglas))
        .route("/api/carpetas", get(lista_carpetas).post(crear_carpeta))
        .route("/api/carpetas/explorar", get(explorar_carpetas))
        .route("/api/carpetas/{id}", axum::routing::delete(borrar_carpeta))
        .route("/api/carpetas/{id}/agentes/{agente}", axum::routing::put(dar_carpeta).delete(quitar_carpeta))
        .route("/api/memoria", get(ver_memoria))
        .route("/api/memoria/archivo", get(leer_memoria).put(escribir_memoria))
        .route("/api/memoria/historial", get(historial_memoria))
        .route("/api/memoria/guardar", post(guardar_memoria))
        .route("/api/repos", get(lista_repos).post(crear_repo))
        .route("/api/forgejo", get(crate::forgejo::ver))
        .route("/api/forgejo/instalar", post(crate::forgejo::instalar))
        .route("/api/forgejo/destino", axum::routing::put(crate::forgejo::destino))
        .route("/api/forgejo/cuentas", get(crate::forgejo::cuentas).post(crate::forgejo::crear))
        .route("/api/forgejo/quitar", post(crate::forgejo::quitar))
        .route("/api/forgejo/repos", get(crate::forgejo::repos))
        .route("/api/forgejo/repos/trabajar", post(trabajar_repo))
        .route("/api/repos/{id}", axum::routing::delete(borrar_repo))
        .route("/api/repos/{id}/token", axum::routing::put(token_repo).delete(quitar_token_repo))
        .route("/api/repos/{id}/traer", post(traer_repo))
        .route("/api/repos/{id}/subir", post(subir_repo))
        .route("/api/repos/{id}/agentes/{agente}", axum::routing::put(dar_repo).delete(quitar_repo))
        .route("/api/respaldo/exportar", post(crate::respaldo::exportar))
        .route("/api/respaldo/descargas/{id}", get(crate::respaldo::descargar))
        .route("/api/respaldo/subir", post(crate::respaldo::subir).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/respaldo/restaurar", post(crate::respaldo::restaurar))
        .route("/api/respaldo/secretos/subir", post(crate::respaldo::subir_secretos).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/respaldo/secretos", post(crate::respaldo::restaurar_secretos))
        .route("/api/traspaso", get(crate::traspaso::ver))
        .route("/api/traspaso/esperar", post(crate::traspaso::esperar))
        .route("/api/traspaso/recibir", post(crate::traspaso::recibir).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/traspaso/enviar", post(crate::traspaso::enviar))
        .route("/api/respaldo/restauracion", get(crate::respaldo::restauracion))
        .route("/api/respaldo/restaurar-git", post(crate::respaldo::restaurar_git))
        .route("/api/respaldo/git", get(crate::respaldo::ver_git).put(crate::respaldo::poner_git).delete(crate::respaldo::quitar_git))
        .route("/api/respaldo/git/ahora", post(crate::respaldo::git_ahora))
        .route("/api/respaldo/git/forgejo", post(crate::respaldo::git_forgejo))
        .route("/api/docker/contenedores", get(crate::docker::contenedores))
        .route("/api/docker/contenedores/{id}", get(crate::docker::ver).delete(crate::docker::borrar))
        .route("/api/docker/contenedores/{id}/revisar", post(crate::docker::pedir_revision))
        .route("/api/docker/contenedores/{id}/registros", get(crate::docker::registros))
        .route("/api/docker/contenedores/{id}/icono", get(crate::docker::icono))
        .route("/api/docker/contenedores/{id}/registros/vivo", get(crate::docker::registros_vivo))
        .route("/api/docker/contenedores/{id}/{accion}", post(crate::docker::accion))
        .route("/api/archivos/fuentes", get(crate::archivos::lista_fuentes))
        .route("/api/archivos/lista", get(crate::archivos::lista))
        .route("/api/archivos/descargar", get(crate::archivos::descargar))
        .route("/api/archivos/miniatura", get(crate::miniaturas::ver))
        .route("/api/archivos/comprimido", get(crate::comprimidos::contenido))
        .route("/api/archivos/estante", get(crate::estante::lista).post(crate::estante::crear))
        .route("/api/archivos/buscar", get(crate::indice::buscar))
        .route("/api/archivos/etiquetas", get(crate::etiquetas::ver).post(crate::etiquetas::poner).patch(crate::etiquetas::cambiar))
        .route("/api/archivos/etiquetas/con", get(crate::etiquetas::con))
        .route("/api/archivos/buscar/reindexar", post(crate::indice::reindexar))
        .route("/api/archivos/estante/{id}/{accion}", post(crate::estante::accion))
        .route("/api/archivos/subir", post(crate::archivos::subir).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/archivos/carpeta", post(crate::archivos::crear_carpeta))
        .route("/api/archivos/renombrar", post(crate::archivos::renombrar))
        .route("/api/archivos/mover", post(crate::archivos::mover))
        .route("/api/archivos/borrar", post(crate::archivos::borrar))
        .route("/api/archivos/ocultos", get(crate::ocultos::ver).post(crate::ocultos::pedir).delete(crate::ocultos::quitar))
        .route("/api/usuarios", get(crate::usuarios::lista).post(crate::usuarios::crear))
        .route("/api/usuarios/{id}", put(crate::usuarios::cambiar).delete(crate::usuarios::quitar))
        .route("/api/tienda/tiendas", get(crate::tienda::lista_tiendas).post(crate::tienda::agregar))
        .route("/api/tienda/codigo/analizar", post(crate::codigo::pedir_analisis))
        .route("/api/tienda/codigo/instalar", post(crate::codigo::instalar))
        .route("/api/tienda/codigo/apps", get(crate::codigo_versiones::lista))
        .route("/api/tienda/equipos/apps", get(crate::apps_remotas::lista))
        .route("/api/tienda/apps/{tienda}/{app}/codigo", post(crate::tienda_codigo::analizar))
        .route("/api/tienda/codigo/revision", post(crate::codigo_agentes::pedir_revision))
        .route("/api/tienda/equipos/{equipo}/apps/{proyecto}/revisar", post(crate::apps_remotas::revisar))
        .route("/api/tienda/equipos/{equipo}/apps/{proyecto}/actualizar", post(crate::apps_remotas::actualizar))
        .route("/api/tienda/equipos/{equipo}/apps/{proyecto}/volver", post(crate::apps_remotas::volver))
        .route("/api/tienda/codigo/apps/{proyecto}/revisar", post(crate::codigo_versiones::revisar))
        .route("/api/tienda/codigo/apps/{proyecto}/actualizar", post(crate::codigo_versiones::actualizar))
        .route("/api/tienda/equipo/{id}", get(crate::tienda_equipos::ver))
        .route("/api/tienda/tiendas/{id}", delete(crate::tienda::quitar))
        .route("/api/tienda/tiendas/{id}/actualizar", post(crate::tienda::actualizar))
        .route("/api/tienda/tiendas/{id}/clave", post(crate::tienda::aceptar_clave))
        .route("/api/tienda/oficial", post(crate::tienda::poner_oficial))
        .route("/api/sistema/red/wifi/{interfaz}/redes", get(crate::red::buscar_wifi))
        .route("/api/notas", get(crate::notas::lista).post(crate::notas::crear))
        .route("/api/notas/exportar", get(crate::notas::exportar))
        .route("/api/notas/importar", post(crate::notas::importar).layer(axum::extract::DefaultBodyLimit::max(80 * 1024 * 1024)))
        .route("/api/notas/imagenes", post(crate::notas::subir_imagen).layer(axum::extract::DefaultBodyLimit::max(15 * 1024 * 1024)))
        .route("/api/notas/imagenes/{nombre}", get(crate::notas::imagen))
        .route("/api/notas/{id}/exportar", get(crate::notas::exportar_una))
        .route("/api/notas/{id}", get(crate::notas::ver).put(crate::notas::cambiar).delete(crate::notas::borrar))
        .route("/api/bitacora", get(crate::bitacora::ver))
        .route("/api/respaldos", get(crate::respaldos::lista).post(crate::respaldos::crear))
        .route("/api/respaldos/historial", get(crate::respaldos::historial))
        .route("/api/tareas", get(crate::tareas::lista).post(crate::tareas::crear))
        .route("/api/tareas/cron", post(crate::tareas::vista_cron))
        .route("/api/tareas/sistema", get(crate::tareas::sistema))
        .route("/api/tareas/historial", get(crate::tareas::historial))
        .route("/api/tareas/historial/{id}", get(crate::tareas::ver_historial))
        .route("/api/tareas/{id}", put(crate::tareas::cambiar).delete(crate::tareas::quitar))
        .route("/api/tareas/{id}/activa", post(crate::tareas::activar))
        .route("/api/tareas/{id}/ahora", post(crate::tareas::ahora))
        .route("/api/vpn", get(crate::vpn::estado).put(crate::vpn::cambiar))
        .route("/api/tailscale", get(crate::tailscale::ver))
        .route("/api/tailscale/conectar", post(crate::tailscale::conectar))
        .route("/api/tailscale/desconectar", post(crate::tailscale::desconectar))
        .route("/api/tailscale/cerrar-sesion", post(crate::tailscale::cerrar_sesion))
        .route("/api/vpn/activar", post(crate::vpn::activar))
        .route("/api/vpn/ws", get(crate::vpn_ws::ws))
        .route("/api/vpn/apagar", post(crate::vpn::apagar))
        .route("/api/vpn/ip-publica", get(crate::vpn::ip_publica))
        .route("/api/vpn/dispositivos", post(crate::vpn::nuevo))
        .route("/api/vpn/dispositivos/{id}", axum::routing::delete(crate::vpn::quitar))
        .route("/api/sedes", get(crate::sedes::estado).post(crate::sedes::invitar))
        .route("/api/sedes/latido", post(crate::sedes::latido))
        .route("/api/sedes/unirse", post(crate::sedes::unirse))
        .route("/api/sedes/central", axum::routing::put(crate::sedes::cambiar_central).delete(crate::sedes::salir))
        .route("/api/sedes/{id}", axum::routing::put(crate::sedes::cambiar).delete(crate::sedes::quitar))
        .route("/api/respaldos/{id}", put(crate::respaldos::cambiar).delete(crate::respaldos::quitar))
        .route("/api/respaldos/{id}/ahora", post(crate::respaldos::ahora))
        .route("/api/respaldos/{id}/probar", post(crate::respaldos::probar))
        .route("/api/respaldos/{id}/cancelar", post(crate::respaldos::cancelar))
        .route("/api/respaldos/{id}/restaurar", post(crate::respaldos::restaurar))
        .route("/api/respaldos/{id}/clave", post(crate::respaldos::ver_clave))
        .route("/api/respaldos/{id}/copias", get(crate::respaldos::ver_copias))
        .route("/api/bitacora/resumen", put(crate::bitacora::poner_resumen))
        .route("/api/bitacora/resumen/probar", post(crate::bitacora::probar_resumen))
        .route("/api/equipos/{id}/energia", post(crate::energia::ordenar))
        .route("/api/equipos/{id}/apps", get(crate::android_apps::ver).post(crate::android_apps::instalar).delete(crate::android_apps::quitar_todo))
        .route("/api/equipos/{id}/apps/limites", put(crate::android_apps::limites))
        .route("/api/equipos/{id}/apps/{app}", put(crate::android_apps::cambiar).delete(crate::android_apps::quitar))
        .route("/api/equipos/{id}/apps/{app}/registro", get(crate::android_apps::registro))
        .route("/api/equipos/{id}/apps/{app}/{accion}", post(crate::android_apps::accion))
        .route("/api/equipos/{id}/mac", axum::routing::put(crate::energia::poner_mac))
        .route("/api/equipos/{id}/horario", get(crate::energia::ver_horario).put(crate::energia::poner_horario).delete(crate::energia::quitar_horario))
        .route("/api/nfs", get(crate::nfs::estado).post(crate::nfs::crear))
        .route("/api/carpetas-red", get(crate::remotas::lista).post(crate::remotas::crear))
        .route("/api/carpetas-red/{nombre}", axum::routing::delete(crate::remotas::quitar))
        .route("/api/carpetas-red/{nombre}/montar", post(crate::remotas::montar))
        .route("/api/carpetas-red/{nombre}/desmontar", post(crate::remotas::desmontar))
        .route("/api/complementos", get(crate::complementos::lista))
        // Encargo 57a: teléfonos conectados (sesión) y sus fotos (token del teléfono).
        .route("/api/dispositivos", get(crate::dispositivos::lista))
        .route("/api/dispositivos/codigo", post(crate::dispositivos::pedir_codigo))
        .route("/api/dispositivos/conectar", post(crate::dispositivos::conectar))
        .route("/api/dispositivos/{id}", axum::routing::delete(crate::dispositivos::quitar))
        .route("/api/fotos/yo", get(crate::dispositivos::yo))
        // Encargo 57b: sincronizar con una computadora (Syncthing).
        .route("/api/sincronizar", get(crate::sincronizar::estado))
        .route("/api/sincronizar/computadoras", post(crate::sincronizar::agregar))
        .route("/api/sincronizar/computadoras/{id}", axum::routing::delete(crate::sincronizar::quitar))
        .route("/api/fotos/estado", get(crate::dispositivos::estado))
        .route("/api/fotos/subir", axum::routing::put(crate::dispositivos::subir).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/fotos/comprobar", post(crate::dispositivos::comprobar))
        .route("/api/fotos/liberado", post(crate::dispositivos::liberado))
        .route("/api/fotos/compartir", post(crate::dispositivos::compartir).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/dlna", get(crate::dlna::ver).put(crate::dlna::poner_carpetas).delete(crate::dlna::quitar))
        .route("/api/dlna/releer", post(crate::dlna::releer))
        .route("/api/busqueda-ia", get(crate::busqueda_ia::ver).delete(crate::busqueda_ia::desactivar))
        .route("/api/busqueda-ia/activar", post(crate::busqueda_ia::activar))
        .route("/api/busqueda-ia/carpetas", post(crate::busqueda_ia::agregar_carpeta))
        .route("/api/busqueda-ia/carpetas/{id}", axum::routing::delete(crate::busqueda_ia::quitar_carpeta))
        .route("/api/busqueda-ia/repasar", post(crate::busqueda_ia::repasar_ya))
        .route("/api/busqueda-ia/buscar", get(crate::busqueda_ia::buscar))
        .route("/api/ia-local", get(crate::ia_local::lista))
        .route("/api/ia-local/gpu", get(crate::ia_local::gpu))
        .route("/api/ia-local/instalar", post(crate::ia_local::instalar))
        .route("/api/ia-local/servidores", post(crate::ia_local::agregar))
        .route("/api/ia-local/servidores/{id}", delete(crate::ia_local::quitar).put(crate::ia_local::cambiar_servidor))
        .route("/api/ia-local/servidores/{id}/energia", post(crate::ia_local::energia))
        .route("/api/ia-local/servidores/{id}/modelos", post(crate::ia_local::bajar).delete(crate::ia_local::borrar_modelo))
        .route("/api/ia-local/agentes", post(crate::ia_local::crear_agente))
        .route("/api/ia-local/agentes/{id}", axum::routing::put(crate::ia_local::cambiar_agente))
        .route("/api/complementos/{que}/instalar", post(crate::complementos::instalar))
        .route("/api/complementos/instalados/{id}", axum::routing::patch(crate::complementos::cambiar).delete(crate::complementos::quitar))
        .route("/api/complementos/instalados/{id}/probar", post(crate::complementos::probar_admin))
        .route("/api/nfs/{id}", axum::routing::delete(crate::nfs::quitar))
        .route("/api/sistema/ssh", get(crate::sshd::estado).put(crate::sshd::cambiar))
        .route("/api/equipos/energia/historial", get(crate::energia::historial))
        .route("/api/equipos/{id}/docker", get(crate::docker_equipos::lista))
        .route("/api/equipos/{id}/docker/{contenedor}/{accion}", post(crate::docker_equipos::accion))
        .route("/api/monitoreo/ups", get(crate::ups::ver).put(crate::ups::poner))
        .route("/api/monitoreo/ups/buscar", post(crate::ups::buscar))
        .route("/api/monitoreo/smart", get(crate::salud::estado))
        .route("/api/equipos/agente/codigo", post(crate::equipo_agente::codigo))
        .route("/api/equipos/agente/instalar", post(crate::equipos::instalar_agente))
        .route("/api/equipos/{id}/agente", get(crate::equipo_agente::estado))
        .route("/api/equipos/{id}/agente/desinstalar", post(crate::equipos::desinstalar_agente))
        .route("/api/equipos/{id}/vigilante", axum::routing::put(crate::equipo_agente::poner_vigilante))
        .route("/api/equipo-agente/instalar.sh", get(crate::equipo_agente::instalar_sh))
        .route("/api/equipo-agente/binario", get(crate::equipo_agente::binario))
        .route("/api/equipo-agente/vincular", post(crate::equipo_agente::vincular))
        .route("/api/equipo-agente/muestra", post(crate::equipo_agente::muestra))
        .route("/api/equipo-agente/ordenes", get(crate::equipo_agente::ordenes))
        .route("/api/equipo-agente/resultado", post(crate::equipo_agente::resultado))
        .route("/api/equipo-agente/baja", post(crate::equipo_agente::baja))
        .route("/api/accesos", get(crate::accesos::lista).post(crate::accesos::crear))
        .route("/api/accesos/ajustes", axum::routing::put(crate::accesos::ajustes))
        .route("/api/accesos/orden", axum::routing::put(crate::accesos::ordenar))
        .route("/api/accesos/desde-docker", post(crate::accesos::desde_docker))
        .route("/api/accesos/router", get(crate::router::ver).post(crate::router::anadir))
        .route("/api/accesos/router/descartar", post(crate::router::descartar))
        .route("/api/accesos/{id}", axum::routing::put(crate::accesos::cambiar).delete(crate::accesos::quitar))
        .route("/api/accesos/{id}/icono", get(crate::accesos::icono))
        .route("/api/accesos/{id}/comprobar", get(crate::accesos::comprobar))
        .route("/api/equipo-agente/monitor", post(crate::monitor::pedir_entrada))
        .route("/api/vms", get(crate::vms::ver).post(crate::vms_crear::crear_api))
        .route("/api/vms/iso", get(crate::vms_crear::isos_ver).post(crate::vms_crear::iso_subir).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/api/vms/iso/descargar", post(crate::vms_crear::iso_descargar))
        .route("/api/vms/importar", get(crate::vms_importar::importaciones).post(crate::vms_importar::importar_api))
        .route("/api/vms/importar/revisar", post(crate::vms_importar::revisar))
        .route("/api/vms/iso/{nombre}", axum::routing::delete(crate::vms_crear::iso_borrar))
        .route("/api/vms/{id}", put(crate::vms_crear::cambiar_api).delete(crate::vms_crear::borrar_api))
        .route("/api/vms/{id}/disco", post(crate::vms_crear::disco_api))
        .route("/api/vms/{id}/pantalla/pase", post(crate::vms_pantalla::pase))
        .route("/api/vms/{id}/pantalla", get(crate::vms_pantalla::abrir))
        .route("/api/vms/plantillas", get(crate::vms_instantaneas::plantillas_ver))
        .route("/api/vms/plantillas/{id}", axum::routing::delete(crate::vms_instantaneas::plantilla_borrar_api))
        .route("/api/vms/{id}/plantilla", post(crate::vms_instantaneas::plantilla_crear_api))
        .route("/api/vms/{id}/instantaneas", get(crate::vms_instantaneas::instantaneas_ver).post(crate::vms_instantaneas::instantanea_crear_api))
        .route("/api/vms/{id}/instantaneas/{iid}", axum::routing::delete(crate::vms_instantaneas::instantanea_borrar_api))
        .route("/api/vms/{id}/instantaneas/{iid}/volver", post(crate::vms_instantaneas::instantanea_volver_api))
        .route("/api/vms/{id}/arranque", put(crate::vms::arranque))
        .route("/api/vms/{id}/permisos", get(crate::vms_agentes::permisos_ver).put(crate::vms_agentes::permiso_cambiar))
        .route("/api/vms/{id}/de_pruebas", put(crate::vms_agentes::de_pruebas_cambiar))
        .route("/api/agentes/{id}/vms", get(crate::vms_agentes::agente_ver).put(crate::vms_agentes::agente_cambiar))
        .route("/api/agentes/{id}/docker", get(crate::docker_agentes::agente_ver).put(crate::docker_agentes::agente_cambiar))
        .route("/api/docker/contenedores/{id}/agentes", get(crate::apps_agentes::ver).put(crate::apps_agentes::cambiar))
        .route("/api/vms/{id}/{accion}", post(crate::vms::accion))
        .route("/api/despliegues", get(crate::despliegues::historial))
        .route("/api/despliegues/recetas", get(crate::despliegues::lista).post(crate::despliegues::crear))
        .route("/api/despliegues/recetas/{id}", put(crate::despliegues::cambiar).delete(crate::despliegues::quitar))
        .route("/api/despliegues/recetas/{id}/desplegar", post(crate::despliegues::desplegar))
        .route("/api/despliegues/recetas/{id}/volver", post(crate::despliegues::volver))
        .route("/api/despliegues/horario", get(crate::despliegues::ver_horario).put(crate::despliegues::poner_horario))
        .route("/api/despliegues/{id}", get(crate::despliegues::ver))
        .route("/api/instalar/{que}", get(crate::instalar::estado).post(crate::instalar::lanzar))
        .route("/api/actualizacion", get(crate::actualizar::estado))
        .route("/api/actualizacion/comprobar", post(crate::actualizar::comprobar))
        .route("/api/actualizacion/aplicar", post(crate::actualizar::aplicar))
        .route("/api/apps-android/version", get(crate::actualizar::apps_version))
        .route("/api/apps-android/{app}/apk", get(crate::actualizar::apk))
        .route("/api/tunel", get(crate::tunel::estado).put(crate::tunel::activar).delete(crate::tunel::desactivar))
        .route("/api/tunel/comprobar", post(crate::tunel::comprobar))
        .route("/api/tunel/automatico", post(crate::cloudflare::automatico))
        .route("/api/accesos/{id}/abrir", post(crate::intermediario::abrir))
        .route("/api/accesos/entrada/{h}", get(crate::intermediario::entrada))
        .route("/api/accesos/{id}/sesiones/cerrar", post(crate::intermediario::cerrar_sesiones))
        .route("/api/monitor/entrar", get(crate::monitor::entrar))
        .route("/api/monitor/yo", get(crate::monitor::yo))
        .route("/api/equipos/{id}/monitor", axum::routing::put(crate::monitor::activar))
        .route("/api/android/encontrados", get(crate::android::encontrados))
        .route("/api/android/emparejar", post(crate::android::emparejar))
        .route("/api/android/conectar", post(crate::android::conectar))
        .route("/api/android/instalar", post(crate::android::instalar))
        .route("/api/android/{serial}/terminar", post(crate::android::terminar))
        .route("/api/equipos/encontrados", get(crate::emparejar::encontrados))
        .route("/api/equipos/encontrados/vincular", post(crate::emparejar::vincular))
        .route("/api/monitoreo", get(crate::monitoreo::estado))
        .route("/api/monitoreo/avisos", get(crate::monitoreo::avisos))
        .route("/api/monitoreo/reglas", get(crate::monitoreo::reglas).put(crate::monitoreo::poner_regla))
        .route("/api/monitoreo/{id}/historial", get(crate::monitoreo::historial))
        .route("/api/telegram", get(crate::telegram::estado).put(crate::telegram::poner_token).delete(crate::telegram::quitar_token))
        .route("/api/telegram/codigo", post(crate::telegram::codigo))
        .route("/api/telegram/pin", axum::routing::put(crate::telegram::poner_pin))
        .route("/api/telegram/id", put(crate::telegram::poner_id))
        .route("/api/telegram/vinculo/{usuario}", delete(crate::telegram::desvincular_otro))
        .route("/api/telegram/vinculo", delete(crate::telegram::desvincular))
        .route("/api/aprobaciones", get(crate::peticiones::lista))
        .route("/api/aprobaciones/{id}", post(crate::peticiones::responder))
        .route("/api/equipos/historial", get(crate::peticiones::historial))
        .route("/api/equipos/{id}/permisos", get(crate::peticiones::permisos).put(crate::peticiones::cambiar_permiso))
        .route("/api/sistema/cortafuegos", get(crate::cortafuegos::estado))
        .route("/api/sistema/cortafuegos/activar", post(crate::cortafuegos::activar))
        .route("/api/sistema/cortafuegos/confirmar", post(crate::cortafuegos::confirmar))
        .route("/api/sistema/cortafuegos/desactivar", post(crate::cortafuegos::desactivar))
        .route("/api/sistema/cortafuegos/reglas", post(crate::cortafuegos::nueva_regla))
        .route("/api/sistema/cortafuegos/reglas/{n}", delete(crate::cortafuegos::quitar_regla))
        .route("/api/tienda/actualizaciones", get(crate::tienda::actualizaciones))
        .route("/api/tienda/apps", get(crate::tienda::catalogo))
        .route("/api/tienda/apps/{tienda}/{app}", get(crate::tienda::detalle))
        .route("/api/tienda/apps/{tienda}/{app}/icono", get(crate::tienda::icono))
        .route("/api/tienda/apps/{tienda}/{app}/instalar", post(crate::tienda::instalar))
        .route("/api/tienda/apps/{tienda}/{app}/actualizar", post(crate::tienda::actualizar_app))
        .route("/api/smb", get(crate::smb::estado))
        .route("/api/computadoras", get(crate::computadoras::lista))
        .route("/api/computadoras/revisar", post(crate::computadoras::revisar_ahora))
        .route("/api/smb/usuarios", post(crate::smb::poner_usuario))
        .route("/api/smb/usuarios/{nombre}", delete(crate::smb::quitar_usuario))
        .route("/api/smb/compartidas", post(crate::smb::crear))
        .route("/api/smb/compartidas/{id}", put(crate::smb::cambiar).delete(crate::smb::quitar))
        .route("/api/equipos", get(crate::equipos::lista).post(crate::equipos::vincular))
        .route("/api/equipos/llave", get(crate::equipos::llave_publica))
        .route("/api/equipos/{id}", axum::routing::delete(crate::equipos::quitar))
        .route("/api/equipos/{id}/probar", post(crate::equipos::probar))
        .route("/api/equipos/{id}/arreglar", post(crate::equipos::arreglar))
        .route("/api/equipos/{id}/docker/estado", get(crate::equipos::docker_estado))
        .route("/api/equipos/{id}/docker/instalar", post(crate::equipos::docker_instalar))
        .route("/api/equipos/{id}/ayudante", post(crate::equipos::ayudante))
        .route("/api/equipos/{id}/terminal", get(crate::equipos::terminal))
        .route("/api/terminal/pase", get(crate::terminal::que_pide).post(crate::terminal::pase))
        .route("/api/docker/contenedores/{id}/terminal", get(crate::terminal::contenedor))
        .route("/api/agentes/{id}/terminal", get(crate::terminal::agente))
        .route("/api/docker/estadisticas", get(crate::docker::estadisticas))
        .route("/api/docker/imagenes", get(crate::docker::imagenes))
        .route("/api/docker/imagenes/{id}", axum::routing::delete(crate::docker::borrar_imagen))
        .route("/api/docker/volumenes", get(crate::docker::volumenes))
        .route("/api/docker/volumenes/{nombre}", axum::routing::delete(crate::docker::borrar_volumen))
        .route("/api/docker/redes", get(crate::docker::redes))
        .route("/api/docker/limpiar", post(crate::docker::limpiar))
        .route("/api/docker/proyectos", get(crate::docker::proyectos).post(crate::docker::crear_proyecto))
        .route("/api/docker/proyectos/{nombre}", get(crate::docker::ver_proyecto).put(crate::docker::cambiar_proyecto).delete(crate::docker::borrar_proyecto))
        .route("/api/docker/proyectos/{nombre}/versiones/{version}", get(crate::docker::ver_version))
        .route("/api/docker/proyectos/{nombre}/actualizar", post(crate::docker::actualizar_proyecto))
        .route("/api/docker/proyectos/{nombre}/docker-vigilado", get(crate::docker_vigilado::ver).post(crate::docker_vigilado::cambiar))
        .route("/api/docker/proyectos/{nombre}/docker-vigilado/autorizar", post(crate::docker_vigilado::autorizar))
        .route("/api/docker/proyectos/{nombre}/volver", post(crate::docker::volver_proyecto))
        .route("/api/docker/proyectos/{nombre}/{accion}", post(crate::docker::accion_proyecto))
        .route("/api/salas", get(crate::chat::lista).post(crate::chat::crear))
        .route("/api/salas/exportar", get(crate::chat::exportar_todo))
        .route("/api/salas/importar", post(crate::chat::importar).layer(axum::extract::DefaultBodyLimit::max(100 * 1024 * 1024)))
        .route("/api/salas/{id}", axum::routing::patch(crate::chat::cambiar).delete(crate::chat::borrar))
        .route("/api/salas/{id}/mensajes", get(crate::chat::mensajes).post(crate::chat::escribir))
        .route("/api/salas/{id}/reanudar", post(crate::chat::reanudar))
        .route("/api/salas/{id}/eventos", get(crate::chat::eventos))
        .route("/api/salas/{id}/exportar", get(crate::chat::exportar))
        .route("/api/adjuntos", post(crate::chat::subir_adjunto).layer(axum::extract::DefaultBodyLimit::max(201 * 1024 * 1024)))
        .route("/api/adjuntos/{id}", get(crate::chat::ver_adjunto).put(crate::chat::completar_adjunto).layer(axum::extract::DefaultBodyLimit::max(201 * 1024 * 1024)))
        .with_state(e)
}

// ---------- utilidades ----------

pub struct Error(pub StatusCode, pub String, pub Option<Value>);

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let mut cuerpo = json!({ "error": self.1 });
        if let (Some(Value::Object(extra)), Some(obj)) = (self.2, cuerpo.as_object_mut()) {
            obj.extend(extra);
        }
        (self.0, Json(cuerpo)).into_response()
    }
}

pub(crate) fn error(c: StatusCode, m: &str) -> Error {
    Error(c, m.to_string(), None)
}

pub(crate) type R<T> = Result<T, Error>;

/// La cookie de sesión del panel. Si llega más de una con ese nombre (alguien plantó otra con otra ruta o dominio,
/// «cookie tossing»), vale solo si una sola es una sesión viva: así una plantada sin valor no deja a nadie fuera, y
/// con dos buenas no se elige (el middleware `intermediario::mismo_origen` borra entonces las de todas las rutas).
fn token_de_en(e: &Estado, h: &HeaderMap) -> Option<String> {
    let v: Vec<String> = h
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|p| {
            let (k, v) = p.trim().split_once('=')?;
            (k == COOKIE && !v.is_empty()).then(|| v.to_string())
        })
        .collect();
    if v.len() <= 1 {
        return v.into_iter().next();
    }
    let mut buenas = v.into_iter().filter(|t| e.0.datos.sesion_por_huella(&crate::datos::huella(t)).is_some());
    let t = buenas.next()?;
    buenas.next().is_none().then_some(t)
}

/// Huella de la sesión del panel de esta petición (para ligar a ella las sesiones de «Mis apps»).
pub(crate) fn huella_sesion_panel(e: &Estado, h: &HeaderMap) -> Option<String> {
    token_de_en(e, h).map(|t| crate::datos::huella(&t))
}

/// ¿Llegan varias cookies de sesión del panel?
pub(crate) fn varias_cookies_panel(h: &HeaderMap) -> bool {
    h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).filter(|p| p.trim().split_once('=').is_some_and(|(k, _)| k == COOKIE)).count() > 1
}

pub(crate) const COOKIE_PANEL: &str = COOKIE;

fn es_https(h: &HeaderMap) -> bool {
    h.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) == Some("https")
}

fn cookie(token: &str, https: bool, duracion: i64) -> HeaderValue {
    let s = format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={duracion}{}", if https { "; Secure" } else { "" });
    HeaderValue::from_str(&s).expect("cookie")
}

/// El token de la sesión web de quien pide (para atar permisos cortos a esa sesión).
pub(crate) fn token_sesion(e: &Estado, h: &HeaderMap) -> Option<String> {
    token_de_en(e, h)
}

pub(crate) fn usuario_actual(e: &Estado, h: &HeaderMap) -> R<Usuario> {
    let t = token_de_en(e, h).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Inicia sesión"))?;
    let id = e.0.datos.sesion(&t).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "La sesión caducó; vuelve a iniciar sesión"))?;
    e.0.datos.usuario(id).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Inicia sesión"))
}

pub(crate) fn hashear(contrasena: &str) -> R<String> {
    Argon2::default()
        .hash_password(contrasena.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|h| h.to_string())
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar la contraseña"))
}

pub(crate) fn verificar(contrasena: &str, hash: &str) -> bool {
    PasswordHash::new(hash).map(|h| Argon2::default().verify_password(contrasena.as_bytes(), &h).is_ok()).unwrap_or(false)
}

/// Clave del contador para una IP: las IPv6 se agrupan por su /64 (cambiar de dirección dentro de la red no sirve).
fn clave_ip(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(a) => format!("ip:{a}"),
        IpAddr::V6(a) => {
            let s = a.segments();
            format!("ip:{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

fn lleno(e: &Estado, clave: &str, max: u32) -> bool {
    let f = e.0.fallos.lock().unwrap_or_else(|x| x.into_inner());
    matches!(f.get(clave), Some((n, desde)) if *n >= max && crate::datos::ahora() - desde < BLOQUEO_SEG)
}

fn sumar(e: &Estado, clave: String) {
    let mut f = e.0.fallos.lock().unwrap_or_else(|x| x.into_inner());
    let ahora = crate::datos::ahora();
    if f.len() >= MAX_ENTRADAS_FALLOS {
        f.retain(|_, (_, desde)| ahora - *desde <= BLOQUEO_SEG);
    }
    let ent = f.entry(clave).or_insert((0, ahora));
    if ahora - ent.1 > BLOQUEO_SEG {
        *ent = (0, ahora);
    }
    ent.0 += 1;
}

pub(crate) fn bloqueado(e: &Estado, ip: IpAddr) -> bool {
    lleno(e, &clave_ip(ip), MAX_FALLOS)
}

pub(crate) fn anotar_fallo(e: &Estado, ip: IpAddr) {
    sumar(e, clave_ip(ip));
}

/// Contador por cuenta (`clase`: «cuenta» para contraseña y TOTP, «pin» para el PIN de aprobaciones). No lo borra
/// entrar con otra cuenta desde la misma IP.
pub(crate) fn cuenta_bloqueada(e: &Estado, clase: &str, id: i64) -> bool {
    lleno(e, &format!("{clase}:{id}"), MAX_FALLOS_CUENTA)
}

pub(crate) fn anotar_fallo_cuenta(e: &Estado, clase: &str, id: i64) {
    sumar(e, format!("{clase}:{id}"));
}

fn limpiar_cuenta(e: &Estado, clase: &str, id: i64) {
    e.0.fallos.lock().unwrap_or_else(|x| x.into_inner()).remove(&format!("{clase}:{id}"));
}

pub(crate) fn usuario_valido(u: &str) -> bool {
    (3..=32).contains(&u.chars().count()) && u.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn con_sesion(e: &Estado, h: &HeaderMap, id: i64, ip: IpAddr, cuerpo: Value) -> R<Response> {
    let agente = h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let token = e.0.datos.nueva_sesion(id, &ip.to_string(), agente).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo iniciar sesión"))?;
    let mut r = Json(cuerpo).into_response();
    r.headers_mut().insert(header::SET_COOKIE, cookie(&token, es_https(h), 30 * 24 * 3600));
    Ok(r)
}

// ---------- rutas ----------

async fn salud() -> Json<Value> {
    Json(json!({ "ok": true, "version": VERSION }))
}

async fn estado(State(e): State<Estado>) -> Json<Value> {
    let d = &e.0.datos;
    Json(json!({
        "version": VERSION,
        "primer_arranque": !d.hay_usuarios(),
        "nombre_equipo": sistema::nombre_equipo(),
        "idioma": d.ajuste("idioma").unwrap_or_else(|| "es".into()),
        "modo": d.ajuste("modo"),
        "plataforma": if crate::plataforma::es_android() { "android" } else { "servidor" },
        "capacidades": crate::plataforma::capacidades(crate::plataforma::es_android()),
        // La huella de la llave del panel (HTTPS con certificado propio): para comprobarla a mano o fijarla.
        "huella_tls": crate::tls::huella(),
    }))
}

/// `GET /api/certificado`: la autoridad propia de Crewdeck para instalarla (es pública: no lleva nada secreto).
async fn certificado() -> Response {
    match crate::tls::ca_pem() {
        Some(p) => (
            [(axum::http::header::CONTENT_TYPE, "application/x-x509-ca-cert"), (axum::http::header::CONTENT_DISPOSITION, "attachment; filename=\"crewdeck-autoridad.crt\"")],
            p.to_string(),
        )
            .into_response(),
        None => error(StatusCode::NOT_FOUND, "Este Crewdeck no usa HTTPS").into_response(),
    }
}

#[derive(Deserialize)]
struct PrimerArranque {
    codigo: String,
    usuario: String,
    contrasena: String,
    #[serde(default)]
    idioma: Option<String>,
    #[serde(default)]
    modo: Option<String>,
}

/// En el teléfono no hay terminal: el código lo enseña la app.
pub(crate) fn codigo_no_coincide() -> &'static str {
    if crate::plataforma::es_android() { "El código no coincide. Está en la app de Crewdeck de este teléfono." }
    else { "El código no coincide. Lo muestra la terminal del servidor con «sudo crewdeck codigo»." }
}

async fn primer_arranque(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<PrimerArranque>) -> R<Response> {
    let ip = dir.ip();
    if bloqueado(&e, ip) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    if e.0.datos.hay_usuarios() {
        return Err(error(StatusCode::CONFLICT, "El primer arranque ya se hizo"));
    }
    let archivo = e.0.config.datos.join("primer-arranque");
    let esperado = std::fs::read_to_string(&archivo).unwrap_or_default();
    let dado: String = p.codigo.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_uppercase();
    if esperado.trim().is_empty() || dado != esperado.trim() {
        anotar_fallo(&e, ip);
        return Err(error(StatusCode::FORBIDDEN, codigo_no_coincide()));
    }
    let usuario = p.usuario.trim();
    if !usuario_valido(usuario) {
        return Err(error(StatusCode::BAD_REQUEST, "El usuario debe tener de 3 a 32 caracteres: letras, números, punto, guion o guion bajo"));
    }
    if p.contrasena.chars().count() < 10 {
        return Err(error(StatusCode::BAD_REQUEST, "La contraseña debe tener al menos 10 caracteres"));
    }
    let modo = p.modo.as_deref().unwrap_or("ambos");
    if !["agentes", "servidor", "ambos"].contains(&modo) {
        return Err(error(StatusCode::BAD_REQUEST, "Modo no válido"));
    }
    let hash = hashear(&p.contrasena)?;
    let id = e.0.datos.crear_usuario(usuario, &hash, "administrador").map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo crear la cuenta"))?;
    let _ = e.0.datos.poner_ajuste("modo", modo);
    let _ = e.0.datos.poner_ajuste("idioma", p.idioma.as_deref().filter(|i| ["es", "en"].contains(i)).unwrap_or("es"));
    let _ = std::fs::remove_file(&archivo);
    crate::equipo_agente::dejar_enlace_local(&e);
    let u = e.0.datos.usuario(id);
    con_sesion(&e, &h, id, ip, json!({ "ok": true, "usuario": u }))
}

#[derive(Deserialize)]
struct Ingreso {
    usuario: String,
    contrasena: String,
    #[serde(default)]
    totp: Option<String>,
}

async fn iniciar(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<Ingreso>) -> R<Response> {
    let ip = dir.ip();
    if bloqueado(&e, ip) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    let datos = e.0.datos.hash_de(p.usuario.trim());
    // Segunda auditoría (baja): con la cuenta bloqueada por fallos (de cualquier IP) se verifica igual la contraseña:
    // así el tiempo y el mensaje de una contraseña mala son los mismos que para un usuario que no existe, y quien
    // tiene contraseña y verificación en dos pasos puede entrar aunque otro le haya bloqueado la cuenta.
    let bloqueada = datos.as_ref().is_some_and(|(id, _, _)| cuenta_bloqueada(&e, "cuenta", *id));
    // Verificar siempre algo para no revelar si el usuario existe por el tiempo de respuesta.
    let ok = match &datos {
        Some((_, hash, _)) => verificar(&p.contrasena, hash),
        None => {
            static FALSO: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let h = FALSO.get_or_init(|| hashear("no-existe-este-usuario").unwrap_or_default());
            let _ = verificar(&p.contrasena, h);
            false
        }
    };
    let Some((id, _, totp)) = datos.clone().filter(|_| ok) else {
        anotar_fallo(&e, ip);
        if let Some((id, _, _)) = &datos {
            anotar_fallo_cuenta(&e, "cuenta", *id);
        }
        return Err(error(StatusCode::UNAUTHORIZED, "Usuario o contraseña incorrectos"));
    };
    if bloqueada && !totp {
        anotar_fallo(&e, ip);
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos con esta cuenta. Espera 15 minutos (con la verificación en dos pasos activada podrías entrar igualmente)."));
    }
    if totp {
        // Los fallos del código van aparte («totp»): para bloquearlos hay que saber la contraseña.
        if cuenta_bloqueada(&e, "totp", id) {
            anotar_fallo(&e, ip);
            return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados códigos equivocados con esta cuenta. Espera 15 minutos."));
        }
        let dado = p.totp.as_deref().unwrap_or("").trim();
        if dado.is_empty() {
            return Err(Error(StatusCode::UNAUTHORIZED, "Escribe el código de tu aplicación de autenticación".into(), Some(json!({ "falta_totp": true }))));
        }
        if e.0.datos.totp_ilegible(id) {
            // El secreto del TOTP está cifrado con la llave de la bóveda, que ahora está cerrada.
            return Err(error(StatusCode::CONFLICT, "Los secretos de Crewdeck están bloqueados y tu código no se puede comprobar: entra con otro administrador sin verificación en dos pasos o ábrelos en el servidor con «sudo crewdeck secretos abrir» (pide el PIN del TPM o la clave de recuperación)."));
        }
        let paso = e.0.datos.totp(id).and_then(|(sec, _, ultimo)| totp::verificar(sec.as_deref()?, dado, ultimo));
        let Some(paso) = paso else {
            anotar_fallo(&e, ip);
            anotar_fallo_cuenta(&e, "totp", id);
            return Err(Error(StatusCode::UNAUTHORIZED, "El código no es válido o ya se usó. Espera al siguiente.".into(), Some(json!({ "falta_totp": true }))));
        };
        let _ = e.0.datos.totp_usado(id, paso);
    }
    // Entrar bien borra solo los fallos de esta cuenta: los de la IP siguen (si no, quien tiene cuenta propia podría
    // probar contraseñas de otros sin límite entrando con la suya entre medias). Caducan solos a los 15 min.
    limpiar_cuenta(&e, "cuenta", id);
    limpiar_cuenta(&e, "totp", id);
    let u = e.0.datos.usuario(id);
    con_sesion(&e, &h, id, ip, json!({ "ok": true, "usuario": u }))
}

async fn cerrar(State(e): State<Estado>, h: HeaderMap) -> Response {
    if let Ok(u) = usuario_actual(&e, &h) {
        crate::intermediario::olvidar_usuario(u.id);
    }
    if let Some(t) = token_de_en(&e, &h) {
        e.0.datos.cerrar_sesion(&t);
    }
    let mut r = Json(json!({ "ok": true })).into_response();
    r.headers_mut().insert(header::SET_COOKIE, cookie("", es_https(&h), 0));
    r
}

/// El usuario con sus preferencias de personalización (fondo, idioma e imagen del equipo; encargo 55a).
fn vista_yo(e: &Estado, u: &Usuario) -> Value {
    let mut v = serde_json::to_value(u).unwrap_or_else(|_| json!({}));
    if let (Some(o), Value::Object(x)) = (v.as_object_mut(), crate::personalizacion::extra_yo(e, u.id)) {
        o.extend(x);
    }
    v["seguridad"] = crate::seguridad::para_yo(e, u);
    v
}

async fn yo(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    Ok(Json(vista_yo(&e, &u)))
}

#[derive(Deserialize)]
struct Preferencias {
    tema: Option<String>,
    menu_plegado: Option<bool>,
    fondo: Option<String>,
    idioma: Option<String>,
}

async fn cambiar_yo(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Preferencias>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    if let Some(t) = &p.tema {
        if !TEMAS.contains(&t.as_str()) {
            return Err(error(StatusCode::BAD_REQUEST, "Tema no válido"));
        }
    }
    crate::personalizacion::poner_preferencias(&e, u.id, p.fondo.as_deref(), p.idioma.as_deref())?;
    e.0.datos.preferencias(u.id, p.tema.as_deref(), p.menu_plegado).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let u = e.0.datos.usuario(u.id).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Inicia sesión"))?;
    Ok(Json(vista_yo(&e, &u)))
}

async fn sistema_info(State(e): State<Estado>, h: HeaderMap) -> R<Json<sistema::Resumen>> {
    usuario_actual(&e, &h)?;
    let mut r = tokio::task::spawn_blocking(sistema::resumen).await.map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer el sistema"))?;
    // Crewdeck Lite: Android esconde /proc/stat; la CPU (la de Crewdeck y sus apps) y los núcleos los mide la app.
    if crate::plataforma::es_android() && (r.cpu.uso.is_none() || r.cpu.nucleos == 0) {
        let propio = crate::equipo_agente::este_telefono(&e.0.datos.c());
        if let Some(m) = propio.and_then(|id| crate::equipo_agente::ultimo(id).ok()).map(|x| crate::monitoreo::analizar(&x.salida)) {
            if r.cpu.uso.is_none() {
                r.cpu.uso = m.cpu.map(|x| x as f32);
            }
            if r.cpu.nucleos == 0 {
                r.cpu.nucleos = m.nucleos.unwrap_or(0) as usize;
            }
        }
    }
    Ok(Json(r))
}

// ---------- cuenta ----------

pub(crate) fn exigir_contrasena(e: &Estado, ip: IpAddr, id: i64, contrasena: &str) -> R<()> {
    if bloqueado(e, ip) || cuenta_bloqueada(e, "cuenta", id) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    let ok = e.0.datos.hash_por_id(id).map(|h| verificar(contrasena, &h)).unwrap_or(false);
    if !ok {
        anotar_fallo(e, ip);
        anotar_fallo_cuenta(e, "cuenta", id);
        return Err(error(StatusCode::FORBIDDEN, "La contraseña actual no es correcta"));
    }
    Ok(())
}

/// Para lo más delicado (exportar el respaldo con secretos, compose con permisos de root): la contraseña otra vez y,
/// si la cuenta tiene segundo factor, también el código. 403 con `pide` («contrasena» / «codigo») si falta o no vale.
pub(crate) fn exigir_reautenticacion(e: &Estado, ip: IpAddr, u: &Usuario, contrasena: &str, codigo: &str) -> R<()> {
    let pide = if u.totp_activo { "contrasena_y_codigo" } else { "contrasena" };
    if contrasena.is_empty() {
        return Err(Error(StatusCode::FORBIDDEN, "Para esto vuelve a escribir tu contraseña de Crewdeck".into(), Some(json!({ "pide": pide }))));
    }
    exigir_contrasena(e, ip, u.id, contrasena)?;
    if u.totp_activo {
        if codigo.trim().is_empty() {
            return Err(Error(StatusCode::FORBIDDEN, "Escribe también el código de tu aplicación de autenticación".into(), Some(json!({ "pide": "codigo" }))));
        }
        let paso = e.0.datos.totp(u.id).and_then(|(sec, _, ultimo)| totp::verificar(sec.as_deref()?, codigo.trim(), ultimo));
        let Some(paso) = paso else {
            anotar_fallo(e, ip);
            anotar_fallo_cuenta(e, "cuenta", u.id);
            return Err(Error(StatusCode::FORBIDDEN, "El código no es válido o ya se usó. Espera al siguiente.".into(), Some(json!({ "pide": "codigo" }))));
        };
        let _ = e.0.datos.totp_usado(u.id, paso);
    }
    Ok(())
}

#[derive(Deserialize)]
struct CambioContrasena {
    actual: String,
    nueva: String,
}

async fn cambiar_contrasena(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<CambioContrasena>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    exigir_contrasena(&e, dir.ip(), u.id, &p.actual)?;
    if p.nueva.chars().count() < 10 {
        return Err(error(StatusCode::BAD_REQUEST, "La contraseña debe tener al menos 10 caracteres"));
    }
    if p.nueva == p.actual {
        return Err(error(StatusCode::BAD_REQUEST, "La nueva contraseña debe ser distinta de la actual"));
    }
    let hash = hashear(&p.nueva)?;
    e.0.datos.cambiar_hash(u.id, &hash).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let cerradas = token_de_en(&e, &h).map(|t| e.0.datos.cerrar_otras(u.id, &t)).unwrap_or(0);
    // Las sesiones de «Mis apps» de esta persona, todas fuera (también las abiertas con un teléfono o cookie robados).
    crate::intermediario::olvidar_usuario(u.id);
    // El portero de Docker comprueba la contraseña de antes con su copia y se queda con la nueva.
    if u.rol == "administrador" {
        crate::portero::sincronizar_admins(&e, &u.usuario, &p.actual).await;
    }
    Ok(Json(json!({ "ok": true, "sesiones_cerradas": cerradas })))
}

#[derive(Deserialize)]
struct ConContrasena {
    contrasena: String,
}

async fn preparar_totp(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConContrasena>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    if u.totp_activo {
        return Err(error(StatusCode::CONFLICT, "La verificación en dos pasos ya está activa"));
    }
    exigir_contrasena(&e, dir.ip(), u.id, &p.contrasena)?;
    let secreto = totp::nuevo_secreto();
    e.0.datos.totp_pendiente(u.id, &secreto).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    let uri = totp::uri(&secreto, &u.usuario, &sistema::nombre_equipo());
    Ok(Json(json!({ "secreto": secreto, "uri": uri, "qr_svg": totp::qr_svg(&uri) })))
}

#[derive(Deserialize)]
struct ConCodigo {
    codigo: String,
}

async fn activar_totp(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<ConCodigo>) -> R<Json<Usuario>> {
    let u = usuario_actual(&e, &h)?;
    let ip = dir.ip();
    if bloqueado(&e, ip) {
        return Err(error(StatusCode::TOO_MANY_REQUESTS, "Demasiados intentos. Espera 15 minutos."));
    }
    let Some((_, Some(pend), _)) = e.0.datos.totp(u.id) else {
        return Err(error(StatusCode::CONFLICT, "Primero genera el código QR"));
    };
    let Some(paso) = totp::verificar(&pend, &p.codigo, 0) else {
        anotar_fallo(&e, ip);
        return Err(error(StatusCode::BAD_REQUEST, "El código no coincide. Revisa que la hora del móvil sea correcta."));
    };
    e.0.datos.totp_activar(u.id, paso).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    e.0.datos.usuario(u.id).map(Json).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Inicia sesión"))
}

#[derive(Deserialize)]
struct QuitarTotp {
    contrasena: String,
    codigo: String,
}

async fn quitar_totp(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<QuitarTotp>) -> R<Json<Usuario>> {
    let u = usuario_actual(&e, &h)?;
    let ip = dir.ip();
    exigir_contrasena(&e, ip, u.id, &p.contrasena)?;
    let ok = e.0.datos.totp(u.id).and_then(|(sec, _, ultimo)| totp::verificar(sec.as_deref()?, &p.codigo, ultimo)).is_some();
    if !ok {
        anotar_fallo(&e, ip);
        return Err(error(StatusCode::FORBIDDEN, "El código no es válido"));
    }
    e.0.datos.totp_quitar(&u.usuario);
    e.0.datos.usuario(u.id).map(Json).ok_or_else(|| error(StatusCode::UNAUTHORIZED, "Inicia sesión"))
}

async fn sesiones(State(e): State<Estado>, h: HeaderMap) -> R<Json<Vec<crate::datos::Sesion>>> {
    let u = usuario_actual(&e, &h)?;
    let actual = token_de_en(&e, &h).map(|t| crate::datos::huella(&t)[..16].to_string()).unwrap_or_default();
    let mut v = e.0.datos.sesiones_de(u.id);
    for s in &mut v {
        s.actual = s.id == actual;
    }
    Ok(Json(v))
}

async fn cerrar_una(State(e): State<Estado>, h: HeaderMap, Path(id): Path<String>) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    if e.0.datos.cerrar_sesion_id(u.id, &id) {
        Ok(Json(json!({ "ok": true })))
    } else {
        Err(error(StatusCode::NOT_FOUND, "Esa sesión ya no existe"))
    }
}

async fn cerrar_otras(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = usuario_actual(&e, &h)?;
    let t = token_de_en(&e, &h);
    let n = t.as_ref().map(|t| e.0.datos.cerrar_otras(u.id, t)).unwrap_or(0);
    // Y las sesiones de «Mis apps» nacidas de las otras (las de esta siguen).
    crate::intermediario::olvidar_usuario_salvo(u.id, t.map(|t| crate::datos::huella(&t)).as_deref());
    Ok(Json(json!({ "ok": true, "cerradas": n })))
}

// ---------- agentes ----------

use crate::agentes as ag;

pub(crate) fn admin(e: &Estado, h: &HeaderMap) -> R<Usuario> {
    let u = usuario_actual(e, h)?;
    if u.rol != "administrador" {
        return Err(error(StatusCode::FORBIDDEN, "Esto solo lo puede hacer un administrador"));
    }
    Ok(u)
}

pub(crate) async fn vista_agente(e: &Estado, f: crate::datos::FilaAgente) -> Value {
    // La IA local (encargo 64) no tiene contenedor: su estado es si su Ollama responde.
    let local = crate::ia_local::es_local(&f.tipo);
    let img = if local { ag::EstadoImagen::default() } else { e.0.agentes.estado_imagen(&f.tipo) };
    let estado = if local { crate::ia_local::estado_agente(e, f.id).await } else { ag::estado_contenedor(f.id).await };
    let estado = if estado == "preparando" && img.error.is_some() { "error".to_string() } else { estado };
    let vinculado = local || (estado == "funcionando" && ag::vinculado(f.id, &f.tipo).await);
    json!({
        "id": f.id, "nombre": f.nombre, "tipo": f.tipo,
        "tipo_nombre": if local { crate::ia_local::NOMBRE_TIPO } else { ag::TIPOS.iter().find(|t| t.0 == f.tipo).map(|t| t.1).unwrap_or("") },
        "local": if local { crate::ia_local::info_agente(e, f.id) } else { Value::Null },
        // OpenCode con la IA local (63): con qué Ollama y modelo.
        "ia_local": if f.tipo == "opencode" { crate::ia_local::info_agente(e, f.id) } else { Value::Null },
        "estado": estado, "vinculado": vinculado, "respondiendo": e.0.agentes.ocupado(f.id),
        "creado": f.creado, "ultima_respuesta": f.ultima_respuesta, "preguntas": f.preguntas, "coste_usd": f.coste_usd, "tokens": f.tokens,
        "preparacion": if estado == "preparando" || estado == "error" { serde_json::to_value(&img).ok() } else { None },
        "reglas": e.0.datos.reglas_agente(f.id),
        "topes": e.0.datos.topes(f.id),
        "internet_libre": crate::salida::libre(f.id),
        "uso": e.0.datos.uso(f.id),
        "consumo": e.0.datos.ajuste(&format!("consumo:{}", f.id)).and_then(|x| serde_json::from_str::<Value>(&x).ok()),
        "eleccion": eleccion_de(e, f.id),
        "icono": icono_de(e, f.id),
        "pausa": e.0.datos.pausa(f.id).map(|(motivo, reanuda)| json!({ "motivo": motivo, "reanuda": reanuda, "accion": e.0.datos.topes(f.id).al_tope })),
        "carpetas": montajes(e, f.id).iter().filter(|m| m.clase == ag::Clase::Carpeta).map(|m| json!({ "nombre": m.nombre, "destino": m.destino, "solo_lectura": m.solo_lectura })).collect::<Vec<_>>(),
        "repos": e.0.datos.repos_de(f.id).iter().map(|r| json!({ "nombre": r, "destino": crate::git::destino_trabajo(r) })).collect::<Vec<_>>(),
    })
}

async fn tipos_agente(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(json!(ag::TIPOS
        .iter()
        .map(|(t, n, _)| {
            let m = crate::motores::de(t);
            json!({
                "tipo": t, "nombre": n, "vincular": *t != "eco",
                // Maneras de vincular la cuenta (63): «cuenta» (enlace) y, en los motores, también «clave» de API.
                "maneras": if *t == "eco" { json!([]) } else if *t == "opencode" || *t == "deepseek" { json!(["clave"]) } else if *t == "claude-local" { json!(["local"]) } else if m.is_some() { json!(["cuenta", "clave"]) } else { json!(["cuenta"]) },
                // OpenCode (63b): con qué proveedor y su clave.
                "proveedores": (*t == "opencode").then(|| crate::motores::PROVEEDORES.iter().map(|p| json!({ "id": p.id, "nombre": p.nombre, "donde_clave": p.donde_clave, "ejemplo": p.ejemplo, "prefijo": p.prefijo, "modelos": p.modelos })).collect::<Vec<_>>()),
                "cuenta": match *t { "deepseek" => "clave de DeepSeek", "claude-local" => "IA local", _ => m.map(|m| m.cuenta).unwrap_or("cuenta de Claude") },
                "donde_clave": if *t == "deepseek" { Some("https://platform.deepseek.com/api_keys") } else { m.map(|m| m.donde_clave) },
                "pegar_codigo": m.map(|m| m.pegar_codigo).unwrap_or(true),
                // Modelo y esfuerzo que se pueden elegir (null: este tipo no deja).
                "modelos": crate::motores::modelos_de(t),
                "esfuerzos": crate::motores::esfuerzos_de(t),
                "contextos": crate::motores::contextos_de(t),
            })
        })
        .collect::<Vec<_>>())))
}

async fn lista_agentes(State(e): State<Estado>, h: HeaderMap) -> R<Json<Vec<Value>>> {
    admin(&e, &h)?;
    let mut v = vec![];
    for f in e.0.datos.agentes() {
        v.push(vista_agente(&e, f).await);
    }
    Ok(Json(v))
}

/// Los agentes de IA local no tienen contenedor ni cuenta: no se encienden, apagan, vinculan ni reintentan.
fn sin_contenedor(f: &crate::datos::FilaAgente) -> R<()> {
    if crate::ia_local::es_local(&f.tipo) {
        return Err(error(StatusCode::BAD_REQUEST, "La IA local no tiene contenedor ni cuenta: no hace falta encenderla, apagarla ni vincularla"));
    }
    Ok(())
}

pub(crate) fn fila(e: &Estado, id: i64) -> R<crate::datos::FilaAgente> {
    e.0.datos.agente(id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese agente no existe"))
}

async fn ver_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    Ok(Json(vista_agente(&e, f).await))
}

#[derive(Deserialize)]
struct NuevoAgente {
    nombre: String,
    tipo: String,
}

async fn crear_agente(State(e): State<Estado>, h: HeaderMap, Json(p): Json<NuevoAgente>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let nombre = p.nombre.trim();
    if !(1..=32).contains(&nombre.chars().count()) || !nombre.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c)) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre debe tener de 1 a 32 caracteres: letras, números, espacio, punto o guion"));
    }
    if !ag::tipo_valido(&p.tipo) {
        return Err(error(StatusCode::BAD_REQUEST, "Tipo de agente no válido"));
    }
    if crate::sistema::docker_disponible().is_none() {
        return Err(error(StatusCode::SERVICE_UNAVAILABLE, "Docker no está disponible en el servidor. Revisa: sudo crewdeck diagnostico"));
    }
    let id = e.0.datos.crear_agente(nombre, &p.tipo).map_err(|_| error(StatusCode::CONFLICT, "Ya hay un agente con ese nombre"))?;
    // Su motor en la lista del proxy de salida antes de arrancar (revisión externa, punto 8).
    crate::ia_local::salida_al_dia(&e);
    e.0.agentes.preparar(p.tipo.clone(), id, e.0.config.datos.clone(), montajes(&e, id));
    let f = fila(&e, id)?;
    Ok(Json(vista_agente(&e, f).await))
}

async fn borrar_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    if !crate::ia_local::es_local(&f.tipo) {
        ag::borrar(id).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    }
    e.0.datos.borrar_agente(id);
    crate::chat::olvidar_agente(&e, id);
    Ok(Json(json!({ "ok": true })))
}

async fn encender_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    sin_contenedor(&f)?;
    ag::encender(id).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    Ok(Json(vista_agente(&e, f).await))
}

async fn apagar_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    sin_contenedor(&f)?;
    ag::apagar(id).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    Ok(Json(vista_agente(&e, f).await))
}

#[derive(Deserialize)]
struct Vincular {
    #[serde(default)]
    token: String,
    // OpenCode con la IA local (63): el servidor de Ollama (y el modelo, abajo). Sin clave.
    #[serde(default)]
    servidor: Option<i64>,
    // OpenCode (63b): el proveedor de la lista y el modelo.
    #[serde(default)]
    proveedor: Option<String>,
    #[serde(default)]
    modelo: Option<String>,
}

async fn vincular_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Vincular>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    sin_contenedor(&f)?;
    if f.tipo == "eco" {
        return Err(error(StatusCode::BAD_REQUEST, "El agente de prueba no necesita cuenta"));
    }
    // OpenCode con la IA local: sin clave; el modelo tiene que estar bajado en ese Ollama, y se prueba con un turno.
    if f.tipo == "opencode" && p.proveedor.as_deref() == Some(crate::motores::PROVEEDOR_IA_LOCAL) {
        let sid = p.servidor.ok_or_else(|| error(StatusCode::BAD_REQUEST, "Elige un servidor de IA local"))?;
        if ag::estado_contenedor(id).await != "funcionando" {
            return Err(error(StatusCode::CONFLICT, "Enciende el agente antes de vincularlo"));
        }
        crate::ia_local::vincular_opencode(&e, id, sid, p.modelo.as_deref().unwrap_or("")).await?;
        let _ = ag::borrar_archivo(id, ag::ARCHIVO_TOKEN).await;
        let r = ag::preguntar(id, &f.tipo, "Responde solo: listo").await;
        let fallo = match &r {
            Ok(x) if !x.error => None,
            Ok(x) => Some(x.texto.clone()),
            Err(m) => Some(m.clone()),
        };
        if let Some(m) = fallo {
            crate::ia_local::soltar_opencode(&e, id).await;
            let _ = ag::quitar_token(id).await;
            return Err(error(StatusCode::BAD_REQUEST, &format!("La IA local no respondió bien: {}", m.chars().take(300).collect::<String>())));
        }
        return Ok(Json(vista_agente(&e, f).await));
    }
    // IA local Claude Code: sin clave; el modelo de un Ollama que hable la API de Anthropic.
    if f.tipo == "claude-local" {
        let sid = p.servidor.ok_or_else(|| error(StatusCode::BAD_REQUEST, "Elige un modelo de tu IA local"))?;
        if ag::estado_contenedor(id).await != "funcionando" {
            return Err(error(StatusCode::CONFLICT, "Enciende el agente antes de vincularlo"));
        }
        crate::ia_local::vincular_claude(&e, id, sid, p.modelo.as_deref().unwrap_or("")).await?;
        return Ok(Json(vista_agente(&e, f).await));
    }
    let t = p.token.trim();
    if t.len() < 20 || t.len() > 400 || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese token no parece válido. Cópialo entero."));
    }
    let mut modelo_oc = None;
    if f.tipo == "opencode" {
        let prov = p.proveedor.as_deref().and_then(crate::motores::proveedor).ok_or_else(|| error(StatusCode::BAD_REQUEST, "Elige un proveedor de la lista"))?;
        let m = p.modelo.as_deref().map(str::trim).unwrap_or("");
        if !crate::motores::modelo_valido(m) {
            return Err(error(StatusCode::BAD_REQUEST, &format!("Escribe el modelo (por ejemplo «{}»): letras, números y . _ : / @ -", prov.ejemplo)));
        }
        if !crate::motores::clave_de_proveedor(prov.id, t) {
            let como = if prov.prefijo.is_empty() { String::new() } else { format!(" (empieza por «{}»)", prov.prefijo) };
            return Err(error(StatusCode::BAD_REQUEST, &format!("Esa clave no parece de {}{como}. Cópiala entera.", prov.nombre)));
        }
        modelo_oc = Some((prov.id, crate::motores::modelo_completo(prov.id, m)));
    } else if f.tipo == "deepseek" && !crate::motores::clave_de_proveedor("deepseek", t) {
        return Err(error(StatusCode::BAD_REQUEST, "Esa clave no parece de DeepSeek (empieza por «sk-»). Cópiala entera."));
    } else if crate::motores::de(&f.tipo).is_some() && !crate::motores::clave_valida(&f.tipo, t) {
        let ej = if f.tipo == "gemini" || f.tipo == "antigravity" { " (la de este servicio empieza por «AIza»)" } else if f.tipo == "muse" { "" } else { " (la de este servicio empieza por «sk-»)" };
        return Err(error(StatusCode::BAD_REQUEST, &format!("Esa clave no parece válida{ej}. Cópiala entera.")));
    }
    if ag::estado_contenedor(id).await != "funcionando" {
        return Err(error(StatusCode::CONFLICT, "Enciende el agente antes de vincular la cuenta"));
    }
    if f.tipo == "gemini" {
        ag::escribir_archivo(id, "/home/agente/.gemini/settings.json", &crate::motores::ajustes_gemini(true)).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    }
    if f.tipo == "antigravity" {
        ag::escribir_archivo(id, crate::motores::AJUSTES_AGY, &crate::motores::ajustes_agy(true)).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    }
    if let Some((prov, modelo)) = &modelo_oc {
        crate::ia_local::soltar_opencode(&e, id).await;
        ag::escribir_archivo(id, crate::motores::ARCHIVO_PROVEEDOR, prov).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
        ag::escribir_archivo(id, crate::motores::ARCHIVO_MODELO, modelo).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
        // Meta no viene de serie en OpenCode: su configuración (la clave va por variable, no se escribe aquí).
        if *prov == "meta" {
            ag::escribir_archivo(id, crate::motores::ARCHIVO_OPENCODE, &crate::motores::opencode_meta(modelo)).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
        }
    }
    ag::guardar_token(id, t).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    // 63: la clave se prueba con un turno mínimo; si no sirve, no se queda guardada.
    if crate::motores::de(&f.tipo).is_some() || f.tipo == "deepseek" {
        let r = ag::preguntar(id, &f.tipo, "Responde solo: listo").await;
        let fallo = match &r {
            Ok(x) if !x.error => None,
            Ok(x) => Some(x.texto.clone()),
            Err(m) => Some(m.clone()),
        };
        if let Some(m) = fallo {
            let _ = ag::quitar_token(id).await;
            return Err(error(StatusCode::BAD_REQUEST, &format!("La clave no funcionó: {}", m.chars().take(300).collect::<String>())));
        }
    }
    Ok(Json(vista_agente(&e, f).await))
}

/// Iniciar sesión en la cuenta del agente desde la web: devuelve el enlace de Claude.
async fn empezar_acceso(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    if f.tipo == "opencode" {
        return Err(error(StatusCode::BAD_REQUEST, "OpenCode no tiene cuenta propia: elige un proveedor y pega su clave"));
    }
    if crate::motores::de(&f.tipo).is_some() {
        if ag::estado_contenedor(id).await != "funcionando" {
            return Err(error(StatusCode::CONFLICT, "Enciende el agente antes de vincular la cuenta"));
        }
        // Con cuenta: fuera la clave que hubiera (si no, el CLI la usaría antes que la cuenta).
        let _ = ag::quitar_token(id).await;
        if f.tipo == "gemini" {
            ag::escribir_archivo(id, "/home/agente/.gemini/settings.json", &crate::motores::ajustes_gemini(false)).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
        }
        if f.tipo == "antigravity" {
            ag::escribir_archivo(id, crate::motores::AJUSTES_AGY, &crate::motores::ajustes_agy(false)).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
        }
        let r = crate::acceso_agente::empezar_motor(id, &ag::contenedor(id), &f.tipo).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
        return Ok(Json(r));
    }
    if f.tipo != "claude" {
        return Err(error(StatusCode::BAD_REQUEST, "Este agente no inicia sesión en Claude"));
    }
    if ag::estado_contenedor(id).await != "funcionando" {
        return Err(error(StatusCode::CONFLICT, "Enciende el agente antes de vincular la cuenta"));
    }
    let enlace = crate::acceso_agente::empezar(id, &ag::contenedor(id)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    Ok(Json(json!({ "enlace": enlace })))
}

#[derive(Deserialize)]
struct CodigoAcceso {
    codigo: String,
}

async fn terminar_acceso(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<CodigoAcceso>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    if crate::motores::de(&f.tipo).is_some() {
        crate::acceso_agente::entregar_motor(id, &p.codigo).await.map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
        if !ag::vinculado(id, &f.tipo).await {
            return Err(error(StatusCode::BAD_REQUEST, "El inicio de sesión terminó, pero no quedó guardada la cuenta. Pide un enlace nuevo."));
        }
        return Ok(Json(vista_agente(&e, f).await));
    }
    let t = crate::acceso_agente::terminar(id, &p.codigo).await.map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    ag::guardar_token(id, &t).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(vista_agente(&e, f).await))
}

/// 63: cómo va el inicio de sesión con código de dispositivo (Codex): la web pregunta hasta que queda vinculado.
async fn estado_acceso(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    let (en_marcha, fallo) = crate::acceso_agente::estado_motor(id).unwrap_or((false, false));
    Ok(Json(json!({ "en_marcha": en_marcha, "fallo": fallo, "vinculado": ag::vinculado(id, &f.tipo).await })))
}

async fn cancelar_acceso(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    crate::acceso_agente::cancelar(id).await;
    Ok(Json(json!({ "ok": true })))
}

async fn desvincular_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    sin_contenedor(&f)?;
    ag::quitar_token(id).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    if f.tipo == "opencode" {
        crate::ia_local::soltar_opencode(&e, id).await;
    }
    if f.tipo == "claude-local" {
        crate::ia_local::soltar_claude(&e, id).await;
    }
    Ok(Json(vista_agente(&e, f).await))
}

#[derive(Deserialize)]
struct Pregunta {
    texto: String,
}

async fn preguntar_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Pregunta>) -> R<Json<ag::Respuesta>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    let texto = p.texto.trim();
    if texto.is_empty() || texto.len() > 100_000 {
        return Err(error(StatusCode::BAD_REQUEST, "Escribe una pregunta"));
    }
    let local = crate::ia_local::es_local(&f.tipo);
    if local {
        crate::ia_local::listo(&e, id).await.map_err(|m| error(StatusCode::CONFLICT, &format!("{} no puede responder: {m}", f.nombre)))?;
    } else {
        if ag::estado_contenedor(id).await != "funcionando" {
            return Err(error(StatusCode::CONFLICT, "El agente está apagado"));
        }
        if !ag::vinculado(id, &f.tipo).await {
            return Err(error(StatusCode::CONFLICT, "Primero vincula la cuenta del agente"));
        }
        if f.tipo == "opencode" || f.tipo == "claude-local" {
            crate::ia_local::preparar_opencode(&e, id, |_: &str| {}).await.map_err(|m| error(StatusCode::CONFLICT, &format!("{} no puede responder: {m}", f.nombre)))?;
        }
    }
    let mut aviso = None;
    if let Some((motivo, reanuda)) = e.0.datos.pausa(id) {
        if e.0.datos.topes(id).al_tope == "pausar" {
            return Err(Error(
                StatusCode::TOO_MANY_REQUESTS,
                format!("{motivo} y está en pausa."),
                Some(json!({ "pausa": { "motivo": motivo, "reanuda": reanuda } })),
            ));
        }
        aviso = Some(format!("{motivo}; sigue respondiendo porque está configurado para solo avisar."));
    }
    if !e.0.agentes.ocupar(id) {
        return Err(error(StatusCode::CONFLICT, "El agente está respondiendo otra pregunta"));
    }
    let r = async {
        if local {
            return crate::ia_local::preguntar(&e, id, &f.nombre, texto).await;
        }
        escribir_reglas(&e, id).await?;
        ag::preguntar(id, &f.tipo, texto).await
    }
    .await;
    e.0.agentes.liberar(id);
    crate::chat::reanudar_pendientes(&e, id);
    let mut r = r.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    e.0.datos.anotar_respuesta(id, r.coste_usd, r.duracion_ms, r.error, r.tokens, None, &crate::agentes::eleccion(id).0);
    r.aviso = aviso;
    Ok(Json(r))
}

/// Escribe en el contenedor las reglas generales, las del agente y sus carpetas.
/// Modelo y esfuerzo elegidos para un agente: `{modelo, esfuerzo}` (vacíos = los de la cuenta).
pub(crate) fn eleccion_de(e: &Estado, id: i64) -> Value {
    e.0.datos.ajuste(&format!("eleccion:{id}")).and_then(|x| serde_json::from_str::<Value>(&x).ok()).unwrap_or_else(|| json!({ "modelo": "", "esfuerzo": "", "agente": "", "contexto": "" }))
}

/// Iconos y colores que se pueden elegir para un agente (los dibujos están en el sprite de la web: `av-<icono>`).
pub(crate) const ICONOS_AGENTE: &[&str] = &["robot", "cohete", "buho", "zorro", "gato", "rayo", "hoja", "estrella", "corazon", "llama", "ola", "montana", "planeta", "cerebro", "codigo", "escudo", "libro", "pincel", "brujula", "taza"];
pub(crate) const COLORES_AGENTE: &[&str] = &["naranja", "azul", "verde", "morado", "rosa", "amarillo", "turquesa", "gris"];

pub(crate) fn icono_de(e: &Estado, id: i64) -> Value {
    e.0.datos.ajuste(&format!("icono:{id}")).and_then(|x| serde_json::from_str::<Value>(&x).ok()).unwrap_or(Value::Null)
}

#[derive(Deserialize)]
struct PedidoIcono {
    #[serde(default)]
    icono: String,
    #[serde(default)]
    color: String,
}

/// `PUT /api/agentes/{id}/icono`: icono propio del agente (vacío = el de su motor).
async fn icono_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<PedidoIcono>) -> R<Json<Value>> {
    admin(&e, &h)?;
    e.0.datos.agente(id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese agente no existe"))?;
    let v = if p.icono.is_empty() {
        Value::Null
    } else {
        if !ICONOS_AGENTE.contains(&p.icono.as_str()) || !(p.color.is_empty() || COLORES_AGENTE.contains(&p.color.as_str())) {
            return Err(error(StatusCode::BAD_REQUEST, "Ese icono o ese color no existe"));
        }
        json!({ "icono": p.icono, "color": if p.color.is_empty() { "naranja" } else { p.color.as_str() } })
    };
    e.0.datos.poner_ajuste(&format!("icono:{id}"), &v.to_string()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    crate::chat::avisar_cambio_agente(&e, id);
    Ok(Json(v))
}

/// GET /api/agentes/{id}/opciones: los modelos (y agentes, en Antigravity) que se pueden elegir de verdad.
async fn opciones_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = e.0.datos.agente(id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese agente no existe"))?;
    let mut v = ag::opciones_reales(id, &f.tipo).await;
    v["esfuerzos"] = json!(crate::motores::esfuerzos_de(&f.tipo));
    v["contextos"] = json!(crate::motores::contextos_de(&f.tipo));
    v["sugerencias"] = json!(crate::motores::modelos_de(&f.tipo));
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Eleccion {
    #[serde(default)]
    modelo: String,
    #[serde(default)]
    esfuerzo: String,
    /// Solo Antigravity: uno de `agy agents`.
    #[serde(default)]
    agente: String,
    /// Tamaño de contexto («150k»…; vacío = el normal). Ver `motores::CONTEXTOS`.
    #[serde(default)]
    contexto: String,
}

/// PUT /api/agentes/{id}/eleccion: el modelo y el esfuerzo del agente (vale desde su siguiente turno).
async fn eleccion_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Eleccion>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = e.0.datos.agente(id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese agente no existe"))?;
    let con_modelo = crate::motores::modelos_de(&f.tipo).is_some();
    if !con_modelo && crate::motores::contextos_de(&f.tipo).is_empty() {
        return Err(error(StatusCode::BAD_REQUEST, "Este agente no deja elegir modelo aquí"));
    }
    // La IA local solo elige el contexto (su modelo va en la pestaña Modelo).
    let (modelo, esfuerzo) = if con_modelo { (p.modelo.trim().to_string(), p.esfuerzo.trim().to_string()) } else { (String::new(), String::new()) };
    let contexto = p.contexto.trim().to_string();
    if !contexto.is_empty() && !crate::motores::contextos_de(&f.tipo).contains(&contexto.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese tamaño de contexto no existe para este agente"));
    }
    if !modelo.is_empty() && !crate::motores::modelo_valido(&modelo) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese nombre de modelo no es válido: solo letras, números y . _ : / @ -"));
    }
    if !esfuerzo.is_empty() && !crate::motores::esfuerzos_de(&f.tipo).contains(&esfuerzo.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese nivel de esfuerzo no existe para este agente"));
    }
    let agente = if f.tipo == "antigravity" { p.agente.trim().to_string() } else { String::new() };
    if !agente.is_empty() && !crate::motores::agente_valido(&agente) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese agente de Antigravity no es válido"));
    }
    let v = json!({ "modelo": modelo, "esfuerzo": esfuerzo, "agente": agente, "contexto": contexto });
    e.0.datos.poner_ajuste(&format!("eleccion:{id}"), &v.to_string()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    ag::poner_eleccion(id, &modelo, &esfuerzo, &agente);
    ag::poner_contexto(id, crate::motores::contexto_tokens(crate::motores::contexto_o_normal(&f.tipo, &contexto)));
    crate::chat::avisar_cambio_agente(&e, id);
    crate::bitacora::anotar(&e, "agentes", &format!("Modelo y esfuerzo de «{}»: {} · {}", f.nombre, if modelo.is_empty() { "el de la cuenta" } else { &modelo }, if esfuerzo.is_empty() { "el de la cuenta" } else { &esfuerzo }), Value::Null);
    Ok(Json(v))
}

pub(crate) async fn escribir_reglas(e: &Estado, id: i64) -> Result<(), String> {
    // El modelo y el esfuerzo elegidos, para la orden de este turno.
    let el = eleccion_de(e, id);
    ag::poner_eleccion(id, el["modelo"].as_str().unwrap_or(""), el["esfuerzo"].as_str().unwrap_or(""), el["agente"].as_str().unwrap_or(""));
    // El tamaño de contexto de su ficha (la sala lo cambia después, si eligió otro).
    let tipo = e.0.datos.agente(id).map(|f| f.tipo).unwrap_or_default();
    ag::poner_contexto(id, crate::motores::contexto_tokens(crate::motores::contexto_o_normal(&tipo, el["contexto"].as_str().unwrap_or(""))));
    // La IA local no tiene contenedor: sus reglas van como mensaje de sistema en cada turno.
    if e.0.datos.agente(id).is_some_and(|f| crate::ia_local::es_local(&f.tipo)) {
        return Ok(());
    }
    let generales = e.0.datos.ajuste("reglas_generales").unwrap_or_else(|| ag::PLANTILLA_REGLAS.to_string());
    let (hoy, limite) = e.0.datos.fechas_locales(3);
    let pendientes = crate::git::pendientes_proximos(&e.0.config.datos, &hoy, &limite);
    let mut reglas = ag::componer_reglas(&generales, &e.0.datos.reglas_agente(id), &montajes(e, id), &pendientes, crate::vms_agentes::tiene_vms(e, id));
    reglas.push_str(&crate::complementos::instrucciones_todas(e));
    if crate::docker_agentes::tiene_docker(e, id) {
        reglas.push_str(crate::docker_agentes::REGLAS);
    }
    reglas.push_str(&crate::apps_agentes::instrucciones(id));
    let nombre = e.0.datos.agente(id).map(|f| f.nombre).unwrap_or_default();
    ag::escribir_reglas(id, &reglas, &ag::gitconfig(&nombre, id)).await
}

/// Igual, pero solo si el agente está encendido (si no, se escriben antes de su próximo turno).
pub(crate) async fn refrescar_reglas(e: &Estado, ids: &[i64]) {
    for &id in ids {
        if ag::estado_contenedor(id).await == "funcionando" {
            let _ = escribir_reglas(e, id).await;
        }
    }
}

/// Todo lo que se monta en el contenedor del agente: memoria compartida, repositorios y carpetas.
pub(crate) fn montajes(e: &Estado, id: i64) -> Vec<ag::Montaje> {
    let datos = &e.0.config.datos;
    let mut v = vec![ag::Montaje {
        nombre: "memoria".into(),
        ruta: crate::git::dir_memoria(datos).to_string_lossy().to_string(),
        destino: "/memoria".into(),
        solo_lectura: false,
        clase: ag::Clase::Memoria,
    }];
    // decisiones.md, de solo lectura para los agentes (revisión externa, punto 5).
    if let Some(copia) = crate::git::copia_decisiones(datos) {
        v.push(ag::Montaje { nombre: "decisiones".into(), ruta: copia.to_string_lossy().to_string(), destino: "/memoria/decisiones.md".into(), solo_lectura: true, clase: ag::Clase::Memoria });
    }
    let adjuntos = datos.join("adjuntos");
    let _ = std::fs::create_dir_all(&adjuntos);
    v.push(ag::Montaje { nombre: "adjuntos".into(), ruta: adjuntos.to_string_lossy().to_string(), destino: "/adjuntos".into(), solo_lectura: true, clase: ag::Clase::Adjuntos });
    for r in e.0.datos.repos_de(id) {
        let dir = crate::git::dir_repo(datos, &r);
        v.push(ag::Montaje { nombre: r.clone(), ruta: dir.join("trabajo").to_string_lossy().to_string(), destino: crate::git::destino_trabajo(&r), solo_lectura: false, clase: ag::Clase::Repo });
        v.push(ag::Montaje { nombre: r.clone(), ruta: dir.join("origen.git").to_string_lossy().to_string(), destino: crate::git::destino_bare(&r), solo_lectura: true, clase: ag::Clase::RepoOrigen });
    }
    // Socket propio del agente para hablar con Crewdeck (peticiones SSH a otros equipos).
    let sock = crate::peticiones::asegurar(e, id);
    v.push(ag::Montaje { nombre: "crewdeck".into(), ruta: sock.to_string_lossy().to_string(), destino: crate::peticiones::DESTINO.into(), solo_lectura: false, clase: ag::Clase::Nucleo });
    // Su cuenta vinculada, en la bóveda (DISENO §5.2): solo la suya, nada más de secretos/.
    v.push(ag::Montaje { nombre: "cuenta".into(), ruta: datos.join("secretos").join("agentes").join(id.to_string()).to_string_lossy().to_string(), destino: ag::CUENTA.into(), solo_lectura: false, clase: ag::Clase::Cuenta });
    v.extend(e.0.datos.montajes(id).into_iter().map(|(nombre, ruta, solo_lectura)| ag::Montaje {
        destino: format!("/carpetas/{nombre}"),
        nombre,
        ruta,
        solo_lectura,
        clase: ag::Clase::Carpeta,
    }));
    v
}

/// Al arrancar: prepara la memoria, la guarda cada 15 min y pone al día los montajes de los agentes.
pub fn al_arrancar(e: Estado) {
    {
        // Instalaciones de antes del portero de Docker: sus carpetas ya registradas pasan a la lista del ayudante (solo la
        // primera vez; después cada carpeta nueva fuera de las raíces libres pide la contraseña).
        let rutas: Vec<String> = e.0.datos.carpetas().into_iter().map(|c| c.ruta).collect();
        tokio::spawn(crate::portero::carpetas_iniciales(rutas));
    }
    crate::equipo_agente::dejar_enlace_local(&e);
    crate::peticiones::caducar_viejas(&e);
    crate::telegram::al_arrancar(e.clone());
    crate::pwa::al_arrancar(e.clone());
    crate::seguridad::al_arrancar(e.clone());
    crate::monitoreo::al_arrancar(e.clone());
    crate::actualizar::al_arrancar(e.clone());
    crate::bitacora::al_arrancar(e.clone());
    crate::respaldos::al_arrancar(e.clone());
    crate::tareas::al_arrancar(e.clone());
    crate::energia::al_arrancar(e.clone());
    crate::ia_equipo::al_arrancar(e.clone());
    crate::computadoras::al_arrancar(e.clone());
    crate::dispositivos::al_arrancar(e.clone());
    crate::sincronizar::al_arrancar(e.clone());
    crate::nubes::al_arrancar(e.clone());
    crate::copias::al_arrancar(&e);
    crate::indice::al_arrancar(e.clone());
    // Nada de esto existe en un teléfono: Docker, SMART, UPS, WireGuard ni libvirt.
    if !crate::plataforma::es_android() {
        crate::tienda::al_arrancar(e.clone());
        crate::codigo_versiones::al_arrancar(e.clone());
        crate::salud::al_arrancar(e.clone());
        crate::ups::al_arrancar(e.clone());
        crate::vpn::al_arrancar(e.clone());
        crate::sedes::al_arrancar(e.clone());
        crate::vms::al_arrancar();
        crate::ia_local::al_arrancar(e.clone());
        crate::remotas::al_arrancar(e.clone());
    }
    tokio::spawn(async move {
        let datos = e.0.config.datos.clone();
        if let Err(m) = crate::git::preparar_memoria(&datos).await {
            eprintln!("No se pudo preparar la memoria compartida: {m}");
        }
        // Carpetas compartidas por SMB: solo las de discos que sí se montaron al arrancar.
        let android = crate::plataforma::es_android();
        if !android {
            if let Err(m) = crate::smb::reaplicar(&e, None).await {
                eprintln!("No se pudieron poner al día las carpetas compartidas: {m}");
            }
        }
        crate::salida::cargar_libres(&e.0.datos);
        if !android {
            // La red sin salida y el proxy, antes de poner al día los contenedores (revisión externa, punto 1).
            crate::ia_local::salida_al_dia(&e);
            if let Err(m) = crate::salida::asegurar(&datos).await {
                eprintln!("Salida de los agentes: {m}");
            }
        }
        for f in e.0.datos.agentes() {
            if android {
                break; // sin Docker no hay contenedores que poner al día
            }
            if crate::ia_local::es_local(&f.tipo) {
                continue; // la IA local no tiene contenedor
            }
            if crate::seguridad::bloqueado() {
                // Secretos bloqueados: las cuentas no se pueden montar; los agentes quedan en pausa hasta desbloquear.
                break;
            }
            // Su cuenta en la bóveda (y, si la bóveda se montó después que Docker, su ancla al día).
            if let Err(m) = ag::preparar_cuenta(f.id, &montajes(&e, f.id)).await {
                eprintln!("No se pudo preparar la cuenta de «{}» en la bóveda: {m}", f.nombre);
                continue;
            }
            // Se recrea si cambiaron sus carpetas, si usa una imagen de otra versión o si le falta el contenedor
            // (el volumen con su cuenta y su trabajo se conserva). Antes, la imagen nueva tiene que existir.
            let actuales = ag::destinos_montados(f.id).await;
            let mut esperados: Vec<String> = montajes(&e, f.id).iter().map(|m| m.destino.clone()).collect();
            esperados.sort();
            let otra_imagen = ag::imagen_del_contenedor(f.id).await.is_some_and(|i| i != ag::imagen(&f.tipo));
            // También si no está en la red que le toca (los de antes iban en la red normal, con internet libre).
            let otra_red = crate::salida::redes_del_contenedor(&ag::contenedor(f.id)).await.is_some_and(|r| !crate::salida::red_correcta(f.id, &r));
            // Y si no lleva el proxy con su token propio (los de antes del 2026-12-24 iban sin él).
            let otro_proxy = crate::salida::proxy_del_contenedor(&ag::contenedor(f.id)).await.is_some_and(|p| !crate::salida::proxy_correcto(f.id, &p));
            if (actuales.as_ref() != Some(&esperados) || otra_imagen || otra_red || otro_proxy) && !e.0.agentes.ocupado(f.id) {
                if let Err(m) = e.0.agentes.asegurar_imagen(&f.tipo, &datos).await {
                    eprintln!("No se pudo preparar la imagen de «{}»: {m}", f.nombre);
                    continue;
                }
                if let Err(m) = ag::recrear(f.id, &f.tipo, &montajes(&e, f.id)).await {
                    eprintln!("No se pudieron poner al día las carpetas de «{}»: {m}", f.nombre);
                }
            }
            // Migración: lo que quedaba de la cuenta en el volumen pasa a la bóveda.
            if ag::estado_contenedor(f.id).await == "funcionando" {
                if let Err(m) = ag::asegurar_cuenta(f.id).await {
                    eprintln!("Cuenta de «{}»: {m}", f.nombre);
                }
            }
        }
        crate::chat::retomar_turnos(&e);
        crate::busqueda_ia::arrancar(&e);
        // Las apps abiertas a los agentes: la lista del proxy y sus reglas (también cada 15 min, por si una app
        // cambió de puerto o se borró).
        let tocados = crate::apps_agentes::al_dia(&e).await;
        crate::api::refrescar_reglas(&e, &tocados).await;
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15 * 60)).await;
            let tocados = crate::apps_agentes::al_dia(&e).await;
            crate::api::refrescar_reglas(&e, &tocados).await;
            crate::respaldo::quizas_respaldar_git(&e).await;
            if let Err(m) = crate::git::guardar_memoria(&datos, "Guardado automático").await {
                eprintln!("No se pudo guardar la memoria: {m}");
            }
        }
    });
}

#[derive(Deserialize)]
struct Texto {
    texto: String,
}

const MAX_REGLAS: usize = 20_000;

async fn reglas_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Texto>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    if p.texto.len() > MAX_REGLAS {
        return Err(error(StatusCode::BAD_REQUEST, "Las reglas son demasiado largas (máximo 20 000 caracteres)"));
    }
    e.0.datos.poner_reglas_agente(id, p.texto.trim()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron guardar"))?;
    refrescar_reglas(&e, &[id]).await;
    Ok(Json(vista_agente(&e, f).await))
}

async fn topes_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(t): Json<crate::datos::Topes>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    let malo = |x: Option<i64>| x.is_some_and(|n| !(1..=100_000).contains(&n));
    if malo(t.tope_5h) || malo(t.tope_semana) || malo(t.tope_dia) || t.tope_usd_mes.is_some_and(|x| !(0.01..=100_000.0).contains(&x)) {
        return Err(error(StatusCode::BAD_REQUEST, "Los topes deben ser números positivos (o vacíos para no limitar)"));
    }
    if !["pausar", "avisar"].contains(&t.al_tope.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "Al llegar al tope se puede «pausar» o «avisar»"));
    }
    e.0.datos.poner_topes(id, &t).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron guardar"))?;
    Ok(Json(vista_agente(&e, f).await))
}

/// «Internet libre» de un agente: red normal de Docker en vez de la red sin salida con el proxy (punto 1). Se vuelve a
/// crear su contenedor (el volumen con su cuenta y su trabajo se conserva).
async fn internet_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Value>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let f = fila(&e, id)?;
    let si = p["libre"].as_bool().ok_or_else(|| error(StatusCode::BAD_REQUEST, "Falta «libre»"))?;
    if crate::ia_local::es_local(&f.tipo) {
        return Err(error(StatusCode::BAD_REQUEST, "La IA local no tiene contenedor"));
    }
    if e.0.agentes.ocupado(id) {
        return Err(error(StatusCode::CONFLICT, "El agente está trabajando: espera a que termine su turno"));
    }
    crate::salida::poner_libre(&e.0.datos, id, si).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    if ag::imagen_del_contenedor(id).await.is_some() {
        ag::recrear(id, &f.tipo, &montajes(&e, id)).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    }
    let que = if si { "dio internet libre a" } else { "volvió a limitar la salida a internet de" };
    crate::bitacora::anotar(&e, "agente", &format!("{} {que} «{}»", yo.usuario, f.nombre), json!({ "ruta": "agentes" }));
    Ok(Json(vista_agente(&e, f).await))
}

async fn ver_salida(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let bloq: Vec<Value> = crate::salida::bloqueados(&e.0.config.datos).into_iter().map(|(d, n, t)| json!({ "destino": d, "veces": n, "ultimo": t })).collect();
    let motores: Vec<Value> = crate::salida::MOTORES.iter().map(|(m, l)| json!({ "motor": m, "sitios": l })).collect();
    let libres: Vec<Value> = e.0.datos.agentes().into_iter().filter(|f| crate::salida::libre(f.id)).map(|f| json!({ "id": f.id, "nombre": f.nombre })).collect();
    Ok(Json(json!({ "motores": motores, "extras": crate::salida::extras(&e.0.datos), "ollamas": crate::ia_local::ollamas_para_salida(&e), "bloqueados": bloq, "libres": libres })))
}

async fn poner_salida(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Value>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let lineas: Vec<String> = p["extras"].as_array().ok_or_else(|| error(StatusCode::BAD_REQUEST, "Falta la lista"))?.iter().filter_map(|x| x.as_str().map(String::from)).collect();
    crate::salida::poner_extras(&e.0.datos, &lineas).map_err(|m| error(StatusCode::BAD_REQUEST, &m))?;
    crate::ia_local::salida_al_dia(&e);
    crate::bitacora::anotar(&e, "agente", &format!("{} cambió los sitios a los que pueden salir los agentes: {}", yo.usuario, crate::salida::extras(&e.0.datos).join(", ")), json!({ "ruta": "agentes" }));
    ver_salida(State(e), h).await
}

async fn ver_reglas(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let guardadas = e.0.datos.ajuste("reglas_generales");
    Ok(Json(json!({ "texto": guardadas.clone().unwrap_or_else(|| ag::PLANTILLA_REGLAS.to_string()), "plantilla": guardadas.is_none() })))
}

async fn poner_reglas(State(e): State<Estado>, h: HeaderMap, Json(p): Json<Texto>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if p.texto.len() > MAX_REGLAS {
        return Err(error(StatusCode::BAD_REQUEST, "Las reglas son demasiado largas (máximo 20 000 caracteres)"));
    }
    e.0.datos.poner_ajuste("reglas_generales", p.texto.trim()).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron guardar"))?;
    let todos: Vec<i64> = e.0.datos.agentes().iter().map(|a| a.id).collect();
    refrescar_reglas(&e, &todos).await;
    Ok(Json(json!({ "texto": p.texto.trim(), "plantilla": false })))
}

// ---------- carpetas ----------

/// Rutas del sistema que nunca se dan a un agente, ni ellas ni lo que contienen ni lo que las contiene.
pub(crate) const RUTAS_PROHIBIDAS: &[&str] = &[
    "/etc", "/proc", "/sys", "/dev", "/boot", "/run", "/var/run", "/root", "/usr", "/bin", "/sbin", "/lib", "/lib64", "/snap",
    "/var/lib/docker", "/var/lib/containerd", "/var/lib/crewdeck", "/var/log",
];

fn validar_ruta(ruta: &str) -> Result<String, &'static str> {
    let p = std::path::Path::new(ruta.trim());
    if !p.is_absolute() {
        return Err("La ruta debe empezar con /");
    }
    let real = std::fs::canonicalize(p).map_err(|_| "Esa carpeta no existe o Crewdeck no puede verla")?;
    if !real.is_dir() {
        return Err("Esa ruta no es una carpeta");
    }
    let texto = real.to_string_lossy().to_string();
    if texto.contains(',') || texto.contains('\n') {
        return Err("La ruta no puede tener comas ni saltos de línea");
    }
    if real == std::path::Path::new("/home") {
        return Err("No se puede dar /home entero: elige una carpeta dentro");
    }
    for x in RUTAS_PROHIBIDAS {
        let x = std::path::Path::new(x);
        if real.starts_with(x) || x.starts_with(&real) {
            return Err("Esa carpeta es del sistema y no se puede dar a los agentes");
        }
    }
    Ok(texto)
}

fn vista_carpetas(e: &Estado) -> Value {
    json!(e.0.datos.carpetas().into_iter().map(|c| {
        let existe = std::path::Path::new(&c.ruta).is_dir();
        let escribible = ag::escribible_para_agente(&c.ruta);
        json!({ "id": c.id, "nombre": c.nombre, "ruta": c.ruta, "destino": format!("/carpetas/{}", c.nombre),
                "existe": existe, "escribible": escribible, "agentes": c.agentes })
    }).collect::<Vec<_>>())
}

async fn lista_carpetas(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(vista_carpetas(&e)))
}

#[derive(Deserialize)]
struct NuevaCarpeta {
    nombre: String,
    ruta: String,
    /// Fuera de /mnt, /media, /srv y /DATA el portero de Docker pide la contraseña (y el código) para dejarla montar.
    #[serde(default)]
    mi_contrasena: String,
    #[serde(default)]
    codigo: String,
    /// El código del portero (TOTP propio del ayudante): ver `portero::conceder`.
    #[serde(default)]
    codigo_portero: String,
}

async fn crear_carpeta(State(e): State<Estado>, ConnectInfo(dir): ConnectInfo<SocketAddr>, h: HeaderMap, Json(p): Json<NuevaCarpeta>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let nombre = p.nombre.trim().to_lowercase();
    if !(1..=40).contains(&nombre.len()) || !nombre.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') || nombre.starts_with('-') {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre debe tener de 1 a 40 caracteres: letras sin acentos, números, guion o guion bajo"));
    }
    let ruta = validar_ruta(&p.ruta).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
    // El portero de Docker solo deja montar en los contenedores lo de su lista: fuera de las raíces libres, la carpeta
    // se registra en el ayudante con la contraseña del administrador (no se fía del núcleo).
    if crate::ayudante::disponible() && !crate::portero::carpeta_libre(&ruta).await {
        exigir_reautenticacion(&e, dir.ip(), &yo, &p.mi_contrasena, &p.codigo).map_err(|mut x| {
            if let Some(v) = x.2.as_mut() {
                v["delicado"] = json!([format!("Los contenedores podrán montar {ruta}")]);
            }
            x
        })?;
        let v = crate::portero::registrar_carpeta(&e, &yo.usuario, &ruta, &p.mi_contrasena, &p.codigo_portero).await.map_err(|m| error(StatusCode::FORBIDDEN, &m))?;
        let delicado = json!([format!("Los contenedores podrán montar {ruta}")]);
        if let Some(x) = crate::portero::falta_codigo(&v, if yo.totp_activo { "contrasena_y_codigo" } else { "contrasena" }, Some(&delicado)) {
            return Err(x);
        }
    }
    e.0.datos.crear_carpeta(&nombre, &ruta).map_err(|_| error(StatusCode::CONFLICT, "Ya hay una carpeta con ese nombre"))?;
    Ok(Json(vista_carpetas(&e)))
}

/// Recrea los contenedores de los agentes para que vean sus carpetas nuevas.
async fn aplicar_carpetas(e: &Estado, agentes: &[i64]) -> R<()> {
    for &id in agentes {
        let Some(f) = e.0.datos.agente(id) else { continue };
        if ag::estado_contenedor(id).await == "preparando" {
            continue; // se creará con sus carpetas al terminar de prepararse
        }
        ag::recrear(id, &f.tipo, &montajes(e, id)).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &format!("No se pudo aplicar a «{}»: {m}", f.nombre)))?;
    }
    refrescar_reglas(e, agentes).await;
    Ok(())
}

fn comprobar_libres(e: &Estado, agentes: &[i64]) -> R<()> {
    if agentes.iter().any(|id| e.0.agentes.ocupado(*id)) {
        return Err(error(StatusCode::CONFLICT, "Un agente está respondiendo; espera a que termine para cambiar sus carpetas"));
    }
    Ok(())
}

async fn borrar_carpeta(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let usan: Vec<i64> = e.0.datos.carpetas().into_iter().find(|c| c.id == id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Esa carpeta no existe"))?.agentes.iter().map(|a| a.agente).collect();
    comprobar_libres(&e, &usan)?;
    let en_dlna = e.0.datos.c().query_row("SELECT 1 FROM dlna_carpetas WHERE carpeta=?1", [id], |_| Ok(())).is_ok();
    let afectados = e.0.datos.borrar_carpeta(id);
    if en_dlna {
        crate::dlna::carpetas_cambiaron(&e);
    }
    aplicar_carpetas(&e, &afectados).await?;
    Ok(Json(vista_carpetas(&e)))
}

#[derive(Deserialize)]
struct Permiso {
    permiso: String,
}

async fn dar_carpeta(State(e): State<Estado>, h: HeaderMap, Path((id, agente)): Path<(i64, i64)>, Json(p): Json<Permiso>) -> R<Json<Value>> {
    admin(&e, &h)?;
    if !["ro", "rw"].contains(&p.permiso.as_str()) {
        return Err(error(StatusCode::BAD_REQUEST, "El permiso es «ro» (solo lectura) o «rw» (lectura y escritura)"));
    }
    if !e.0.datos.carpetas().iter().any(|c| c.id == id) {
        return Err(error(StatusCode::NOT_FOUND, "Esa carpeta no existe"));
    }
    fila(&e, agente)?;
    comprobar_libres(&e, &[agente])?;
    e.0.datos.dar_carpeta(id, agente, Some(&p.permiso)).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    aplicar_carpetas(&e, &[agente]).await?;
    Ok(Json(vista_carpetas(&e)))
}

async fn quitar_carpeta(State(e): State<Estado>, h: HeaderMap, Path((id, agente)): Path<(i64, i64)>) -> R<Json<Value>> {
    admin(&e, &h)?;
    fila(&e, agente)?;
    comprobar_libres(&e, &[agente])?;
    e.0.datos.dar_carpeta(id, agente, None).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    aplicar_carpetas(&e, &[agente]).await?;
    Ok(Json(vista_carpetas(&e)))
}

#[derive(Deserialize)]
struct Explorar {
    ruta: Option<String>,
}

/// Lista las subcarpetas de una ruta del servidor, para elegir cuál dar a los agentes.
async fn explorar_carpetas(State(e): State<Estado>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<Explorar>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let ruta = std::fs::canonicalize(q.ruta.as_deref().unwrap_or("/")).map_err(|_| error(StatusCode::NOT_FOUND, "Esa carpeta no existe"))?;
    let lectura = std::fs::read_dir(&ruta).map_err(|_| error(StatusCode::FORBIDDEN, "Crewdeck no puede abrir esa carpeta"))?;
    let mut carpetas: Vec<String> = lectura
        .filter_map(Result::ok)
        .filter(|x| x.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|x| x.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.'))
        .collect();
    carpetas.sort_by_key(|n| n.to_lowercase());
    let texto = ruta.to_string_lossy().to_string();
    Ok(Json(json!({
        "ruta": texto,
        "padre": ruta.parent().map(|p| p.to_string_lossy().to_string()),
        "se_puede_dar": validar_ruta(&texto).is_ok(),
        "carpetas": carpetas,
    })))
}

async fn reintentar_agente(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let f = fila(&e, id)?;
    sin_contenedor(&f)?;
    if ag::estado_contenedor(id).await != "preparando" {
        return Err(error(StatusCode::CONFLICT, "Este agente ya está preparado"));
    }
    if e.0.agentes.estado_imagen(&f.tipo).construyendo {
        return Err(error(StatusCode::CONFLICT, "Ya se está preparando"));
    }
    e.0.agentes.preparar(f.tipo.clone(), id, e.0.config.datos.clone(), montajes(&e, id));
    Ok(Json(vista_agente(&e, f).await))
}

// ---------- memoria compartida ----------

use crate::git as gt;

#[derive(Deserialize)]
struct RutaQ {
    ruta: Option<String>,
}

async fn ver_memoria(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    let (hoy, limite) = e.0.datos.fechas_locales(7);
    Ok(Json(json!({
        "archivos": gt::archivos_memoria(&e.0.config.datos),
        "pendientes": gt::pendientes_proximos(&e.0.config.datos, &hoy, &limite),
    })))
}

async fn leer_memoria(State(e): State<Estado>, h: HeaderMap, axum::extract::Query(q): axum::extract::Query<RutaQ>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let rel = q.ruta.unwrap_or_default();
    let p = gt::ruta_memoria(&e.0.config.datos, &rel).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
    let meta = std::fs::metadata(&p).map_err(|_| error(StatusCode::NOT_FOUND, "Ese archivo no existe"))?;
    if meta.len() > 2_000_000 {
        return Err(error(StatusCode::PAYLOAD_TOO_LARGE, "El archivo es demasiado grande para abrirlo aquí"));
    }
    let texto = std::fs::read_to_string(&p).map_err(|_| error(StatusCode::UNPROCESSABLE_ENTITY, "No se pudo leer (¿no es texto?)"))?;
    Ok(Json(json!({ "ruta": rel.trim_start_matches('/'), "texto": texto, "historial": gt::historial_memoria(&e.0.config.datos, Some(rel.trim_start_matches('/'))).await })))
}

#[derive(Deserialize)]
struct ArchivoNuevo {
    ruta: String,
    texto: String,
}

async fn escribir_memoria(State(e): State<Estado>, h: HeaderMap, Json(a): Json<ArchivoNuevo>) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    if a.texto.len() > 1_000_000 {
        return Err(error(StatusCode::PAYLOAD_TOO_LARGE, "El texto es demasiado largo"));
    }
    let p = gt::ruta_memoria(&e.0.config.datos, &a.ruta).map_err(|m| error(StatusCode::BAD_REQUEST, m))?;
    let _ = p;
    gt::escribir_memoria_en(&e.0.config.datos, &a.ruta, &a.texto).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &format!("No se pudo guardar: {m}")))?;
    let rel = a.ruta.trim().trim_start_matches('/');
    gt::guardar_memoria(&e.0.config.datos, &format!("Web ({}): {rel}", u.usuario)).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(json!({ "ok": true, "ruta": rel })))
}

async fn historial_memoria(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(json!(gt::historial_memoria(&e.0.config.datos, None).await)))
}

async fn guardar_memoria(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    let u = admin(&e, &h)?;
    let hubo = gt::guardar_memoria(&e.0.config.datos, &format!("Guardado desde la web ({})", u.usuario)).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(json!({ "ok": true, "cambios": hubo })))
}

// ---------- repositorios ----------

async fn vista_repos(e: &Estado) -> Value {
    let mut v = vec![];
    for r in e.0.datos.repos() {
        v.push(json!({
            "id": r.id, "nombre": r.nombre, "url": r.url, "remoto": r.url.is_some(),
            "tiene_token": gt::tiene_token(&e.0.config.datos, r.id),
            "destino": gt::destino_trabajo(&r.nombre),
            "agentes": r.agentes,
            "sin_subir": gt::sin_subir(&e.0.config.datos, &r.nombre).await,
            "commits": gt::ultimos_commits(&e.0.config.datos, &r.nombre).await,
        }));
    }
    json!(v)
}

async fn lista_repos(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    admin(&e, &h)?;
    Ok(Json(vista_repos(&e).await))
}

#[derive(Deserialize)]
struct NuevoRepo {
    nombre: String,
    url: Option<String>,
    usuario: Option<String>,
    token: Option<String>,
    /// Con Forgejo como destino: no crearlo ahí (encargo 66).
    #[serde(default)]
    solo_local: bool,
}

fn token_valido(t: &str) -> bool {
    (8..=400).contains(&t.len()) && !t.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn usuario_git(u: Option<&str>) -> R<String> {
    let u = u.unwrap_or("").trim();
    let u = if u.is_empty() { "crewdeck" } else { u };
    if u.len() > 100 || !u.chars().all(|c| c.is_alphanumeric() || "._-".contains(c)) {
        return Err(error(StatusCode::BAD_REQUEST, "Usuario no válido"));
    }
    Ok(u.to_string())
}

async fn crear_repo(State(e): State<Estado>, h: HeaderMap, Json(p): Json<NuevoRepo>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let nombre = p.nombre.trim().to_lowercase();
    if !(1..=40).contains(&nombre.len()) || !nombre.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') || nombre.starts_with(['-', '_']) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre debe tener de 1 a 40 caracteres: letras sin acentos, números, guion o guion bajo"));
    }
    let url = p.url.as_deref().map(str::trim).filter(|u| !u.is_empty());
    if let Some(u) = url {
        if !gt::url_valida(u) {
            return Err(error(StatusCode::BAD_REQUEST, "La dirección debe ser https://servidor/usuario/repo (sin usuario ni token dentro: el token va en su campo)"));
        }
    }
    let token = p.token.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if token.is_some_and(|t| !token_valido(t)) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese token no parece válido"));
    }
    if token.is_some() && url.is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "Un repositorio solo local no usa token"));
    }
    let mut usuario = usuario_git(p.usuario.as_deref())?;
    if e.0.datos.repos().iter().any(|r| r.nombre == nombre) {
        return Err(error(StatusCode::CONFLICT, "Ya hay un repositorio con ese nombre"));
    }
    // Sin dirección y con Forgejo como destino: se crea allí y se conecta solo (encargo 66).
    let mut remoto: Option<crate::forgejo::RepoRemoto> = None;
    if url.is_none() && !p.solo_local {
        if let Some(r) = crate::forgejo::crear_repo_remoto(&e, &nombre).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &format!("No se pudo crear en Forgejo: {m}")))? {
            usuario = r.usuario.clone();
            remoto = Some(r);
        }
    }
    // Si algo de aquí en adelante falla, el repositorio recién creado en Forgejo se borra (encargo 66b): si no, se
    // quedaría huérfano y reintentar con el mismo nombre daría «ya hay un repositorio».
    let deshacer = |cod: StatusCode, m: String| {
        let e = e.clone();
        let remoto = remoto.as_ref();
        async move {
            let Some(r) = remoto else { return error(cod, &m) };
            match crate::forgejo::borrar_repo_remoto(&e, r).await {
                Ok(()) => error(cod, &format!("{m} (se deshizo el repositorio en Forgejo)")),
                Err(x) => error(cod, &format!("{m}. Además no se pudo borrar «{}» en Forgejo ({x}): bórralo allí antes de reintentar", r.ruta())),
            }
        }
    };
    let url = remoto.as_ref().map(|r| r.url.as_str()).or(url);
    let token = remoto.as_ref().map(|r| r.token.as_str()).or(token);
    let id = match e.0.datos.crear_repo(&nombre, url) {
        Ok(id) => id,
        Err(_) => return Err(deshacer(StatusCode::CONFLICT, "Ya hay un repositorio con ese nombre".into()).await),
    };
    let datos = &e.0.config.datos;
    let r = async {
        if let Some(t) = token {
            gt::guardar_token(datos, id, &usuario, t)?;
        }
        gt::crear_repo(datos, id, &nombre, url).await
    }
    .await;
    if let Err(m) = r {
        gt::quitar_token(datos, id);
        e.0.datos.borrar_repo(id);
        return Err(deshacer(StatusCode::BAD_GATEWAY, format!("No se pudo preparar el repositorio: {m}")).await);
    }
    Ok(Json(vista_repos(&e).await))
}

#[derive(Deserialize)]
struct TrabajarRepo {
    ruta: String,
    #[serde(default)]
    nombre: Option<String>,
}

/// «Trabajar aquí» (2026-12-31): un repositorio que ya está en el Forgejo de Crewdeck pasa a la lista de los agentes,
/// clonado y conectado con el token de git de Crewdeck (solo `write:repository`).
async fn trabajar_repo(State(e): State<Estado>, h: HeaderMap, Json(p): Json<TrabajarRepo>) -> R<Json<Value>> {
    let yo = admin(&e, &h)?;
    let (url, usuario, token, sugerido) = crate::forgejo::para_clonar(&e, p.ruta.trim()).await.map_err(|(c, m)| error(c, &m))?;
    let nombre = p.nombre.as_deref().map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).unwrap_or(sugerido);
    if !(1..=40).contains(&nombre.len()) || !nombre.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') || nombre.starts_with(['-', '_']) {
        return Err(error(StatusCode::BAD_REQUEST, "El nombre debe tener de 1 a 40 caracteres: letras sin acentos, números, guion o guion bajo"));
    }
    let locales = e.0.datos.repos();
    if locales.iter().any(|r| r.url.as_deref() == Some(url.as_str())) {
        return Err(error(StatusCode::CONFLICT, "Ese repositorio ya está en la lista"));
    }
    if locales.iter().any(|r| r.nombre == nombre) {
        return Err(error(StatusCode::CONFLICT, &format!("Ya hay un repositorio con el nombre «{nombre}»: elige otro")));
    }
    let id = e.0.datos.crear_repo(&nombre, Some(&url)).map_err(|_| error(StatusCode::CONFLICT, "Ya hay un repositorio con ese nombre"))?;
    let datos = &e.0.config.datos;
    let r = async {
        gt::guardar_token(datos, id, &usuario, &token)?;
        gt::crear_repo(datos, id, &nombre, Some(&url)).await
    }
    .await;
    if let Err(m) = r {
        gt::quitar_token(datos, id);
        e.0.datos.borrar_repo(id);
        return Err(error(StatusCode::BAD_GATEWAY, &format!("No se pudo traer el repositorio: {m}")));
    }
    crate::bitacora::anotar(&e, "repos", &format!("{} trajo {} de Forgejo para los agentes", yo.usuario, p.ruta.trim()), json!({ "ruta": "repos" }));
    Ok(Json(vista_repos(&e).await))
}

fn repo_o_404(e: &Estado, id: i64) -> R<crate::datos::Repo> {
    e.0.datos.repo(id).ok_or_else(|| error(StatusCode::NOT_FOUND, "Ese repositorio no existe"))
}

async fn borrar_repo(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let r = repo_o_404(&e, id)?;
    let usan: Vec<i64> = r.agentes.iter().map(|a| a.agente).collect();
    comprobar_libres(&e, &usan)?;
    e.0.datos.borrar_repo(id);
    aplicar_carpetas(&e, &usan).await?;
    gt::quitar_token(&e.0.config.datos, id);
    gt::borrar_repo(&e.0.config.datos, &r.nombre).await.map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(vista_repos(&e).await))
}

#[derive(Deserialize)]
struct TokenRepo {
    usuario: Option<String>,
    token: String,
}

async fn token_repo(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<TokenRepo>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let r = repo_o_404(&e, id)?;
    if r.url.is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "Un repositorio solo local no usa token"));
    }
    let t = p.token.trim();
    if !token_valido(t) {
        return Err(error(StatusCode::BAD_REQUEST, "Ese token no parece válido"));
    }
    let usuario = usuario_git(p.usuario.as_deref())?;
    gt::guardar_token(&e.0.config.datos, id, &usuario, t).map_err(|m| error(StatusCode::INTERNAL_SERVER_ERROR, &m))?;
    Ok(Json(vista_repos(&e).await))
}

async fn quitar_token_repo(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    repo_o_404(&e, id)?;
    gt::quitar_token(&e.0.config.datos, id);
    Ok(Json(vista_repos(&e).await))
}

async fn traer_repo(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let r = repo_o_404(&e, id)?;
    if r.url.is_none() {
        return Err(error(StatusCode::BAD_REQUEST, "Es un repositorio solo local: no hay de dónde traer"));
    }
    let m = gt::traer(&e.0.config.datos, id, &r.nombre).await.map_err(|m| error(StatusCode::BAD_GATEWAY, &m))?;
    Ok(Json(json!({ "mensaje": m, "repos": vista_repos(&e).await })))
}

#[derive(Deserialize)]
struct Subir {
    rama: String,
}

async fn subir_repo(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Json(p): Json<Subir>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let r = repo_o_404(&e, id)?;
    let rama = p.rama.trim();
    if !gt::rama_valida(rama) {
        return Err(error(StatusCode::BAD_REQUEST, "Nombre de rama no válido"));
    }
    let m = gt::subir(&e.0.config.datos, id, &r.nombre, rama, r.url.is_some()).await.map_err(|m| error(StatusCode::CONFLICT, &m))?;
    Ok(Json(json!({ "mensaje": m, "repos": vista_repos(&e).await })))
}

async fn dar_repo(State(e): State<Estado>, h: HeaderMap, Path((id, agente)): Path<(i64, i64)>) -> R<Json<Value>> {
    admin(&e, &h)?;
    repo_o_404(&e, id)?;
    fila(&e, agente)?;
    comprobar_libres(&e, &[agente])?;
    e.0.datos.dar_repo(id, agente, true).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    aplicar_carpetas(&e, &[agente]).await?;
    Ok(Json(vista_repos(&e).await))
}

async fn quitar_repo(State(e): State<Estado>, h: HeaderMap, Path((id, agente)): Path<(i64, i64)>) -> R<Json<Value>> {
    admin(&e, &h)?;
    repo_o_404(&e, id)?;
    fila(&e, agente)?;
    comprobar_libres(&e, &[agente])?;
    e.0.datos.dar_repo(id, agente, false).map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo guardar"))?;
    aplicar_carpetas(&e, &[agente]).await?;
    Ok(Json(vista_repos(&e).await))
}

#[cfg(test)]
mod pruebas {
    use super::validar_ruta;

    #[test]
    fn rutas_prohibidas() {
        for r in ["/", "/etc", "/etc/ssh", "/var", "/var/lib", "/var/lib/crewdeck", "/var/lib/docker/volumes", "/usr", "/home", "/proc/1", "/root", "/run", "/no/existe", "relativa", "/tmp/../etc"] {
            assert!(validar_ruta(r).is_err(), "{r}");
        }
        assert_eq!(validar_ruta("/tmp"), Ok("/tmp".to_string()));
    }
}
