//! Fase 4, M1 y M2: métricas de este servidor y de los equipos vinculados, con historial y avisos (DISENO §5.6).
//! Se mide con el mismo script de solo lectura (`/proc`, `/sys`, `df`) aquí y, por SSH, en los demás equipos.
//! El equipo 0 es siempre este servidor.

use crate::api::{admin, error, Estado, R};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const CADA: Duration = Duration::from_secs(60);
const GUARDAR_DIAS: i64 = 7;

/// Lee CPU (dos muestras con 1 s entre medias), memoria, carga, tiempo encendido, temperaturas, red y discos.
pub(crate) const SCRIPT: &str = r#"export LC_ALL=C
c() { awk '/^cpu /{t=0;for(k=2;k<=NF;k++)t+=$k;print t, $5+$6}' /proc/stat; }
a=$(c); sleep 1; b=$(c); echo "cpu $a $b"
echo "nucleos $(grep -c ^processor /proc/cpuinfo)"
awk '/^MemTotal:|^MemAvailable:/{print "mem", $1, $2}' /proc/meminfo
echo "carga $(cut -d' ' -f1 /proc/loadavg)"
echo "encendido $(cut -d' ' -f1 /proc/uptime)"
for z in /sys/class/hwmon/hwmon*/temp*_input /sys/class/thermal/thermal_zone*/temp; do [ -r "$z" ] && echo "temp $(cat "$z" 2>/dev/null)"; done
awk 'NR>2{sub(/^ +/,""); i=index($0,":"); n=substr($0,1,i-1); split(substr($0,i+1),v," "); if(n!="lo" && n !~ /^(veth|docker|br-|virbr|tap|tun)/){rx+=v[1]; tx+=v[9]}} END{printf "red %.0f %.0f\n", rx, tx}' /proc/net/dev
d=$(ip -o route show default 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="dev"){print $(i+1); exit}}'); [ -n "$d" ] && echo "mac $(cat /sys/class/net/$d/address 2>/dev/null) $(ip -o -4 addr show dev $d 2>/dev/null | awk '{print $4; exit}')"
df -P -B1 2>/dev/null | awk 'NR>1 && $1 ~ /^\/dev\// && $6 !~ /^\/(boot|snap)/ && !v[$1]++ {m=$6; for(k=7;k<=NF;k++) m=m" "$k; print "disco", $2, $3, m}'
"#;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Muestra {
    pub cpu: Option<f64>,
    pub nucleos: Option<u32>,
    pub ram_total: Option<u64>,
    pub ram_usada: Option<u64>,
    pub carga: Option<f64>,
    pub encendido: Option<u64>,
    pub temp: Option<f64>,
    pub rx: Option<u64>,
    pub tx: Option<u64>,
    /// (montaje, tamaño, usado)
    pub discos: Vec<(String, u64, u64)>,
    /// De la interfaz de la ruta por defecto (para encenderlo con Wake-on-LAN).
    pub mac: Option<String>,
    /// Equipos con batería (la app Android): (porcentaje, enchufado).
    pub bateria: Option<(u8, bool)>,
    pub cidr: Option<String>,
}

impl Muestra {
    fn ram_pct(&self) -> Option<f64> {
        match (self.ram_total, self.ram_usada) {
            (Some(t), Some(u)) if t > 0 => Some(u as f64 * 100.0 / t as f64),
            _ => None,
        }
    }
    /// El disco más lleno (%).
    fn disco_pct(&self) -> Option<f64> {
        self.discos.iter().filter(|d| d.1 > 0).map(|d| d.2 as f64 * 100.0 / d.1 as f64).fold(None, |m, x| Some(m.map_or(x, |y: f64| y.max(x))))
    }
}

