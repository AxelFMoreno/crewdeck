//! Base de datos (SQLite) y archivos de la carpeta de datos.

use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Datos {
    con: Arc<Mutex<Connection>>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Usuario {
    pub id: i64,
    pub usuario: String,
    pub rol: String,
    pub tema: String,
    pub menu_plegado: bool,
    pub totp_activo: bool,
}

pub const TEMAS: &[&str] = &["terracota", "pizarra", "bosque", "medianoche", "claro", "automatico"];
const DURACION_SESION: i64 = 30 * 24 * 3600;

pub fn ahora() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Código legible sin caracteres que se confunden (0/O, 1/I/l).
pub fn codigo_aleatorio(n: usize) -> String {
    const A: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut r = rand::thread_rng();
    (0..n).map(|_| A[r.gen_range(0..A.len())] as char).collect()
}

pub fn huella(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

impl Datos {
    pub fn abrir(dir: &Path) -> rusqlite::Result<Self> {
        let _ = std::fs::create_dir_all(dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        let con = Connection::open(dir.join("crewdeck.db"))?;
        crate::columnas::iniciar(dir);
        con.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA secure_delete=ON;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS ajustes (clave TEXT PRIMARY KEY, valor TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS usuarios (
               id INTEGER PRIMARY KEY, usuario TEXT NOT NULL UNIQUE COLLATE NOCASE, hash TEXT NOT NULL,
               rol TEXT NOT NULL DEFAULT 'miembro', tema TEXT NOT NULL DEFAULT 'terracota',
               menu_plegado INTEGER NOT NULL DEFAULT 0, totp_secreto TEXT, creado INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS sesiones (
               huella TEXT PRIMARY KEY, usuario_id INTEGER NOT NULL REFERENCES usuarios(id) ON DELETE CASCADE,
               creada INTEGER NOT NULL, expira INTEGER NOT NULL, ip TEXT);
             CREATE TABLE IF NOT EXISTS agentes (
               id INTEGER PRIMARY KEY, nombre TEXT NOT NULL UNIQUE COLLATE NOCASE, tipo TEXT NOT NULL,
               creado INTEGER NOT NULL, ultima_respuesta INTEGER, preguntas INTEGER NOT NULL DEFAULT 0,
               coste_usd REAL NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS turnos (
               id INTEGER PRIMARY KEY, agente INTEGER NOT NULL REFERENCES agentes(id) ON DELETE CASCADE,
               momento INTEGER NOT NULL, coste_usd REAL NOT NULL DEFAULT 0, duracion_ms INTEGER NOT NULL DEFAULT 0,
               error INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX IF NOT EXISTS turnos_agente ON turnos(agente, momento);
             CREATE TABLE IF NOT EXISTS carpetas (
               id INTEGER PRIMARY KEY, nombre TEXT NOT NULL UNIQUE COLLATE NOCASE, ruta TEXT NOT NULL, creado INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS carpeta_agente (
               carpeta INTEGER NOT NULL REFERENCES carpetas(id) ON DELETE CASCADE,
               agente INTEGER NOT NULL REFERENCES agentes(id) ON DELETE CASCADE,
               permiso TEXT NOT NULL CHECK (permiso IN ('ro','rw')), PRIMARY KEY (carpeta, agente));
             CREATE TABLE IF NOT EXISTS repos (
               id INTEGER PRIMARY KEY, nombre TEXT NOT NULL UNIQUE COLLATE NOCASE, url TEXT, creado INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS repo_agente (
               repo INTEGER NOT NULL REFERENCES repos(id) ON DELETE CASCADE,
               agente INTEGER NOT NULL REFERENCES agentes(id) ON DELETE CASCADE, PRIMARY KEY (repo, agente));",
        )?;
        crate::chat::crear_tablas(&con)?;
        crate::pwa::crear_tablas(&con)?;
        crate::equipos::crear_tablas(&con)?;
        crate::equipo_agente::crear_tablas(&con)?;
        crate::peticiones::crear_tablas(&con)?;
        crate::telegram::crear_tablas(&con)?;
        crate::monitoreo::crear_tablas(&con)?;
        crate::energia::crear_tablas(&con)?;
        crate::salud::crear_tablas(&con)?;
        crate::smb::crear_tablas(&con)?;
        crate::nfs::crear_tablas(&con)?;
        crate::complementos::crear_tablas(&con)?;
        crate::dispositivos::crear_tablas(&con)?;
        crate::sincronizar::crear_tablas(&con)?;
        crate::dlna::crear_tablas(&con)?;
        crate::busqueda_ia::crear_tablas(&con)?;
        crate::ia_local::crear_tablas(&con)?;
        crate::computadoras::crear_tablas(&con)?;
        crate::tienda::crear_tablas(&con)?;
        crate::notas::crear_tablas(&con)?;
        crate::bitacora::crear_tablas(&con)?;
        crate::seguridad::crear_tablas(&con)?;
        crate::respaldos::crear_tablas(&con)?;
        crate::vpn::crear_tablas(&con)?;
        crate::accesos::crear_tablas(&con)?;
        crate::monitor::crear_tablas(&con)?;
        crate::despliegues::crear_tablas(&con)?;
        crate::tareas::crear_tablas(&con)?;
        crate::chat_app::crear_tablas(&con)?;
        crate::nubes::crear_tablas(&con)?;
        crate::copias::crear_tablas(&con)?;
        crate::sedes::crear_tablas(&con)?;
        crate::vms::crear_tablas(&con)?;
        crate::vms_agentes::crear_tablas(&con)?;
        crate::docker_agentes::crear_tablas(&con)?;
        crate::apps_agentes::crear_tablas(&con)?;
        crate::codigo::crear_tablas(&con)?;
        crate::etiquetas::crear_tablas(&con)?;
    crate::tienda_equipos::crear_tablas(&con)?;
        // Migraciones sencillas: columnas añadidas después (se ignora si ya existen).
        for m in [
            "ALTER TABLE usuarios ADD COLUMN totp_pendiente TEXT",
            "ALTER TABLE usuarios ADD COLUMN totp_ultimo INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE sesiones ADD COLUMN agente TEXT",
            "ALTER TABLE sesiones ADD COLUMN usada INTEGER",
            "ALTER TABLE agentes ADD COLUMN reglas TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE agentes ADD COLUMN tope_5h INTEGER",
            "ALTER TABLE agentes ADD COLUMN tope_semana INTEGER",
            "ALTER TABLE agentes ADD COLUMN tope_dia INTEGER",
            "ALTER TABLE agentes ADD COLUMN tope_usd_mes REAL",
            "ALTER TABLE agentes ADD COLUMN al_tope TEXT NOT NULL DEFAULT 'pausar'",
            "ALTER TABLE agentes ADD COLUMN tokens INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE turnos ADD COLUMN tokens INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE turnos ADD COLUMN sala INTEGER",
            "ALTER TABLE turnos ADD COLUMN modelo TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE smb_compartidas ADD COLUMN uso TEXT NOT NULL DEFAULT 'normal'",
            "ALTER TABLE smb_compartidas ADD COLUMN max_gb INTEGER",
            "ALTER TABLE smb_compartidas ADD COLUMN aviso_dias INTEGER NOT NULL DEFAULT 7",
        ] {
            let _ = con.execute(m, []);
        }
        Ok(Self { con: Arc::new(Mutex::new(con)) })
    }

    pub(crate) fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.con.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn ajuste(&self, clave: &str) -> Option<String> {
        self.c().query_row("SELECT valor FROM ajustes WHERE clave=?1", [clave], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn poner_ajuste(&self, clave: &str, valor: &str) -> rusqlite::Result<()> {
        self.c().execute("INSERT INTO ajustes(clave,valor) VALUES(?1,?2) ON CONFLICT(clave) DO UPDATE SET valor=excluded.valor", params![clave, valor])?;
        Ok(())
    }

    pub fn hay_usuarios(&self) -> bool {
        self.c().query_row("SELECT COUNT(*) FROM usuarios", [], |r| r.get::<_, i64>(0)).map(|n| n > 0).unwrap_or(false)
    }

    /// Si todavía no hay administrador, deja un código de primer arranque en `primer-arranque` (solo lo lee root/crewdeck).
    pub fn preparar_primer_arranque(&self, dir: &Path) -> std::io::Result<()> {
        let f = dir.join("primer-arranque");
        if self.hay_usuarios() {
            let _ = std::fs::remove_file(&f);
            return Ok(());
        }
        if !f.exists() {
            std::fs::write(&f, format!("{}\n", codigo_aleatorio(8)))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600))?;
            }
        }
        Ok(())
    }

    pub fn crear_usuario(&self, usuario: &str, hash: &str, rol: &str) -> rusqlite::Result<i64> {
        // Revisión externa, punto 1: el número de una cuenta quitada no se vuelve a usar (un token o una fila que
        // quedara con el número viejo no debe pasar a ser de la cuenta nueva).
        let c = self.c();
        let id: i64 = c.query_row(
            "SELECT MAX(COALESCE((SELECT MAX(id) FROM usuarios),0), COALESCE((SELECT CAST(valor AS INTEGER) FROM ajustes WHERE clave='usuarios_ultimo_id'),0)) + 1",
            [], |r| r.get(0),
        )?;
        c.execute("INSERT INTO usuarios(id,usuario,hash,rol,creado) VALUES(?1,?2,?3,?4,?5)", params![id, usuario, hash, rol, ahora()])?;
        Self::anotar_ultimo_id(&c, id)?;
        Ok(id)
    }

    /// Guarda el número de cuenta más alto que se ha usado (para no repetirlo).
    pub fn anotar_ultimo_id(c: &rusqlite::Connection, id: i64) -> rusqlite::Result<()> {
        c.execute(
            "INSERT INTO ajustes(clave,valor) VALUES('usuarios_ultimo_id',?1) ON CONFLICT(clave) DO UPDATE SET valor=MAX(CAST(valor AS INTEGER), CAST(excluded.valor AS INTEGER))",
            [id.to_string()],
        )?;
        Ok(())
    }

    pub fn hash_de(&self, usuario: &str) -> Option<(i64, String, bool)> {
        self.c()
            .query_row("SELECT id, hash, totp_secreto IS NOT NULL FROM usuarios WHERE usuario=?1", [usuario], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .ok()
            .flatten()
    }

    pub fn usuario(&self, id: i64) -> Option<Usuario> {
        self.c()
            .query_row("SELECT id,usuario,rol,tema,menu_plegado,totp_secreto IS NOT NULL FROM usuarios WHERE id=?1", [id], |r| {
                Ok(Usuario { id: r.get(0)?, usuario: r.get(1)?, rol: r.get(2)?, tema: r.get(3)?, menu_plegado: r.get::<_, i64>(4)? != 0, totp_activo: r.get(5)? })
            })
            .optional()
            .ok()
            .flatten()
    }

    pub fn preferencias(&self, id: i64, tema: Option<&str>, plegado: Option<bool>) -> rusqlite::Result<()> {
        let c = self.c();
        if let Some(t) = tema { c.execute("UPDATE usuarios SET tema=?1 WHERE id=?2", params![t, id])?; }
        if let Some(p) = plegado { c.execute("UPDATE usuarios SET menu_plegado=?1 WHERE id=?2", params![p as i64, id])?; }
        Ok(())
    }

    /// Crea una sesión y devuelve el token (solo se guarda su huella).
    pub fn nueva_sesion(&self, usuario_id: i64, ip: &str, agente: &str) -> rusqlite::Result<String> {
        let mut b = [0u8; 32];
        rand::thread_rng().fill(&mut b);
        let token = hex::encode(b);
        let t = ahora();
        let c = self.c();
        c.execute("DELETE FROM sesiones WHERE expira < ?1", [t])?;
        c.execute("INSERT INTO sesiones(huella,usuario_id,creada,expira,ip,agente,usada) VALUES(?1,?2,?3,?4,?5,?6,?3)", params![huella(&token), usuario_id, t, t + DURACION_SESION, ip, agente.chars().take(200).collect::<String>()])?;
        Ok(token)
    }

    pub fn sesion(&self, token: &str) -> Option<i64> {
        let c = self.c();
        let h = huella(token);
        let id = c
            .query_row("SELECT usuario_id FROM sesiones WHERE huella=?1 AND expira > ?2", params![h, ahora()], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        if id.is_some() {
            let _ = c.execute("UPDATE sesiones SET usada=?2 WHERE huella=?1 AND COALESCE(usada,0) < ?2 - 60", params![h, ahora()]);
        }
        id
    }

    /// El usuario de la sesión con esa huella si sigue viva (sin tocar «usada»; para las sesiones de «Mis apps»).
    pub fn sesion_por_huella(&self, h: &str) -> Option<i64> {
        self.c().query_row("SELECT usuario_id FROM sesiones WHERE huella=?1 AND expira > ?2", params![h, ahora()], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn cerrar_sesion(&self, token: &str) {
        let _ = self.c().execute("DELETE FROM sesiones WHERE huella=?1", [huella(token)]);
    }

    // ---------- cuenta: contraseña, TOTP y sesiones ----------

    pub fn hash_por_id(&self, id: i64) -> Option<String> {
        self.c().query_row("SELECT hash FROM usuarios WHERE id=?1", [id], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn cambiar_hash(&self, id: i64, hash: &str) -> rusqlite::Result<()> {
        self.c().execute("UPDATE usuarios SET hash=?2 WHERE id=?1", params![id, hash]).map(|_| ())
    }

    /// (secreto activo, secreto pendiente, último paso usado)
    pub fn totp(&self, id: i64) -> Option<(Option<String>, Option<String>, i64)> {
        self.c()
            .query_row("SELECT totp_secreto, totp_pendiente, totp_ultimo FROM usuarios WHERE id=?1", [id], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?, r.get(2)?)))
            .optional()
            .ok()
            .flatten()
            // Cifrados con la llave de la bóveda (columnas.rs): con la bóveda bloqueada no se pueden leer.
            .map(|(s, p, u)| (s.and_then(|x| crate::columnas::abrir(&x)), p.and_then(|x| crate::columnas::abrir(&x)), u))
    }

    /// ¿Tiene TOTP pero no se puede leer (bóveda bloqueada)?
    pub fn totp_ilegible(&self, id: i64) -> bool {
        let s: Option<String> = self.c().query_row("SELECT totp_secreto FROM usuarios WHERE id=?1", [id], |r| r.get(0)).ok().flatten();
        s.is_some_and(|x| crate::columnas::abrir(&x).is_none())
    }

    pub fn totp_pendiente(&self, id: i64, secreto: &str) -> rusqlite::Result<()> {
        let sellado = crate::columnas::sellar(secreto).map_err(|_| rusqlite::Error::InvalidQuery)?;
        self.c().execute("UPDATE usuarios SET totp_pendiente=?2 WHERE id=?1", params![id, sellado]).map(|_| ())
    }

    pub fn totp_activar(&self, id: i64, paso: i64) -> rusqlite::Result<()> {
        self.c()
            .execute("UPDATE usuarios SET totp_secreto=totp_pendiente, totp_pendiente=NULL, totp_ultimo=?2 WHERE id=?1 AND totp_pendiente IS NOT NULL", params![id, paso])
            .map(|_| ())
    }

    pub fn totp_usado(&self, id: i64, paso: i64) -> rusqlite::Result<()> {
        self.c().execute("UPDATE usuarios SET totp_ultimo=?2 WHERE id=?1", params![id, paso]).map(|_| ())
    }

    /// Quita el TOTP. Devuelve false si el usuario no existe.
    pub fn totp_quitar(&self, usuario: &str) -> bool {
        self.c()
            .execute("UPDATE usuarios SET totp_secreto=NULL, totp_pendiente=NULL WHERE usuario=?1", [usuario])
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn sesiones_de(&self, usuario_id: i64) -> Vec<Sesion> {
        let c = self.c();
        let Ok(mut q) = c.prepare("SELECT huella, creada, expira, ip, agente, usada FROM sesiones WHERE usuario_id=?1 AND expira > ?2 ORDER BY COALESCE(usada, creada) DESC") else {
            return vec![];
        };
        q.query_map(params![usuario_id, ahora()], |r| {
            let h: String = r.get(0)?;
            Ok(Sesion { id: h[..16].to_string(), creada: r.get(1)?, expira: r.get(2)?, ip: r.get(3)?, agente: r.get(4)?, usada: r.get(5)?, actual: false })
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    /// Cierra la sesión cuyo id (16 primeros caracteres de la huella) coincide.
    pub fn cerrar_sesion_id(&self, usuario_id: i64, id: &str) -> bool {
        if id.len() != 16 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
            return false;
        }
        self.c()
            .execute("DELETE FROM sesiones WHERE usuario_id=?1 AND substr(huella,1,16)=?2", params![usuario_id, id])
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    /// Cierra todas las sesiones del usuario salvo la del token dado.
    pub fn cerrar_otras(&self, usuario_id: i64, token: &str) -> usize {
        self.c()
            .execute("DELETE FROM sesiones WHERE usuario_id=?1 AND huella<>?2", params![usuario_id, huella(token)])
            .unwrap_or(0)
    }

    // ---------- agentes ----------

    pub fn agentes(&self) -> Vec<FilaAgente> {
        let c = self.c();
        let Ok(mut q) = c.prepare("SELECT id,nombre,tipo,creado,ultima_respuesta,preguntas,coste_usd,tokens FROM agentes ORDER BY id") else { return vec![] };
        q.query_map([], fila_agente).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
    }

    pub fn agente(&self, id: i64) -> Option<FilaAgente> {
        self.c().query_row("SELECT id,nombre,tipo,creado,ultima_respuesta,preguntas,coste_usd,tokens FROM agentes WHERE id=?1", [id], fila_agente).optional().ok().flatten()
    }

    /// El id de un agente nunca se repite, aunque se borre el último: lo que el núcleo guarda en memoria de un agente
    /// borrado (un turno aún en curso, su cola de la sala) no puede caerle a uno nuevo, ni tampoco su contenedor.
    pub fn crear_agente(&self, nombre: &str, tipo: &str) -> rusqlite::Result<i64> {
        let mut c = self.c();
        let t = c.transaction()?;
        let id: i64 = t.query_row(
            "SELECT MAX(COALESCE((SELECT MAX(id) FROM agentes),0), COALESCE((SELECT CAST(valor AS INTEGER) FROM ajustes WHERE clave='ultimo_agente'),0)) + 1",
            [],
            |r| r.get(0),
        )?;
        t.execute("INSERT INTO agentes(id,nombre,tipo,creado) VALUES(?1,?2,?3,?4)", params![id, nombre, tipo, ahora()])?;
        t.execute("INSERT INTO ajustes(clave,valor) VALUES('ultimo_agente',?1) ON CONFLICT(clave) DO UPDATE SET valor=excluded.valor", [id.to_string()])?;
        t.commit()?;
        Ok(id)
    }

    pub fn borrar_agente(&self, id: i64) {
        let _ = self.c().execute("DELETE FROM agentes WHERE id=?1", [id]);
    }

    /// Anota un turno. Los que fallan (p. ej. cuenta sin vincular) quedan registrados pero no cuentan para los topes.
    /// `sala` y `modelo` (el elegido, vacío = el de siempre) son para el resumen semanal de la bitácora.
    pub fn anotar_respuesta(&self, id: i64, coste: f64, duracion_ms: u64, error: bool, tokens: u64, sala: Option<i64>, modelo: &str) {
        let c = self.c();
        let tokens = tokens.min(i64::MAX as u64) as i64;
        let _ = c.execute(
            "INSERT INTO turnos(agente,momento,coste_usd,duracion_ms,error,tokens,sala,modelo) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![id, ahora(), coste, duracion_ms as i64, error, tokens, sala, modelo],
        );
        if !error {
            let _ = c.execute("UPDATE agentes SET ultima_respuesta=?2, preguntas=preguntas+1, coste_usd=coste_usd+?3, tokens=tokens+?4 WHERE id=?1", params![id, ahora(), coste, tokens]);
        }
    }

    pub fn reglas_agente(&self, id: i64) -> String {
        self.c().query_row("SELECT reglas FROM agentes WHERE id=?1", [id], |r| r.get(0)).unwrap_or_default()
    }

    pub fn poner_reglas_agente(&self, id: i64, reglas: &str) -> rusqlite::Result<()> {
        self.c().execute("UPDATE agentes SET reglas=?2 WHERE id=?1", params![id, reglas]).map(|_| ())
    }

    pub fn topes(&self, id: i64) -> Topes {
        self.c()
            .query_row("SELECT tope_5h,tope_semana,tope_dia,tope_usd_mes,al_tope FROM agentes WHERE id=?1", [id], |r| {
                Ok(Topes { tope_5h: r.get(0)?, tope_semana: r.get(1)?, tope_dia: r.get(2)?, tope_usd_mes: r.get(3)?, al_tope: r.get(4)? })
            })
            .unwrap_or_default()
    }

    pub fn poner_topes(&self, id: i64, t: &Topes) -> rusqlite::Result<()> {
        self.c()
            .execute(
                "UPDATE agentes SET tope_5h=?2,tope_semana=?3,tope_dia=?4,tope_usd_mes=?5,al_tope=?6 WHERE id=?1",
                params![id, t.tope_5h, t.tope_semana, t.tope_dia, t.tope_usd_mes, t.al_tope],
            )
            .map(|_| ())
    }

    /// Consumo del agente: turnos en las últimas 5 h, últimos 7 días y hoy (hora local), y gasto del mes.
    pub fn uso(&self, id: i64) -> Uso {
        let c = self.c();
        let (dia, mes): (i64, i64) = c
            .query_row(
                "SELECT CAST(strftime('%s','now','localtime','start of day','utc') AS INTEGER),
                        CAST(strftime('%s','now','localtime','start of month','utc') AS INTEGER)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((ahora() - 86400, ahora() - 30 * 86400));
        let t = ahora();
        let cuenta = |desde: i64| -> i64 {
            c.query_row("SELECT COUNT(*) FROM turnos WHERE agente=?1 AND error=0 AND momento>=?2", params![id, desde], |r| r.get(0)).unwrap_or(0)
        };
        Uso {
            turnos_5h: cuenta(t - VENTANA_5H),
            turnos_semana: cuenta(t - VENTANA_SEMANA),
            turnos_dia: cuenta(dia),
            usd_mes: c
                .query_row("SELECT COALESCE(SUM(coste_usd),0) FROM turnos WHERE agente=?1 AND momento>=?2", params![id, mes], |r| r.get(0))
                .unwrap_or(0.0),
        }
    }

    /// Si el agente llegó a algún tope: (motivo, momento en que vuelve a estar libre).
    pub fn pausa(&self, id: i64) -> Option<(String, i64)> {
        let t = self.topes(id);
        let u = self.uso(id);
        let c = self.c();
        // En una ventana móvil se libera cuando sale de ella el turno que hace pasar el tope.
        let libre_en = |ventana: i64, tope: i64, n: i64| -> i64 {
            c.query_row(
                "SELECT momento FROM turnos WHERE agente=?1 AND error=0 AND momento>=?2 ORDER BY momento LIMIT 1 OFFSET ?3",
                params![id, ahora() - ventana, (n - tope).max(0)],
                |r| r.get::<_, i64>(0),
            )
            .map(|m| m + ventana)
            .unwrap_or(ahora() + ventana)
        };
        let siguiente = |q: &str| -> i64 { c.query_row(q, [], |r| r.get(0)).unwrap_or(ahora() + 86400) };
        if let Some(m) = t.tope_5h.filter(|m| u.turnos_5h >= *m) {
            return Some((format!("Llegó a su tope de {m} turnos en 5 horas"), libre_en(VENTANA_5H, m, u.turnos_5h)));
        }
        if let Some(m) = t.tope_dia.filter(|m| u.turnos_dia >= *m) {
            return Some((
                format!("Llegó a su tope de {m} turnos al día"),
                siguiente("SELECT CAST(strftime('%s','now','localtime','start of day','+1 day','utc') AS INTEGER)"),
            ));
        }
        if let Some(m) = t.tope_semana.filter(|m| u.turnos_semana >= *m) {
            return Some((format!("Llegó a su tope de {m} turnos en 7 días"), libre_en(VENTANA_SEMANA, m, u.turnos_semana)));
        }
        if let Some(m) = t.tope_usd_mes.filter(|m| u.usd_mes >= *m) {
            return Some((
                format!("Llegó a su gasto máximo del mes ({m:.2} USD)"),
                siguiente("SELECT CAST(strftime('%s','now','localtime','start of month','+1 month','utc') AS INTEGER)"),
            ));
        }
        None
    }

    /// Hoy y dentro de `dias` días, en hora local del servidor (AAAA-MM-DD).
    pub fn fechas_locales(&self, dias: i64) -> (String, String) {
        self.c()
            .query_row("SELECT date('now','localtime'), date('now','localtime', ?1)", [format!("+{dias} days")], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap_or_default()
    }

    // ---------- carpetas ----------

    pub fn carpetas(&self) -> Vec<Carpeta> {
        let c = self.c();
        let Ok(mut q) = c.prepare("SELECT id,nombre,ruta FROM carpetas ORDER BY nombre") else { return vec![] };
        let mut v: Vec<Carpeta> = q
            .query_map([], |r| Ok(Carpeta { id: r.get(0)?, nombre: r.get(1)?, ruta: r.get(2)?, agentes: vec![] }))
            .map(|f| f.filter_map(Result::ok).collect())
            .unwrap_or_default();
        if let Ok(mut q) = c.prepare("SELECT ca.agente, a.nombre, ca.permiso FROM carpeta_agente ca JOIN agentes a ON a.id=ca.agente WHERE ca.carpeta=?1 ORDER BY a.nombre") {
            for x in v.iter_mut() {
                x.agentes = q
                    .query_map([x.id], |r| Ok(Acceso { agente: r.get(0)?, nombre: r.get(1)?, permiso: r.get(2)? }))
                    .map(|f| f.filter_map(Result::ok).collect())
                    .unwrap_or_default();
            }
        }
        v
    }

    pub fn crear_carpeta(&self, nombre: &str, ruta: &str) -> rusqlite::Result<i64> {
        let c = self.c();
        c.execute("INSERT INTO carpetas(nombre,ruta,creado) VALUES(?1,?2,?3)", params![nombre, ruta, ahora()])?;
        Ok(c.last_insert_rowid())
    }

    /// Quita la carpeta y devuelve los agentes que la tenían (hay que recrear sus contenedores).
    pub fn borrar_carpeta(&self, id: i64) -> Vec<i64> {
        let c = self.c();
        let afectados = c
            .prepare("SELECT agente FROM carpeta_agente WHERE carpeta=?1")
            .and_then(|mut q| q.query_map([id], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()))
            .unwrap_or_default();
        let _ = c.execute("DELETE FROM carpetas WHERE id=?1", [id]);
        afectados
    }

    pub fn dar_carpeta(&self, carpeta: i64, agente: i64, permiso: Option<&str>) -> rusqlite::Result<()> {
        let c = self.c();
        match permiso {
            Some(p) => c.execute(
                "INSERT INTO carpeta_agente(carpeta,agente,permiso) VALUES(?1,?2,?3) ON CONFLICT(carpeta,agente) DO UPDATE SET permiso=?3",
                params![carpeta, agente, p],
            ),
            None => c.execute("DELETE FROM carpeta_agente WHERE carpeta=?1 AND agente=?2", params![carpeta, agente]),
        }
        .map(|_| ())
    }

    // ---------- repositorios ----------

    pub fn repos(&self) -> Vec<Repo> {
        let c = self.c();
        let Ok(mut q) = c.prepare("SELECT id,nombre,url FROM repos ORDER BY nombre") else { return vec![] };
        let mut v: Vec<Repo> = q
            .query_map([], |r| Ok(Repo { id: r.get(0)?, nombre: r.get(1)?, url: r.get(2)?, agentes: vec![] }))
            .map(|f| f.filter_map(Result::ok).collect())
            .unwrap_or_default();
        if let Ok(mut q) = c.prepare("SELECT ra.agente, a.nombre FROM repo_agente ra JOIN agentes a ON a.id=ra.agente WHERE ra.repo=?1 ORDER BY a.nombre") {
            for x in v.iter_mut() {
                x.agentes = q
                    .query_map([x.id], |r| Ok(Acceso { agente: r.get(0)?, nombre: r.get(1)?, permiso: "rw".into() }))
                    .map(|f| f.filter_map(Result::ok).collect())
                    .unwrap_or_default();
            }
        }
        v
    }

    pub fn repo(&self, id: i64) -> Option<Repo> {
        self.repos().into_iter().find(|r| r.id == id)
    }

    pub fn crear_repo(&self, nombre: &str, url: Option<&str>) -> rusqlite::Result<i64> {
        let c = self.c();
        c.execute("INSERT INTO repos(nombre,url,creado) VALUES(?1,?2,?3)", params![nombre, url, ahora()])?;
        Ok(c.last_insert_rowid())
    }

    pub fn borrar_repo(&self, id: i64) {
        let _ = self.c().execute("DELETE FROM repos WHERE id=?1", [id]);
    }

    pub fn dar_repo(&self, repo: i64, agente: i64, dar: bool) -> rusqlite::Result<()> {
        let c = self.c();
        if dar {
            c.execute("INSERT OR IGNORE INTO repo_agente(repo,agente) VALUES(?1,?2)", params![repo, agente])
        } else {
            c.execute("DELETE FROM repo_agente WHERE repo=?1 AND agente=?2", params![repo, agente])
        }
        .map(|_| ())
    }

    pub fn repos_de(&self, agente: i64) -> Vec<String> {
        let c = self.c();
        let Ok(mut q) = c.prepare("SELECT r.nombre FROM repo_agente ra JOIN repos r ON r.id=ra.repo WHERE ra.agente=?1 ORDER BY r.nombre") else { return vec![] };
        q.query_map([agente], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
    }

    /// Carpetas montadas en el contenedor de un agente: (nombre, ruta en el servidor, solo_lectura)
    pub fn montajes(&self, agente: i64) -> Vec<(String, String, bool)> {
        let c = self.c();
        let Ok(mut q) = c.prepare("SELECT c.nombre, c.ruta, ca.permiso FROM carpeta_agente ca JOIN carpetas c ON c.id=ca.carpeta WHERE ca.agente=?1 ORDER BY c.nombre") else {
            return vec![];
        };
        q.query_map([agente], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)? == "ro")))
            .map(|f| f.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }
}

pub const VENTANA_5H: i64 = 5 * 3600;
pub const VENTANA_SEMANA: i64 = 7 * 86400;

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct Topes {
    pub tope_5h: Option<i64>,
    pub tope_semana: Option<i64>,
    pub tope_dia: Option<i64>,
    pub tope_usd_mes: Option<f64>,
    /// "pausar" o "avisar"
    pub al_tope: String,
}

impl Default for Topes {
    fn default() -> Self {
        Self { tope_5h: None, tope_semana: None, tope_dia: None, tope_usd_mes: None, al_tope: "pausar".into() }
    }
}

#[derive(serde::Serialize, Clone, Debug, Default)]
pub struct Uso {
    pub turnos_5h: i64,
    pub turnos_semana: i64,
    pub turnos_dia: i64,
    pub usd_mes: f64,
}

#[derive(serde::Serialize)]
pub struct Carpeta {
    pub id: i64,
    pub nombre: String,
    pub ruta: String,
    pub agentes: Vec<Acceso>,
}

#[derive(serde::Serialize)]
pub struct Repo {
    pub id: i64,
    pub nombre: String,
    pub url: Option<String>,
    pub agentes: Vec<Acceso>,
}

#[derive(serde::Serialize)]
pub struct Acceso {
    pub agente: i64,
    pub nombre: String,
    pub permiso: String,
}

#[derive(serde::Serialize)]
pub struct Sesion {
    pub id: String,
    pub creada: i64,
    pub expira: i64,
    pub ip: Option<String>,
    pub agente: Option<String>,
    pub usada: Option<i64>,
    pub actual: bool,

}

fn fila_agente(r: &rusqlite::Row) -> rusqlite::Result<FilaAgente> {
    Ok(FilaAgente { id: r.get(0)?, nombre: r.get(1)?, tipo: r.get(2)?, creado: r.get(3)?, ultima_respuesta: r.get(4)?, preguntas: r.get(5)?, coste_usd: r.get(6)?, tokens: r.get(7)? })
}

#[derive(serde::Serialize, Clone)]
pub struct FilaAgente {
    pub id: i64,
    pub nombre: String,
    pub tipo: String,
    pub creado: i64,
    pub ultima_respuesta: Option<i64>,
    pub preguntas: i64,
    pub coste_usd: f64,
    /// Tokens usados en total (63b: los CLI que lo dicen).
    pub tokens: i64,
}

#[cfg(test)]
mod pruebas_ids {
    /// Revisión externa, punto 1: al quitar la cuenta con el número más alto, la siguiente no lo reutiliza.
    #[test]
    fn el_numero_de_una_cuenta_quitada_no_se_reutiliza() {
        let d = std::env::temp_dir().join(format!("crewdeck-prueba-ids-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("secretos")).unwrap();
        let b = super::Datos::abrir(&d).unwrap();
        let ana = b.crear_usuario("ana", "x", "administrador").unwrap();
        let luis = b.crear_usuario("luis", "x", "miembro").unwrap();
        assert!(luis > ana);
        b.c().execute("DELETE FROM usuarios WHERE id=?1", [luis]).unwrap();
        let eva = b.crear_usuario("eva", "x", "miembro").unwrap();
        assert!(eva > luis, "la cuenta nueva reutilizó el número {luis}");
        // Una cuenta creada antes del arreglo y quitada después: quitar también anota su número.
        b.c().execute("INSERT INTO usuarios(id,usuario,hash,rol,creado) VALUES(50,'vieja','x','miembro',0)", []).unwrap();
        super::Datos::anotar_ultimo_id(&b.c(), 50).unwrap();
        b.c().execute("DELETE FROM usuarios WHERE id=50", []).unwrap();
        assert!(b.crear_usuario("nueva", "x", "miembro").unwrap() > 50);
        drop(b);
        let _ = std::fs::remove_dir_all(&d);
    }
}