pub(crate) fn analizar(t: &str) -> Muestra {
    let mut m = Muestra::default();
    let (mut total, mut libre) = (None, None);
    for l in t.lines() {
        let p: Vec<&str> = l.split_whitespace().collect();
        let n = |i: usize| p.get(i).and_then(|x| x.parse::<f64>().ok());
        match p.first().copied() {
            Some("cpu") => {
                if let (Some(t1), Some(i1), Some(t2), Some(i2)) = (n(1), n(2), n(3), n(4)) {
                    let dt = t2 - t1;
                    if dt > 0.0 {
                        m.cpu = Some(((dt - (i2 - i1)) * 100.0 / dt).clamp(0.0, 100.0));
                    }
                }
            }
            Some("nucleos") => m.nucleos = n(1).map(|x| x as u32),
            Some("mem") if p.get(1) == Some(&"MemTotal:") => total = n(2).map(|x| x as u64 * 1024),
            Some("mem") if p.get(1) == Some(&"MemAvailable:") => libre = n(2).map(|x| x as u64 * 1024),
            Some("carga") => m.carga = n(1),
            Some("encendido") => m.encendido = n(1).map(|x| x as u64),
            Some("bateria") => m.bateria = n(1).filter(|x| (0.0..=100.0).contains(x)).map(|x| (x as u8, n(2) == Some(1.0))),
            Some("temp") => {
                // Milésimas de grado; se queda la más alta con sentido.
                if let Some(x) = n(1).map(|x| x / 1000.0).filter(|x| *x > 0.0 && *x < 150.0) {
                    m.temp = Some(m.temp.map_or(x, |y: f64| y.max(x)));
                }
            }
            Some("red") => {
                m.rx = n(1).map(|x| x as u64);
                m.tx = n(2).map(|x| x as u64);
            }
            Some("mac") if p.len() >= 2 => {
                m.mac = Some(p[1].to_string());
                m.cidr = p.get(2).map(|x| x.to_string());
            }
            Some("disco") if p.len() >= 4 => {
                if let (Some(tam), Some(us)) = (n(1), n(2)) {
                    m.discos.push((p[3..].join(" "), tam as u64, us as u64));
                }
            }
            _ => {}
        }
    }
    if let (Some(t), Some(l)) = (total, libre) {
        m.ram_total = Some(t);
        m.ram_usada = Some(t.saturating_sub(l));
    }
    m
}

// ---------- Estado en memoria ----------

#[derive(Clone, Default)]
struct Ultimo {
    nombre: String,
    muestra: Option<Muestra>,
    momento: i64,
    ultimo_ok: Option<i64>,
    error: Option<String>,
    /// Bytes/s de red desde la medida anterior.
    rx_bps: Option<f64>,
    tx_bps: Option<f64>,
    /// tipo de regla → desde cuándo se cumple la condición.
    desde: HashMap<String, i64>,
}

static ULTIMOS: Mutex<Option<HashMap<i64, Ultimo>>> = Mutex::new(None);

fn con<T: Default, X>(m: &Mutex<Option<T>>, f: impl FnOnce(&mut T) -> X) -> X {
    let mut g = m.lock().unwrap_or_else(|x| x.into_inner());
    f(g.get_or_insert_with(T::default))
}

pub fn crear_tablas(c: &rusqlite::Connection) -> rusqlite::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS metricas (
           equipo INTEGER NOT NULL, momento INTEGER NOT NULL, cpu REAL, ram REAL, temp REAL, carga REAL, disco REAL, rx REAL, tx REAL);
         CREATE INDEX IF NOT EXISTS metricas_equipo ON metricas(equipo, momento);
         CREATE TABLE IF NOT EXISTS avisos_reglas (
           equipo INTEGER NOT NULL, tipo TEXT NOT NULL, umbral REAL NOT NULL, minutos INTEGER NOT NULL, activa INTEGER NOT NULL,
           PRIMARY KEY (equipo, tipo));
         CREATE TABLE IF NOT EXISTS avisos (
           id INTEGER PRIMARY KEY, equipo INTEGER NOT NULL, equipo_nombre TEXT NOT NULL, tipo TEXT NOT NULL, valor REAL, umbral REAL,
           empezo INTEGER NOT NULL, termino INTEGER, texto TEXT NOT NULL);
         CREATE INDEX IF NOT EXISTS avisos_abiertos ON avisos(termino);",
    )
}

// ---------- Reglas ----------

/// Tipos de regla: (tipo, umbral, minutos, unidad, nombre). El equipo -1 guarda las reglas para todos.
const TIPOS: [(&str, f64, i64, &str, &str); 5] = [
    ("cpu", 90.0, 10, "%", "CPU"),
    ("ram", 90.0, 10, "%", "Memoria"),
    ("temp", 85.0, 5, "°C", "Temperatura"),
    ("disco", 90.0, 0, "%", "Disco"),
    ("sin_respuesta", 0.0, 3, "", "Sin respuesta"),
];
const TODOS: i64 = -1;

#[derive(Clone, Copy)]
struct Regla {
    umbral: f64,
    minutos: i64,
    activa: bool,
}

fn regla(e: &Estado, equipo: i64, tipo: &str) -> Regla {
    let c = e.0.datos.c();
    let leer = |eq: i64| c.query_row("SELECT umbral,minutos,activa FROM avisos_reglas WHERE equipo=?1 AND tipo=?2", params![eq, tipo], |r| Ok(Regla { umbral: r.get(0)?, minutos: r.get(1)?, activa: r.get::<_, i64>(2)? == 1 })).ok();
    leer(equipo).or_else(|| leer(TODOS)).unwrap_or_else(|| {
        let d = TIPOS.iter().find(|t| t.0 == tipo).copied().unwrap_or(("", 0.0, 0, "", ""));
        Regla { umbral: d.1, minutos: d.2, activa: true }
    })
}

// ---------- Medir ----------

async fn medir_aqui() -> Result<Muestra, String> {
    let o = tokio::time::timeout(Duration::from_secs(20), tokio::process::Command::new("sh").arg("-c").arg(SCRIPT).kill_on_drop(true).output())
        .await
        .map_err(|_| "tardó demasiado".to_string())?
        .map_err(|x| x.to_string())?;
    Ok(analizar(&String::from_utf8_lossy(&o.stdout)))
}

async fn medir(e: &Estado, id: i64) -> Result<Muestra, String> {
    if id == 0 {
        // En un teléfono, Android no deja leer la CPU, la temperatura ni la batería desde aquí: las manda la app.
        if crate::plataforma::es_android() {
            let propio = crate::equipo_agente::este_telefono(&e.0.datos.c());
            if let Some(Ok(r)) = propio.map(crate::equipo_agente::ultimo) {
                return Ok(analizar(&r.salida));
            }
        }
        return medir_aqui().await;
    }
    if crate::equipo_agente::es_agente(e, id) {
        return crate::equipo_agente::ultimo(id).map(|r| analizar(&r.salida));
    }
    let (codigo, salida) = crate::equipos::ejecutar(e, id, SCRIPT, 20).await;
    let m = analizar(&salida);
    if codigo != 0 && m.cpu.is_none() {
        return Err(salida.lines().last().unwrap_or("no respondió").trim().to_string());
    }
    Ok(m)
}

/// Este servidor (0) y los equipos vinculados que no son él mismo.
fn equipos(e: &Estado) -> Vec<(i64, String)> {
    let mut v = vec![(0, crate::sistema::nombre_equipo())];
    v.extend(crate::equipos::todos(e).into_iter().filter(|x| !x.2).map(|x| (x.0, x.1)));
    v
}

pub fn al_arrancar(e: Estado) {
    tokio::spawn(async move {
        let mut vuelta: u64 = 0;
        loop {
            let lista = equipos(&e);
            let vivos: Vec<i64> = lista.iter().map(|x| x.0).collect();
            con(&ULTIMOS, |u| u.retain(|k, _| vivos.contains(k)));
            let tareas: Vec<_> = lista
                .into_iter()
                .map(|(id, nombre)| {
                    let e = e.clone();
                    tokio::spawn(async move {
                        let r = medir(&e, id).await;
                        guardar(&e, id, &nombre, r);
                    })
                })
                .collect();
            for t in tareas {
                let _ = t.await;
            }
            vuelta += 1;
            if vuelta % 60 == 1 {
                let _ = e.0.datos.c().execute("DELETE FROM metricas WHERE momento < ?1", [crate::datos::ahora() - GUARDAR_DIAS * 86400]);
            }
            tokio::time::sleep(CADA).await;
        }
    });
}

fn guardar(e: &Estado, id: i64, nombre: &str, r: Result<Muestra, String>) {
    let ahora = crate::datos::ahora();
    let mut u = con(&ULTIMOS, |u| u.get(&id).cloned()).unwrap_or_default();
    u.nombre = nombre.to_string();
    match r {
        Ok(m) => {
            if let (Some(prev), Some(rx), Some(tx)) = (u.muestra.as_ref(), m.rx, m.tx) {
                let dt = (ahora - u.momento) as f64;
                if dt > 0.0 && dt < 600.0 {
                    u.rx_bps = prev.rx.filter(|p| *p <= rx).map(|p| (rx - p) as f64 / dt);
                    u.tx_bps = prev.tx.filter(|p| *p <= tx).map(|p| (tx - p) as f64 / dt);
                }
            }
            let _ = e.0.datos.c().execute(
                "INSERT INTO metricas (equipo,momento,cpu,ram,temp,carga,disco,rx,tx) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![id, ahora, m.cpu, m.ram_pct(), m.temp, m.carga, m.disco_pct(), u.rx_bps, u.tx_bps],
            );
            if let Some(mac) = &m.mac {
                crate::energia::recordar(e, id, mac, m.cidr.as_deref());
            }
            u.muestra = Some(m);
            u.momento = ahora;
            u.ultimo_ok = Some(ahora);
            u.error = None;
        }
        Err(x) => {
            u.error = Some(x);
            u.momento = ahora;
        }
    }
    revisar(e, id, &mut u, ahora);
    con(&ULTIMOS, |m| m.insert(id, u));
}

// ---------- Avisos ----------

/// Valor actual de cada tipo (None = no se pudo medir o no aplica).
fn valores(u: &Ultimo) -> Vec<(&'static str, Option<f64>)> {
    let ok = u.error.is_none();
    let m = u.muestra.as_ref().filter(|_| ok);
    vec![
        ("cpu", m.and_then(|m| m.cpu)),
        ("ram", m.and_then(|m| m.ram_pct())),
        ("temp", m.and_then(|m| m.temp)),
        ("disco", m.and_then(|m| m.disco_pct())),
        ("sin_respuesta", Some(if ok { 0.0 } else { 1.0 })),
    ]
}

fn revisar(e: &Estado, id: i64, u: &mut Ultimo, ahora: i64) {
    for (tipo, valor) in valores(u) {
        let r = regla(e, id, tipo);
        let mut cumple = r.activa && valor.is_some_and(|v| if tipo == "sin_respuesta" { v > 0.0 } else { v >= r.umbral });
        // Se apagó o reinició a propósito desde Crewdeck: no es un aviso.
        if tipo == "sin_respuesta" && crate::energia::en_silencio(id, u.error.is_none()) {
            cumple = false;
        }
        let abierto: Option<i64> = e.0.datos.c().query_row("SELECT id FROM avisos WHERE equipo=?1 AND tipo=?2 AND termino IS NULL", params![id, tipo], |x| x.get(0)).ok();
        if cumple {
            let desde = *u.desde.entry(tipo.to_string()).or_insert(ahora);
            // El primer fallo ya cuenta desde la última vez que respondió.
            let desde = if tipo == "sin_respuesta" { u.ultimo_ok.map_or(desde, |o| o.min(desde)) } else { desde };
            if abierto.is_none() && ahora - desde >= r.minutos * 60 {
                abrir(e, id, &u.nombre, tipo, valor, r.umbral, u.error.as_deref());
            }
        } else {
            u.desde.remove(tipo);
            // Si no se pudo medir (equipo caído), los demás avisos siguen como estaban.
            if let (Some(a), true) = (abierto, valor.is_some() || !r.activa) {
                cerrar(e, a, &u.nombre, tipo, valor);
            }
        }
    }
}

fn nombre_tipo(tipo: &str) -> (&'static str, &'static str) {
    TIPOS.iter().find(|t| t.0 == tipo).map(|t| (t.4, t.3)).unwrap_or(("", ""))
}

fn abrir(e: &Estado, id: i64, equipo: &str, tipo: &str, valor: Option<f64>, umbral: f64, causa: Option<&str>) {
    let (nombre, unidad) = nombre_tipo(tipo);
    let texto = if tipo == "sin_respuesta" {
        format!("{equipo} dejó de responder{}", causa.map(|c| format!(" ({c})")).unwrap_or_default())
    } else {
        format!("{equipo}: {nombre} en {:.0}{unidad} (aviso a partir de {umbral:.0}{unidad})", valor.unwrap_or(0.0))
    };
    let _ = e.0.datos.c().execute(
        "INSERT INTO avisos (equipo,equipo_nombre,tipo,valor,umbral,empezo,texto) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![id, equipo, tipo, valor, umbral, crate::datos::ahora(), texto],
    );
    crate::bitacora::anotar(e, "aviso", &format!("Aviso: {texto}"), json!({ "equipo": id }));
    crate::telegram::avisar_admins(e, &format!("Aviso: {texto}"));
}

fn cerrar(e: &Estado, aviso: i64, equipo: &str, tipo: &str, valor: Option<f64>) {
    let _ = e.0.datos.c().execute("UPDATE avisos SET termino=?1 WHERE id=?2", params![crate::datos::ahora(), aviso]);
    let (nombre, unidad) = nombre_tipo(tipo);
    let texto = if tipo == "sin_respuesta" { format!("{equipo} vuelve a responder") } else { format!("{equipo}: {nombre} ya está bien ({:.0}{unidad})", valor.unwrap_or(0.0)) };
    crate::bitacora::anotar(e, "aviso", &format!("Se recuperó: {texto}"), Value::Null);
    crate::telegram::avisar_admins(e, &format!("Se recuperó: {texto}"));
}

/// Avisos que no salen de una regla de métricas (SMART, Docker…): `tipo` único por equipo (p. ej. «smart:WD-123»).
/// Abre si `activo` y no estaba abierto; cierra si no `activo` y lo estaba. Devuelve si cambió.
pub(crate) fn aviso_externo(e: &Estado, equipo: i64, equipo_nombre: &str, tipo: &str, activo: bool, texto: &str, al_cerrar: &str) -> bool {
    let abierto: Option<i64> = e.0.datos.c().query_row("SELECT id FROM avisos WHERE equipo=?1 AND tipo=?2 AND termino IS NULL", params![equipo, tipo], |x| x.get(0)).ok();
    match (activo, abierto) {
        (true, None) => {
            let _ = e.0.datos.c().execute(
                "INSERT INTO avisos (equipo,equipo_nombre,tipo,empezo,texto) VALUES (?1,?2,?3,?4,?5)",
                params![equipo, equipo_nombre, tipo, crate::datos::ahora(), texto],
            );
            crate::bitacora::anotar(e, "aviso", &format!("Aviso: {texto}"), json!({ "equipo": equipo }));
            crate::telegram::avisar_admins(e, &format!("Aviso: {texto}"));
            true
        }
        (false, Some(a)) => {
            let _ = e.0.datos.c().execute("UPDATE avisos SET termino=?1 WHERE id=?2", params![crate::datos::ahora(), a]);
            crate::bitacora::anotar(e, "aviso", &format!("Se recuperó: {al_cerrar}"), json!({ "equipo": equipo }));
            crate::telegram::avisar_admins(e, &format!("Se recuperó: {al_cerrar}"));
            true
        }
        _ => false,
    }
}

/// Cierra sin avisar los avisos abiertos cuyo tipo empieza por `prefijo` (p. ej. un UPS que se quitó).
pub(crate) fn cerrar_por_prefijo(e: &Estado, equipo: i64, prefijo: &str) {
    let _ = e.0.datos.c().execute(
        "UPDATE avisos SET termino=?1 WHERE equipo=?2 AND termino IS NULL AND substr(tipo,1,length(?3))=?3",
        params![crate::datos::ahora(), equipo, prefijo],
    );
}

/// Un equipo que se quita: sus avisos abiertos se cierran (sin avisar) y su historial se borra.
pub(crate) fn olvidar(e: &Estado, id: i64) {
    let c = e.0.datos.c();
    let _ = c.execute("UPDATE avisos SET termino=?1 WHERE equipo=?2 AND termino IS NULL", params![crate::datos::ahora(), id]);
    let _ = c.execute("DELETE FROM metricas WHERE equipo=?1", [id]);
    let _ = c.execute("DELETE FROM avisos_reglas WHERE equipo=?1", [id]);
}

// ---------- API ----------

fn vista(id: i64, u: &Ultimo) -> Value {
    let m = u.muestra.as_ref();
    json!({
        "id": id, "nombre": u.nombre, "este_servidor": id == 0,
        "responde": u.error.is_none() && u.ultimo_ok.is_some(), "error": u.error, "medido": u.momento, "ultimo_ok": u.ultimo_ok,
        "cpu": m.and_then(|m| m.cpu), "nucleos": m.and_then(|m| m.nucleos), "carga": m.and_then(|m| m.carga), "temp": m.and_then(|m| m.temp),
        "ram": { "total": m.and_then(|m| m.ram_total), "usada": m.and_then(|m| m.ram_usada) },
        "encendido": m.and_then(|m| m.encendido),
        "red": { "rx_bps": u.rx_bps, "tx_bps": u.tx_bps },
        "bateria": m.and_then(|m| m.bateria).map(|(p, enchufado)| json!({ "porcentaje": p, "enchufado": enchufado })),
        "discos": m.map(|m| m.discos.iter().map(|d| json!({ "montaje": d.0, "tamano": d.1, "usado": d.2 })).collect::<Vec<_>>()).unwrap_or_default(),
    })
}

/// Si quien lee es una sesión de monitor (y no un administrador): los equipos que son monitores, para no mostrarlos.
fn solo_monitor(e: &Estado, h: &HeaderMap) -> Vec<i64> {
    if crate::monitor::monitor_actual(e, h).is_none() || crate::api::admin(e, h).is_ok() {
        return Vec::new();
    }
    let c = e.0.datos.c();
    let Ok(mut s) = c.prepare("SELECT id FROM equipos WHERE monitor=1") else { return Vec::new() };
    s.query_map([], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default()
}

pub async fn estado(State(e): State<Estado>, h: HeaderMap) -> R<Json<Value>> {
    // También un monitor (tablet o teléfono, solo lectura).
    crate::monitor::admin_o_monitor(&e, &h)?;
    let mut v: Vec<(i64, Value)> = con(&ULTIMOS, |u| u.iter().map(|(id, x)| (*id, vista(*id, x))).collect());
    // Los equipos recién vinculados aún sin medir también salen.
    for (id, nombre) in equipos(&e) {
        if !v.iter().any(|x| x.0 == id) {
            v.push((id, json!({ "id": id, "nombre": nombre, "este_servidor": id == 0, "responde": null, "medido": null, "discos": [] })));
        }
    }
    v.sort_by_key(|x| (x.0 != 0, x.1["nombre"].as_str().unwrap_or("").to_lowercase()));
    // En una tablet o teléfono que hace de monitor solo salen los equipos vigilados, no los propios monitores.
    let quitar = solo_monitor(&e, &h);
    v.retain(|x| !quitar.contains(&x.0));
    let abiertos: i64 = e
        .0
        .datos
        .c()
        .query_row("SELECT COUNT(*) FROM avisos WHERE termino IS NULL AND (?1=0 OR equipo NOT IN (SELECT id FROM equipos WHERE monitor=1))", [!quitar.is_empty() as i64], |r| r.get(0))
        .unwrap_or(0);
    Ok(Json(json!({ "cada": CADA.as_secs(), "avisos_abiertos": abiertos, "equipos": v.into_iter().map(|x| x.1).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
pub struct Rango {
    #[serde(default)]
    horas: Option<i64>,
}

/// Historial de un equipo: hasta 360 puntos (promedios; temperatura y disco, máximo).
pub async fn historial(State(e): State<Estado>, h: HeaderMap, Path(id): Path<i64>, Query(q): Query<Rango>) -> R<Json<Value>> {
    // También un monitor (tablet o teléfono, solo lectura).
    crate::monitor::admin_o_monitor(&e, &h)?;
    let horas = q.horas.unwrap_or(24).clamp(1, GUARDAR_DIAS * 24);
    let desde = crate::datos::ahora() - horas * 3600;
    let paso = ((horas * 3600) / 360).max(CADA.as_secs() as i64);
    let c = e.0.datos.c();
    let mut s = c
        .prepare(
            "SELECT (momento/?3)*?3 AS b, AVG(cpu), AVG(ram), MAX(temp), AVG(carga), MAX(disco), AVG(rx), AVG(tx)
             FROM metricas WHERE equipo=?1 AND momento>=?2 GROUP BY b ORDER BY b",
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudo leer el historial"))?;
    let r = |x: Option<f64>| x.map(|v| (v * 10.0).round() / 10.0);
    let puntos: Vec<Value> = s
        .query_map(params![id, desde, paso], |f| {
            Ok(json!([f.get::<_, i64>(0)?, r(f.get(1)?), r(f.get(2)?), r(f.get(3)?), r(f.get(4)?), r(f.get(5)?), f.get::<_, Option<f64>>(6)?.map(f64::round), f.get::<_, Option<f64>>(7)?.map(f64::round)]))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    Ok(Json(json!({ "equipo": id, "horas": horas, "paso": paso, "columnas": ["momento", "cpu", "ram", "temp", "carga", "disco", "rx_bps", "tx_bps"], "puntos": puntos })))
}

#[derive(Deserialize)]
pub struct FiltroAvisos {
    #[serde(default)]
    abiertos: Option<bool>,
    #[serde(default)]
    equipo: Option<i64>,
    #[serde(default)]
    limite: Option<i64>,
    #[serde(default)]
    antes: Option<i64>,
}

pub async fn avisos(State(e): State<Estado>, h: HeaderMap, Query(q): Query<FiltroAvisos>) -> R<Json<Value>> {
    // También un monitor (tablet o teléfono, solo lectura).
    crate::monitor::admin_o_monitor(&e, &h)?;
    let c = e.0.datos.c();
    let mut s = c
        .prepare(
            "SELECT id,equipo,equipo_nombre,tipo,valor,umbral,empezo,termino,texto FROM avisos
             WHERE (?1=0 OR termino IS NULL) AND (?2 IS NULL OR equipo=?2) AND (?3 IS NULL OR id<?3) ORDER BY id DESC LIMIT ?4",
        )
        .map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron leer los avisos"))?;
    let v: Vec<Value> = s
        .query_map(params![q.abiertos.unwrap_or(false) as i64, q.equipo, q.antes, q.limite.unwrap_or(50).clamp(1, 200)], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "equipo": { "id": r.get::<_, i64>(1)?, "nombre": r.get::<_, String>(2)? }, "tipo": r.get::<_, String>(3)?,
                "valor": r.get::<_, Option<f64>>(4)?, "umbral": r.get::<_, Option<f64>>(5)?, "empezo": r.get::<_, i64>(6)?, "termino": r.get::<_, Option<i64>>(7)?,
                "texto": r.get::<_, String>(8)?,
            }))
        })
        .map(|f| f.filter_map(Result::ok).collect())
        .unwrap_or_default();
    drop(s);
    drop(c);
    let quitar = solo_monitor(&e, &h);
    let v: Vec<Value> = v.into_iter().filter(|a| !a["equipo"]["id"].as_i64().is_some_and(|id| quitar.contains(&id))).collect();
    Ok(Json(json!({ "avisos": v })))
}

#[derive(Deserialize)]
pub struct QueEquipo {
    #[serde(default)]
    equipo: Option<i64>,
}

/// Reglas para todos (sin `equipo`) o las de un equipo (con lo que hereda marcado).
pub async fn reglas(State(e): State<Estado>, h: HeaderMap, Query(q): Query<QueEquipo>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let eq = q.equipo.unwrap_or(TODOS);
    let propias: Vec<String> = {
        let c = e.0.datos.c();
        let mut s = c.prepare("SELECT tipo FROM avisos_reglas WHERE equipo=?1").map_err(|_| error(StatusCode::INTERNAL_SERVER_ERROR, "No se pudieron leer las reglas"))?;
        let v = s.query_map([eq], |r| r.get(0)).map(|f| f.filter_map(Result::ok).collect()).unwrap_or_default();
        v
    };
    let v: Vec<Value> = TIPOS
        .iter()
        .map(|t| {
            let r = regla(&e, eq, t.0);
            json!({ "tipo": t.0, "nombre": t.4, "unidad": t.3, "umbral": r.umbral, "minutos": r.minutos, "activa": r.activa,
                    "propia": eq == TODOS || propias.iter().any(|p| p == t.0), "por_defecto": { "umbral": t.1, "minutos": t.2 } })
        })
        .collect();
    Ok(Json(json!({ "equipo": q.equipo, "reglas": v })))
}

#[derive(Deserialize)]
pub struct NuevaRegla {
    #[serde(default)]
    equipo: Option<i64>,
    tipo: String,
    #[serde(default)]
    umbral: Option<f64>,
    #[serde(default)]
    minutos: Option<i64>,
    #[serde(default)]
    activa: Option<bool>,
    /// Con `equipo`: volver a usar la regla para todos.
    #[serde(default)]
    heredar: bool,
}

pub async fn poner_regla(State(e): State<Estado>, h: HeaderMap, Json(p): Json<NuevaRegla>) -> R<Json<Value>> {
    admin(&e, &h)?;
    let Some(t) = TIPOS.iter().find(|t| t.0 == p.tipo) else {
        return Err(error(StatusCode::BAD_REQUEST, "Tipo de aviso desconocido (cpu, ram, temp, disco o sin_respuesta)"));
    };
    let eq = p.equipo.unwrap_or(TODOS);
    if eq != TODOS && !equipos(&e).iter().any(|x| x.0 == eq) {
        return Err(error(StatusCode::NOT_FOUND, "Ese equipo no existe"));
    }
    if p.heredar && eq != TODOS {
        let _ = e.0.datos.c().execute("DELETE FROM avisos_reglas WHERE equipo=?1 AND tipo=?2", params![eq, t.0]);
    } else {
        let actual = regla(&e, eq, t.0);
        let umbral = p.umbral.unwrap_or(actual.umbral);
        let minutos = p.minutos.unwrap_or(actual.minutos);
        let valido = match t.0 {
            "cpu" | "ram" | "disco" => (1.0..=100.0).contains(&umbral),
            "temp" => (30.0..=120.0).contains(&umbral),
            _ => true,
        };
        if !valido || !(0..=1440).contains(&minutos) {
            return Err(error(StatusCode::BAD_REQUEST, "Umbral o minutos fuera de rango (%: 1–100, °C: 30–120, minutos: 0–1440)"));
        }
        let _ = e.0.datos.c().execute(
            "INSERT INTO avisos_reglas (equipo,tipo,umbral,minutos,activa) VALUES (?1,?2,?3,?4,?5)
             ON CONFLICT(equipo,tipo) DO UPDATE SET umbral=excluded.umbral, minutos=excluded.minutos, activa=excluded.activa",
            params![eq, t.0, umbral, minutos, p.activa.unwrap_or(actual.activa) as i64],
        );
    }
    reglas(State(e), h, Query(QueEquipo { equipo: p.equipo })).await
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn bateria_android() {
        let m = analizar("nucleos 8\nmem MemTotal: 11000000\nmem MemAvailable: 4000000\ntemp 31000\nbateria 87 1\ndisco 256000000000 90000000000 /data\n");
        assert_eq!(m.bateria, Some((87, true)));
        assert_eq!(m.temp, Some(31.0));
        assert_eq!(analizar("bateria 40 0\n").bateria, Some((40, false)));
        assert_eq!(analizar("bateria 140 0\n").bateria, None);
    }

    #[test]
    fn analiza_la_salida() {
        let t = "cpu 1000 800 1400 1000\nnucleos 4\nmem MemTotal: 8000000\nmem MemAvailable: 2000000\ncarga 0.52\nencendido 3600.12\n\
                 temp 45000\ntemp 61500\ntemp 0\ntemp 200000\nred 1000 2000\ndisco 100 25 /\ndisco 1000 900 /mnt/mis datos\nmac 84:47:09:04:bc:9f 192.168.0.115/24\nbasura\n";
        let m = analizar(t);
        assert_eq!(m.cpu, Some(50.0));
        assert_eq!(m.nucleos, Some(4));
        assert_eq!(m.ram_total, Some(8_192_000_000));
        assert_eq!(m.ram_pct().map(|x| x.round()), Some(75.0));
        assert_eq!(m.temp, Some(61.5));
        assert_eq!((m.rx, m.tx), (Some(1000), Some(2000)));
        assert_eq!(m.discos[1].0, "/mnt/mis datos");
        assert_eq!(m.disco_pct(), Some(90.0));
        assert_eq!((m.mac.as_deref(), m.cidr.as_deref()), (Some("84:47:09:04:bc:9f"), Some("192.168.0.115/24")));
        assert_eq!(analizar("").cpu, None);
    }
}
