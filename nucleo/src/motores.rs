//! Encargo 63 (contrato en PLAN-FASE7 §63): más agentes en la sala, además de Claude Code.
//!
//! Cada motor dice cómo es su turno sin pantalla, cómo se lee su JSON por líneas y cómo se vincula su cuenta sin
//! terminal. `agentes.rs` le pasa el turno al motor si el tipo es uno de estos; Claude y el agente de prueba siguen
//! como estaban.
//!
//! - **Gemini CLI** (`@google/gemini-cli`): `gemini -p … --output-format stream-json --approval-mode yolo [--resume id]`.
//!   Cuenta: clave de Google AI Studio (`GEMINI_API_KEY`) o cuenta de Google (enlace y código, `NO_BROWSER=true`).
//! - **Codex** (`@openai/codex`): `codex exec [resume id] --json --dangerously-bypass-approvals-and-sandbox …`.
//!   Cuenta: clave de API (`CODEX_API_KEY`, solo para `codex exec`) o cuenta de ChatGPT (`codex login --device-auth`).
//!
//! - **OpenCode** (`opencode-ai`, 63b): `opencode run --format json --auto -m <proveedor/modelo> [-s id] …`. Sin cuenta
//!   propia: la persona elige un proveedor (Anthropic, OpenAI, Google u OpenRouter) con su clave y el modelo.
//!   (La IA local del 64 llega cuando esté unido el #70.)
//!
//! - **Antigravity** (CLI `agy` de Google, 63c): `agy -p … --output-format stream-json --dangerously-skip-permissions
//!   [--conversation id]`. Cuenta: clave de Google AI Studio (`GEMINI_API_KEY` y `"modelProvider": "gemini"` en sus
//!   ajustes) o la cuenta de suscripción (`agy login --no-browser`: enlace y código que se pega de vuelta). Google no
//!   ha aclarado si permite la suscripción desde programas como Crewdeck: la web lo avisa (decisión del proyecto: las dos,
//!   con el aviso). `agy` guarda la cuenta en el llavero del sistema; en el contenedor va en un gnome-keyring propio
//!   (`agy-llavero`, en la imagen).
//!
//! - **Muse Code** (CLI `muse` de Meta, 2027-01-02): `muse exec --json --yolo --contributor-mode off [--session-id id] …`.
//!   Cuenta: clave de la Meta Model API (`META_API_KEY`) o cuenta de Meta (`muse login`: enlace y código que se confirma
//!   allí, como Codex). Su JSON por líneas lleva `payload_type` (ver `leer_muse`); probado con su proveedor `echo`, sin
//!   cuenta. Lee las reglas de `AGENTS.md` del proyecto y, como contexto personal, `~/.claude/CLAUDE.md`.
//!
//! Modo automático dentro del contenedor (decisión del proyecto, 2026-12-21): el límite es el contenedor, y las aprobaciones
//! de Crewdeck (VMs, `crewdeck-ssh`) se siguen pidiendo en la sala. Las claves se leen de un archivo 600 dentro del
//! contenedor y solo pasan por variable de entorno a esa orden: nunca en argumentos, base de datos ni registro.

use serde_json::{json, Value};

/// Archivo de la clave de API (el mismo que el token de Claude), en la cuenta del agente dentro de la bóveda.
pub(crate) const ARCHIVO_CLAVE: &str = crate::agentes::ARCHIVO_TOKEN;

pub(crate) struct Motor {
    pub tipo: &'static str,
    pub nombre: &'static str,
    /// Dónde lee sus instrucciones.
    pub reglas: &'static str,
    /// Credenciales de la cuenta (inicio de sesión con enlace), si no es una clave.
    pub credenciales: &'static str,
    /// Dónde se saca la clave de API (se enseña en el formulario).
    pub donde_clave: &'static str,
    /// Cómo se llama la cuenta para la persona.
    pub cuenta: &'static str,
    /// La cuenta usa enlace + código que se pega de vuelta (Gemini) o enlace + código que se escribe allí (Codex).
    pub pegar_codigo: bool,
    /// Otros archivos que se borran al desvincular (además de la clave y `credenciales`).
    pub borrar: &'static [&'static str],
}

pub(crate) const MOTORES: &[Motor] = &[
    Motor {
        tipo: "gemini",
        nombre: "Gemini CLI",
        reglas: "/home/agente/.gemini/GEMINI.md",
        credenciales: "/home/agente/.gemini/oauth_creds.json",
        donde_clave: "https://aistudio.google.com/apikey",
        cuenta: "cuenta de Google",
        pegar_codigo: true,
        borrar: &[],
    },
    Motor {
        tipo: "codex",
        nombre: "Codex (ChatGPT)",
        reglas: "/home/agente/.codex/AGENTS.md",
        credenciales: "/home/agente/.codex/auth.json",
        donde_clave: "https://platform.openai.com/api-keys",
        cuenta: "cuenta de ChatGPT",
        pegar_codigo: false,
        borrar: &[],
    },
    Motor {
        tipo: "opencode",
        nombre: "OpenCode",
        reglas: "/home/agente/.config/opencode/AGENTS.md",
        // Sin cuenta propia: queda vinculado cuando hay modelo elegido (y su clave, que se prueba antes).
        credenciales: ARCHIVO_MODELO,
        donde_clave: "",
        cuenta: "proveedor",
        pegar_codigo: false,
        borrar: &[ARCHIVO_PROVEEDOR],
    },
    Motor {
        tipo: "antigravity",
        nombre: "Antigravity",
        reglas: "/home/agente/.gemini/AGENTS.md",
        // `agy` guarda la cuenta en el llavero: esta marca la deja la orden de inicio de sesión al terminar bien.
        credenciales: "/home/agente/.crewdeck-cuenta/cuenta-agy",
        donde_clave: "https://aistudio.google.com/app/api-keys",
        cuenta: "cuenta de Google (suscripción de Antigravity)",
        pegar_codigo: true,
        borrar: &["/home/agente/.local/share/keyrings/login.keyring", "/home/agente/.local/share/keyrings/crewdeck.keyring"],
    },
    Motor {
        tipo: "muse",
        nombre: "Muse Code (Meta)",
        // Muse lee `~/.claude/CLAUDE.md` como contexto personal (además del AGENTS.md del proyecto).
        reglas: "/home/agente/.claude/CLAUDE.md",
        credenciales: "/home/agente/.config/muse/auth.json",
        donde_clave: "https://dev.meta.ai",
        cuenta: "cuenta de Meta",
        pegar_codigo: false,
        borrar: &[],
    },
];

/// Claude Code con otro servidor que habla la API de Anthropic (2027-01-02), con la misma imagen y el mismo turno que
/// el agente Claude: **DeepSeek Claude Code** (su clave en el archivo de la clave; DeepSeek traduce solo los nombres
/// `claude-*` a sus modelos) e **IA local Claude Code** (un Ollama 0.14 o posterior: la dirección y el modelo los escribe
/// Crewdeck al vincular, sin clave). Cambia solo el entorno de la orden `claude`.
pub(crate) const ARCHIVO_BASE: &str = "/home/agente/.crewdeck-cuenta/base";
pub(crate) const BASE_DEEPSEEK_ANTHROPIC: &str = "https://api.deepseek.com/anthropic";
/// Contexto del modelo local para Claude Code (Ollama pide 64k o más: solo sus instrucciones y herramientas ya son ~20k).
pub(crate) const CONTEXTO_CLAUDE_LOCAL: u64 = 65536;

pub(crate) fn es_claude(tipo: &str) -> bool {
    matches!(tipo, "claude" | "deepseek" | "claude-local")
}

/// Las variables de la orden `claude` según el tipo (van delante de `exec claude` o tras `export`).
pub(crate) fn credenciales_claude(tipo: &str) -> String {
    let t = ARCHIVO_CLAVE;
    match tipo {
        "deepseek" => format!(
            "ANTHROPIC_BASE_URL={BASE_DEEPSEEK_ANTHROPIC} ANTHROPIC_AUTH_TOKEN=\"$(cat {t} 2>/dev/null)\" ANTHROPIC_API_KEY= ANTHROPIC_MODEL=deepseek-flash \
             ANTHROPIC_DEFAULT_HAIKU_MODEL=deepseek-flash CLAUDE_CODE_SUBAGENT_MODEL=deepseek-flash CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 API_TIMEOUT_MS=600000"
        ),
        "claude-local" => {
            let m = format!("\"$(cat {ARCHIVO_MODELO} 2>/dev/null)\"");
            format!(
                "ANTHROPIC_BASE_URL=\"$(cat {ARCHIVO_BASE} 2>/dev/null)\" ANTHROPIC_AUTH_TOKEN=ollama ANTHROPIC_API_KEY= ANTHROPIC_MODEL={m} ANTHROPIC_DEFAULT_OPUS_MODEL={m} \
                 ANTHROPIC_DEFAULT_SONNET_MODEL={m} ANTHROPIC_DEFAULT_HAIKU_MODEL={m} CLAUDE_CODE_SUBAGENT_MODEL={m} CLAUDE_CODE_AUTO_COMPACT_WINDOW={} \
                 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 API_TIMEOUT_MS=1800000",
                CONTEXTO_CLAUDE_LOCAL * 7 / 8
            )
        }
        _ => format!("CLAUDE_CODE_OAUTH_TOKEN=\"$(cat {t} 2>/dev/null)\""),
    }
}

/// Ajustes de Antigravity (`~/.gemini/antigravity-cli/settings.json`).
pub(crate) const AJUSTES_AGY: &str = "/home/agente/.gemini/antigravity-cli/settings.json";

/// OpenCode: el proveedor elegido y «proveedor/modelo» (los escribe el núcleo al vincular).
pub(crate) const ARCHIVO_PROVEEDOR: &str = "/home/agente/.crewdeck-cuenta/proveedor";
pub(crate) const ARCHIVO_MODELO: &str = "/home/agente/.crewdeck-cuenta/modelo";
/// OpenCode con la IA local de Crewdeck: su configuración con el proveedor «crewdeck» (Ollama, API compatible con OpenAI).
pub(crate) const ARCHIVO_OPENCODE: &str = "/home/agente/.config/opencode/opencode.json";
pub(crate) const PROVEEDOR_IA_LOCAL: &str = "ia_local";

/// La configuración de OpenCode para un Ollama: `base` es la dirección vista desde el contenedor del agente.
pub(crate) fn opencode_ia_local(base: &str, modelo: &str) -> String {
    opencode_compatible("crewdeck", "IA local de Crewdeck", &format!("{}/v1", base.trim_end_matches('/')), modelo, None)
}

/// Meta (Muse): no es un proveedor de OpenCode; va como uno «compatible con OpenAI» apuntando a la Meta Model API.
pub(crate) const BASE_META: &str = "https://api.meta.ai/v1";
pub(crate) fn opencode_meta(modelo: &str) -> String {
    let m = modelo.strip_prefix("meta/").unwrap_or(modelo);
    opencode_compatible("meta", "Meta (Muse)", BASE_META, m, Some("{env:META_API_KEY}"))
}

/// opencode.json con un proveedor compatible con OpenAI (`clave_env`: la clave sale de una variable, nunca escrita).
fn opencode_compatible(id: &str, nombre: &str, base_v1: &str, modelo: &str, clave_env: Option<&str>) -> String {
    let mut modelos = serde_json::Map::new();
    modelos.insert(modelo.to_string(), serde_json::json!({ "name": modelo }));
    let mut opciones = serde_json::json!({ "baseURL": base_v1 });
    if let Some(k) = clave_env { opciones["apiKey"] = serde_json::json!(k); }
    let mut prov = serde_json::Map::new();
    prov.insert(id.to_string(), serde_json::json!({ "npm": "@ai-sdk/openai-compatible", "name": nombre, "options": opciones, "models": modelos }));
    serde_json::to_string_pretty(&serde_json::json!({ "$schema": "https://opencode.ai/config.json", "provider": prov })).unwrap_or_default()
}

pub(crate) struct Proveedor {
    pub id: &'static str,
    pub nombre: &'static str,
    /// Cómo empieza su clave.
    pub prefijo: &'static str,
    pub donde_clave: &'static str,
    /// Un modelo de ejemplo (la persona escribe el que quiera; se prueba antes de guardar).
    pub ejemplo: &'static str,
    /// Modelos habituales para el desplegable (se puede escribir otro).
    pub modelos: &'static [&'static str],
}

/// Proveedores de OpenCode con clave (lista cerrada: la variable de entorno de cada uno está fija en el guion).
pub(crate) const PROVEEDORES: &[Proveedor] = &[
    Proveedor { id: "anthropic", nombre: "Anthropic (Claude)", prefijo: "sk-ant-", donde_clave: "https://console.anthropic.com/settings/keys", ejemplo: "claude-sonnet-5-5", modelos: &["claude-sonnet-5-5", "claude-opus-5-5", "claude-haiku-5-5", "claude-fable-5-2"] },
    Proveedor { id: "openai", nombre: "OpenAI", prefijo: "sk-", donde_clave: "https://platform.openai.com/api-keys", ejemplo: "gpt-5", modelos: &["gpt-5", "gpt-5-mini", "gpt-5-codex"] },
    Proveedor { id: "google", nombre: "Google (Gemini)", prefijo: "AIza", donde_clave: "https://aistudio.google.com/apikey", ejemplo: "gemini-2.5-pro", modelos: &["gemini-2.5-pro", "gemini-2.5-flash"] },
    Proveedor { id: "openrouter", nombre: "OpenRouter", prefijo: "sk-or-", donde_clave: "https://openrouter.ai/keys", ejemplo: "anthropic/claude-sonnet-5-5", modelos: &["anthropic/claude-sonnet-5-5", "openai/gpt-5", "google/gemini-2.5-pro", "deepseek/deepseek-flash", "deepseek/deepseek-v4-pro"] },
    Proveedor { id: "deepseek", nombre: "DeepSeek", prefijo: "sk-", donde_clave: "https://platform.deepseek.com/api_keys", ejemplo: "deepseek-flash", modelos: &["deepseek-flash", "deepseek-v4-pro"] },
    // Meta Model API (Muse): vista previa solo en EE. UU. al añadirlo (2027-01-02); su clave no tiene un comienzo fijo conocido.
    Proveedor { id: "meta", nombre: "Meta (Muse)", prefijo: "", donde_clave: "https://dev.meta.ai", ejemplo: "muse-spark-1.1", modelos: &["muse-spark-1.2", "muse-spark-1.1"] },
];

pub(crate) fn proveedor(id: &str) -> Option<&'static Proveedor> {
    PROVEEDORES.iter().find(|p| p.id == id)
}

/// El modelo que escribe la persona: letras, números y `. _ : / @ -`, sin empezar por guion ni barra.
pub(crate) fn modelo_valido(m: &str) -> bool {
    (1..=100).contains(&m.len()) && !m.starts_with(['-', '/']) && !m.contains("..") && m.chars().all(|c| c.is_ascii_alphanumeric() || "._:/@-".contains(c))
}

/// «proveedor/modelo» para `-m` (sin repetir el proveedor si ya lo escribió).
pub(crate) fn modelo_completo(prov: &str, m: &str) -> String {
    let m = m.trim();
    match m.strip_prefix(prov).and_then(|r| r.strip_prefix('/')) {
        Some(r) if !r.is_empty() => format!("{prov}/{r}"),
        _ => format!("{prov}/{m}"),
    }
}

pub(crate) fn de(tipo: &str) -> Option<&'static Motor> {
    MOTORES.iter().find(|m| m.tipo == tipo)
}

/// ¿Parece una clave de API de ese servicio? (Formato, sin espacios; se comprueba de verdad con un turno mínimo.)
pub(crate) fn clave_valida(tipo: &str, k: &str) -> bool {
    let ok = (20..=400).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    ok && match tipo {
        "gemini" | "antigravity" => k.starts_with("AIza"),
        "codex" => k.starts_with("sk-"),
        _ => false,
    } || (tipo == "muse" && clave_libre(k))
}

/// Clave sin un comienzo conocido (Meta): caracteres visibles sin comillas, `$`, acento grave ni barra invertida.
fn clave_libre(k: &str) -> bool {
    (20..=400).contains(&k.len()) && k.chars().all(|c| c.is_ascii_graphic() && !"\"'`$\\".contains(c))
}

/// La clave de un proveedor de OpenCode (la de OpenAI no puede ser de Anthropic ni de OpenRouter).
pub(crate) fn clave_de_proveedor(prov: &str, k: &str) -> bool {
    let Some(p) = proveedor(prov) else { return false };
    if p.prefijo.is_empty() {
        // Sin formato conocido: cualquier clave de caracteres visibles (sin comillas ni $ `\\), y se prueba con un turno.
        return clave_libre(k);
    }
    let ok = (20..=400).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    ok && k.starts_with(p.prefijo) && !(prov == "openai" && (k.starts_with("sk-ant-") || k.starts_with("sk-or-")))
}

// ---------------------------------------------------------------------------------------------
// Modelo y esfuerzo elegidos por agente (pedido del proyecto, 25-dic)
// ---------------------------------------------------------------------------------------------

/// Sugerencias de modelo por motor (alias que entiende el propio CLI; se puede escribir otro nombre).
pub(crate) const MODELOS: &[(&str, &[&str])] = &[
    ("claude", &["fable", "opus", "sonnet", "haiku"]),
    ("gemini", &["auto", "pro", "flash", "flash-lite"]),
    ("codex", &[]),
    ("antigravity", &[]),
    ("muse", &["muse-spark-1.3", "muse-spark-1.2", "muse-wonder-1.0", "muse-ember-1.1"]),
    ("deepseek", &["deepseek-flash", "deepseek-v4-pro"]),
];

/// Niveles de esfuerzo que acepta cada CLI (vacío: no tiene).
pub(crate) const ESFUERZOS: &[(&str, &[&str])] = &[
    ("claude", &["low", "medium", "high", "xhigh", "max"]),
    ("codex", &["minimal", "low", "medium", "high", "xhigh"]),
    ("antigravity", &["none", "low", "medium", "high", "xhigh", "max"]),
    ("muse", &["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"]),
    ("deepseek", &["low", "medium", "high", "xhigh", "max"]),
];

/// Tamaño de contexto (pedido del proyecto, 26-dic): como en la Sala de chat, un tope a partir del cual el CLI resume
/// la conversación solo y sigue en la misma sesión. Sin tope, la sesión crecía hasta la ventana entera del modelo y cada
/// paso volvía a leerla toda (el consumo se disparaba). En la IA local es la memoria del modelo (`num_ctx` de Ollama).
pub(crate) const CONTEXTOS: &[(&str, &[&str])] = &[("claude", &["100k", "150k", "200k"]), ("codex", &["100k", "150k", "200k"]), ("ollama", &["8k", "16k", "32k"])];

/// El tope normal (el de la Sala de chat). La IA local, sin elegir, usa el de su Ollama (8192).
pub(crate) const CONTEXTO_NORMAL: &str = "150k";

pub(crate) fn contextos_de(tipo: &str) -> &'static [&'static str] {
    CONTEXTOS.iter().find(|x| x.0 == tipo).map(|x| x.1).unwrap_or(&[])
}

/// El valor que vale para un tipo: el elegido si existe para ese motor; si no, el normal (o ninguno).
pub(crate) fn contexto_o_normal(tipo: &str, elegido: &str) -> &'static str {
    let l = contextos_de(tipo);
    l.iter().find(|x| **x == elegido).copied().unwrap_or(if l.contains(&CONTEXTO_NORMAL) { CONTEXTO_NORMAL } else { "" })
}

/// «150k» → 150 000 (0 si no es un valor de la lista).
pub(crate) fn contexto_tokens(v: &str) -> u64 {
    if !CONTEXTOS.iter().any(|x| x.1.contains(&v)) {
        return 0;
    }
    v.strip_suffix('k').and_then(|n| n.parse::<u64>().ok()).map(|n| n * 1000).unwrap_or(0)
}

/// Lo que se añade a la orden para el tope de contexto (con espacio delante; vacío sin tope).
pub(crate) fn args_contexto(tipo: &str, tokens: u64) -> String {
    if tokens == 0 {
        return String::new();
    }
    match tipo {
        "claude" => format!(" --settings '{{\"autoCompactWindow\":{tokens}}}'"),
        "codex" => format!(" -c model_auto_compact_token_limit={tokens}"),
        _ => String::new(),
    }
}

pub(crate) fn modelos_de(tipo: &str) -> Option<&'static [&'static str]> {
    MODELOS.iter().find(|x| x.0 == tipo).map(|x| x.1)
}

pub(crate) fn esfuerzos_de(tipo: &str) -> &'static [&'static str] {
    ESFUERZOS.iter().find(|x| x.0 == tipo).map(|x| x.1).unwrap_or(&[])
}

/// Un agente de Antigravity (`agy agents`): letras, números y . _ - (como el chat UI de Antigravity).
pub(crate) fn agente_valido(a: &str) -> bool {
    !a.is_empty() && a.len() <= 64 && !a.starts_with('-') && a.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// `agy models`: una línea por modelo, «id<tab>Nombre» (el esfuerzo va en el id: -low, -medium, -high, -xhigh).
pub(crate) fn leer_modelos_agy(salida: &str) -> Vec<serde_json::Value> {
    let mut v = vec![];
    for l in salida.lines().map(str::trim) {
        if l.is_empty() || l.contains("Fetching available models") {
            continue;
        }
        let mut p = l.splitn(2, char::is_whitespace);
        let (id, nombre) = (p.next().unwrap_or(""), p.next().unwrap_or("").trim());
        if modelo_valido(id) && !v.iter().any(|x: &serde_json::Value| x["id"] == id) && v.len() < 60 {
            v.push(serde_json::json!({ "id": id, "nombre": if nombre.is_empty() { id } else { nombre } }));
        }
    }
    v
}

/// `agy agents`: «id  descripción» por línea (sin las de encabezado ni «No agents…»).
pub(crate) fn leer_agentes_agy(salida: &str) -> Vec<serde_json::Value> {
    let mut v = vec![];
    for l in salida.lines().map(str::trim) {
        let bajo = l.to_lowercase();
        if l.is_empty() || bajo.starts_with("available") || bajo.starts_with("no ") || bajo.starts_with("fetching") {
            continue;
        }
        let mut p = l.splitn(2, char::is_whitespace);
        let (id, nombre) = (p.next().unwrap_or(""), p.next().unwrap_or("").trim());
        if agente_valido(id) && !v.iter().any(|x: &serde_json::Value| x["id"] == id) && v.len() < 40 {
            v.push(serde_json::json!({ "id": id, "nombre": if nombre.is_empty() { id } else { nombre } }));
        }
    }
    v
}

/// Los alias de Claude Code con su nombre para la lista.
pub(crate) const MODELOS_CLAUDE: &[(&str, &str)] = &[("fable", "Fable (el más capaz)"), ("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku (el más rápido)")];

/// Las opciones que se añaden a la orden del turno (con espacio delante; vacío si no se eligió nada válido).
pub(crate) fn args_eleccion_con(tipo: &str, modelo: &str, esfuerzo: &str, agente: &str) -> String {
    let mut s = args_eleccion(tipo, modelo, esfuerzo);
    if tipo == "antigravity" && agente_valido(agente) {
        s.push_str(&format!(" --agent {agente}"));
    }
    s
}

pub(crate) fn args_eleccion(tipo: &str, modelo: &str, esfuerzo: &str) -> String {
    let m = Some(modelo).filter(|m| modelos_de(tipo).is_some() && modelo_valido(m));
    let e = Some(esfuerzo).filter(|e| esfuerzos_de(tipo).contains(e));
    let mut s = String::new();
    match tipo {
        "claude" | "antigravity" | "deepseek" => {
            if let Some(m) = m {
                s.push_str(&format!(" --model {m}"));
            }
            if let Some(e) = e {
                s.push_str(&format!(" --effort {e}"));
            }
        }
        "codex" => {
            if let Some(m) = m {
                s.push_str(&format!(" -m {m}"));
            }
            if let Some(e) = e {
                s.push_str(&format!(" -c model_reasoning_effort={e}"));
            }
        }
        "gemini" => {
            if let Some(m) = m {
                s.push_str(&format!(" -m {m}"));
            }
        }
        "muse" => {
            if let Some(m) = m {
                s.push_str(&format!(" --model {m}"));
            }
            if let Some(e) = e {
                s.push_str(&format!(" --reasoning-effort {e}"));
            }
        }
        _ => {}
    }
    s
}

/// La orden del turno con el modelo y el esfuerzo elegidos. En Codex van justo tras `codex exec` (antes de `resume`);
/// en los demás, al final.
pub(crate) fn guion_con(tipo: &str, sesion: Option<&str>, modelo: &str, esfuerzo: &str, agente: &str, contexto: u64) -> Option<String> {
    let g = guion(tipo, sesion)?;
    let a = args_eleccion_con(tipo, modelo, esfuerzo, agente) + &args_contexto(tipo, contexto);
    if a.is_empty() {
        return Some(g);
    }
    Some(match tipo {
        "codex" => g.replacen("exec codex exec", &format!("exec codex exec{a}"), 1),
        // Las opciones antes del texto del turno.
        "muse" => g.replacen("exec muse exec", &format!("exec muse exec{a}"), 1),
        _ => format!("{g}{a}"),
    })
}

/// Sesión que se puede pasar a `--resume` (lo que devolvió el propio CLI).
fn sesion_valida(s: &str) -> bool {
    !s.is_empty() && s.len() < 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// La orden del turno (el texto llega como `$1`, nunca dentro del guion).
/// El CLI de cada motor en modo interactivo, para el «modo terminal» del chat (como en el panel de casa), con el mismo
/// modelo, esfuerzo y agente elegidos para la sala.
pub(crate) fn guion_terminal(tipo: &str, modelo: &str, esfuerzo: &str, agente: &str, contexto: u64) -> Option<String> {
    let a = args_eleccion_con(tipo, modelo, esfuerzo, agente) + &args_contexto(tipo, contexto);
    let clave = |var: &str| format!("K=\"$(cat {ARCHIVO_CLAVE} 2>/dev/null)\"; [ -n \"$K\" ] && export {var}=\"$K\"; unset K; ");
    Some(match tipo {
        t if es_claude(t) => format!("umask 002; export {}; exec claude --permission-mode bypassPermissions $([ -d /memoria ] && echo --add-dir /memoria){a}", credenciales_claude(tipo)),
        "gemini" => format!("umask 002; {}exec gemini --approval-mode yolo{a}", clave("GEMINI_API_KEY")),
        "codex" => format!("umask 002; {}exec codex --dangerously-bypass-approvals-and-sandbox{a}", clave("CODEX_API_KEY")),
        "antigravity" => format!("umask 002; {}exec agy-llavero --dangerously-skip-permissions{a}", clave("GEMINI_API_KEY")),
        "muse" => format!("umask 002; {}exec muse --yolo --contributor-mode off{a}", clave("META_API_KEY")),
        "opencode" => format!(
            "umask 002; K=\"$(cat {ARCHIVO_CLAVE} 2>/dev/null)\"; P=\"$(cat {ARCHIVO_PROVEEDOR} 2>/dev/null)\"; M=\"$(cat {ARCHIVO_MODELO} 2>/dev/null)\"; \
             case \"$P\" in anthropic) export ANTHROPIC_API_KEY=\"$K\";; openai) export OPENAI_API_KEY=\"$K\";; google) export GOOGLE_GENERATIVE_AI_API_KEY=\"$K\";; openrouter) export OPENROUTER_API_KEY=\"$K\";; deepseek) export DEEPSEEK_API_KEY=\"$K\";; meta) export META_API_KEY=\"$K\";; esac; unset K; exec opencode -m \"$M\""
        ),
        _ => return None,
    })
}

pub(crate) fn guion(tipo: &str, sesion: Option<&str>) -> Option<String> {
    let s = sesion.filter(|s| sesion_valida(s));
    match tipo {
        // Con clave, GEMINI_API_KEY; sin ella, la cuenta de Google ya guardada (settings.json dice cuál).
        "gemini" => Some(format!(
            "umask 002; K=\"$(cat {ARCHIVO_CLAVE} 2>/dev/null)\"; [ -n \"$K\" ] && export GEMINI_API_KEY=\"$K\"; unset K; exec gemini -p \"$1\" --output-format stream-json --approval-mode yolo{}",
            s.map(|s| format!(" --resume {s}")).unwrap_or_default()
        )),
        "codex" => Some(format!(
            "umask 002; K=\"$(cat {ARCHIVO_CLAVE} 2>/dev/null)\"; [ -n \"$K\" ] && export CODEX_API_KEY=\"$K\"; unset K; exec codex exec{} --json --skip-git-repo-check --dangerously-bypass-approvals-and-sandbox \"$1\"",
            s.map(|s| format!(" resume {s}")).unwrap_or_default()
        )),
        // La variable de la clave sale de una lista fija según el proveedor; el modelo va entre comillas.
        "opencode" => Some(format!(
            "umask 002; K=\"$(cat {ARCHIVO_CLAVE} 2>/dev/null)\"; P=\"$(cat {ARCHIVO_PROVEEDOR} 2>/dev/null)\"; M=\"$(cat {ARCHIVO_MODELO} 2>/dev/null)\"; \
             case \"$P\" in anthropic) export ANTHROPIC_API_KEY=\"$K\";; openai) export OPENAI_API_KEY=\"$K\";; google) export GOOGLE_GENERATIVE_AI_API_KEY=\"$K\";; openrouter) export OPENROUTER_API_KEY=\"$K\";; deepseek) export DEEPSEEK_API_KEY=\"$K\";; meta) export META_API_KEY=\"$K\";; esac; unset K; \
             exec opencode run --format json --auto -m \"$M\"{} \"$1\"",
            s.map(|s| format!(" -s {s}")).unwrap_or_default()
        )),
        // agy-llavero: el CLI dentro de una sesión de D-Bus con el llavero del contenedor abierto (ver la imagen).
        "antigravity" => Some(format!(
            "umask 002; K=\"$(cat {ARCHIVO_CLAVE} 2>/dev/null)\"; [ -n \"$K\" ] && export GEMINI_API_KEY=\"$K\"; unset K; exec agy-llavero -p \"$1\" --output-format stream-json --dangerously-skip-permissions --print-timeout 15m{}",
            s.map(|s| format!(" --conversation {s}")).unwrap_or_default()
        )),
        // --yolo: sin aprobaciones ni el sandbox de Bubblewrap (no hay espacios de nombres en el contenedor; el límite
        // es el contenedor, como en los demás). Sin cuenta, el CLI lo dice por stderr y sale con 1.
        "muse" => Some(format!(
            "umask 002; K=\"$(cat {ARCHIVO_CLAVE} 2>/dev/null)\"; [ -n \"$K\" ] && export META_API_KEY=\"$K\"; unset K; exec muse exec --json --yolo --contributor-mode off --user-input-auto-resolve{} \"$1\"",
            s.map(|s| format!(" --session-id {s}")).unwrap_or_default()
        )),
        _ => None,
    }
}

/// Lo que se va sacando del JSON por líneas de un turno.
#[derive(Default, Debug)]
pub(crate) struct Lectura {
    pub texto: String,
    pub sesion: Option<String>,
    pub pasos: Vec<String>,
    pub error: Option<String>,
    pub terminado: bool,
    pub tokens: u64,
    /// Lo que dice el propio CLI que costó (OpenCode lo calcula con los precios del proveedor).
    pub coste: f64,
}

fn corto(s: &str, n: usize) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(n).collect()
}

/// Los pasos que empiezan con esta marca no son una herramienta: llevan la lista de tareas del agente (JSON).
pub(crate) const MARCA_TAREAS: &str = "\u{1}tareas:";

/// Lista de tareas del agente (TodoWrite de Claude, write_todos de Gemini, todo_list de Codex) → paso con la marca.
pub(crate) fn tareas(v: &Value) -> Option<String> {
    let t: Vec<Value> = v
        .as_array()?
        .iter()
        .take(50)
        .filter_map(|x| {
            let haciendo = x["status"] == "in_progress";
            let texto = x["activeForm"].as_str().filter(|_| haciendo).or(x["content"].as_str()).or(x["description"].as_str()).or(x["text"].as_str())?;
            let estado = match (x["status"].as_str(), x["completed"].as_bool()) {
                (Some("completed"), _) | (_, Some(true)) => "hecha",
                (Some("in_progress"), _) => "haciendo",
                (Some("cancelled"), _) => "cancelada",
                _ => "pendiente",
            };
            Some(json!({ "texto": corto(texto, 140), "estado": estado }))
        })
        .collect();
    (!t.is_empty()).then(|| format!("{MARCA_TAREAS}{}", Value::Array(t)))
}

/// Cómo queda un paso de tareas en el historial del mensaje («Lista de tareas: 2 de 5 hechas»).
pub(crate) fn resumen_tareas(p: &str) -> Option<String> {
    let l: Vec<Value> = serde_json::from_str(p.strip_prefix(MARCA_TAREAS)?).ok()?;
    let hechas = l.iter().filter(|x| x["estado"] == "hecha").count();
    Some(format!("Lista de tareas: {hechas} de {} hechas", l.len()))
}

/// Una línea legible para una herramienta («Shell: ls -la»).
fn paso(nombre: &str, detalle: &str) -> String {
    let d = corto(detalle, 160);
    if d.is_empty() { nombre.to_string() } else { format!("{nombre}: {d}") }
}

/// Lee una línea del JSON del motor. Devuelve el paso nuevo (para avisar en la sala), si lo hay.
pub(crate) fn leer(tipo: &str, v: &Value, l: &mut Lectura) -> Option<String> {
    match tipo {
        "gemini" => leer_gemini(v, l),
        "codex" => leer_codex(v, l),
        "muse" => leer_muse(v, l),
        "opencode" => leer_opencode(v, l),
        "antigravity" => leer_agy(v, l),
        _ => None,
    }
}

/// Antigravity: `event` = init | step_update | result.
fn leer_agy(v: &Value, l: &mut Lectura) -> Option<String> {
    let ev = v["event"].as_str()?;
    let c = v[ev]["conversation_id"].as_str().or(v["conversation_id"].as_str());
    if let Some(c) = c.filter(|c| sesion_valida(c)) {
        l.sesion = Some(c.to_string());
    }
    match ev {
        "step_update" => {
            let p = &v["step_update"];
            match p["step_type"].as_str()? {
                "agent_response" => {
                    l.texto.push_str(p["text_delta"].as_str().unwrap_or(""));
                    None
                }
                // Una vez por herramienta, al terminar (con sus parámetros).
                "tool" if p["state"] == "DONE" => {
                    let i = &p["tool_info"];
                    let par = &i["parameters"];
                    let det = ["Description", "CommandLine", "TargetFile", "AbsolutePath", "Path", "Query", "Url", "SearchPath"]
                        .iter()
                        .find_map(|k| par[*k].as_str())
                        .or_else(|| par.as_object().and_then(|o| o.values().find_map(|x| x.as_str())))
                        .unwrap_or("");
                    Some(paso(p["tool_name"].as_str().or(i["name"].as_str()).unwrap_or("Herramienta"), det))
                }
                _ => None,
            }
        }
        "result" => {
            let r = &v["result"];
            l.terminado = true;
            // La respuesta entera del turno (los trozos de antes pueden quedarse cortos).
            if let Some(t) = r["response"].as_str().filter(|t| !t.is_empty()) {
                l.texto = t.to_string();
            }
            if r["status"] != "SUCCESS" {
                let e = &r["error"];
                let m = e.as_str().or(e["message"].as_str()).map(String::from).unwrap_or_else(|| format!("Antigravity terminó con {}", r["status"].as_str().unwrap_or("error")));
                l.error = Some(corto(&m, 400));
            }
            let u = &r["usage"];
            l.tokens = u["total_tokens"].as_u64().unwrap_or_else(|| ["input_tokens", "output_tokens", "thinking_tokens"].iter().map(|k| u[*k].as_u64().unwrap_or(0)).sum());
            None
        }
        _ => None,
    }
}

fn leer_opencode(v: &Value, l: &mut Lectura) -> Option<String> {
    if let Some(s) = v["sessionID"].as_str().filter(|s| sesion_valida(s)) {
        l.sesion = Some(s.to_string());
    }
    let p = &v["part"];
    match v["type"].as_str()? {
        // Cada «text» trae solo lo nuevo de esa parte.
        "text" => {
            l.texto.push_str(p["text"].as_str().unwrap_or(""));
            None
        }
        "tool_use" => {
            let i = &p["state"]["input"];
            let det = ["description", "command", "filePath", "path", "pattern", "url", "query"].iter().find_map(|k| i[*k].as_str()).unwrap_or("");
            Some(paso(p["tool"].as_str().unwrap_or("Herramienta"), det))
        }
        "step_finish" => {
            l.terminado = true;
            let t = &p["tokens"];
            l.tokens += t["input"].as_u64().unwrap_or(0) + t["output"].as_u64().unwrap_or(0) + t["reasoning"].as_u64().unwrap_or(0);
            l.coste += p["cost"].as_f64().unwrap_or(0.0);
            None
        }
        "error" => {
            let e = &v["error"];
            let m = e["message"].as_str().or(e["data"]["message"].as_str()).or(e["name"].as_str()).unwrap_or("error");
            l.error = Some(corto(m, 400));
            None
        }
        _ => None,
    }
}

fn leer_gemini(v: &Value, l: &mut Lectura) -> Option<String> {
    match v["type"].as_str()? {
        "init" => {
            l.sesion = v["session_id"].as_str().filter(|s| sesion_valida(s)).map(String::from);
            None
        }
        "message" if v["role"] == "assistant" => {
            let t = v["content"].as_str().unwrap_or("");
            // Con «delta» llegan trozos seguidos; sin él, el mensaje entero (el último es la respuesta).
            if v["delta"] == true { l.texto.push_str(t) } else { l.texto = t.to_string() }
            None
        }
        "tool_use" if v["tool_name"] == "write_todos" && tareas(&v["parameters"]["todos"]).is_some() => tareas(&v["parameters"]["todos"]),
        "tool_use" => {
            let p = &v["parameters"];
            let det = ["description", "command", "file_path", "absolute_path", "path", "pattern", "url", "query"].iter().find_map(|k| p[*k].as_str()).unwrap_or("");
            Some(paso(v["tool_name"].as_str().unwrap_or("Herramienta"), det))
        }
        "error" => {
            if v["severity"] != "warning" {
                l.error = Some(corto(v["message"].as_str().unwrap_or("error"), 400));
            }
            None
        }
        "result" => {
            l.terminado = true;
            if v["status"] != "success" && l.error.is_none() {
                l.error = Some(corto(v["error"]["message"].as_str().or(v["message"].as_str()).unwrap_or("Gemini no terminó bien"), 400));
            }
            l.tokens = v["stats"]["total_tokens"].as_u64().unwrap_or(0);
            None
        }
        _ => None,
    }
}

/// Muse Code (`muse exec --json`): cada línea es un registro con `stream` (la sesión: `{kind:"session", id}`),
/// `payload_type` y `payload`. Vistos con su proveedor `echo`: `run.output.delta` (texto a trozos),
/// `run.terminal.completed|cancelled|failed` (fin, con el texto entero en `text`) y `run.usage` (tokens por modelo). Los
/// de herramientas (`tool.execution.started`) salen del binario y se leen con cuidado: el nombre en `tool`/`tool_name`/`name`.
fn leer_muse(v: &Value, l: &mut Lectura) -> Option<String> {
    if v["stream"]["kind"] == "session" && l.sesion.is_none() {
        l.sesion = v["stream"]["id"].as_str().filter(|s| sesion_valida(s)).map(String::from);
    }
    let p = &v["payload"];
    let tipo = v["payload_type"].as_str()?;
    match tipo {
        "run.output.delta" => {
            l.texto.push_str(p["text"].as_str().unwrap_or(""));
            None
        }
        "run.usage" => {
            let n = |m: &Value, k: &str| m[k].as_u64().unwrap_or(0);
            l.tokens = p["models"].as_array().into_iter().flatten().map(|m| n(m, "input_tokens") + n(m, "output_tokens") + n(m, "reasoning_tokens")).sum();
            None
        }
        t if t.starts_with("run.terminal.") => {
            l.terminado = true;
            if let Some(x) = p["text"].as_str().filter(|x| !x.is_empty()) {
                l.texto = x.to_string();
            }
            if p["terminal"].as_str().unwrap_or(&t["run.terminal.".len()..]) != "completed" {
                let r = p["reason"].as_str().or(p["error"]["message"].as_str()).or(p["error"].as_str()).unwrap_or("");
                l.error = Some(corto(if r.is_empty() { "Muse no terminó el turno" } else { r }, 400));
            }
            None
        }
        "tool.execution.started" => {
            let nombre = ["tool", "tool_name", "name"].iter().find_map(|k| p[*k].as_str().or(p["call"][*k].as_str())).unwrap_or("Herramienta");
            let a = if p["arguments"].is_object() { &p["arguments"] } else if p["args"].is_object() { &p["args"] } else { &p["input"] };
            let detalle = ["command", "path", "file_path", "pattern", "query", "url"].iter().find_map(|k| a[*k].as_str()).unwrap_or("");
            Some(paso(nombre_herramienta_muse(nombre), detalle))
        }
        t if t.ends_with(".error") || t == "error" || (t.ends_with(".failed") && t.starts_with("run.")) => {
            l.error = Some(corto(p["message"].as_str().or(p["error"]["message"].as_str()).unwrap_or("error"), 400));
            None
        }
        _ => None,
    }
}

fn nombre_herramienta_muse(n: &str) -> &str {
    match n {
        "shell" | "bash_input" => "Shell",
        "read_file" => "Leer",
        "edit_file" | "apply_patch" => "Editar",
        "write_file" => "Escribir",
        _ => n,
    }
}

fn leer_codex(v: &Value, l: &mut Lectura) -> Option<String> {
    match v["type"].as_str()? {
        "thread.started" => {
            l.sesion = v["thread_id"].as_str().filter(|s| sesion_valida(s)).map(String::from);
            None
        }
        "item.started" | "item.updated" | "item.completed" => {
            let it = &v["item"];
            match (v["type"].as_str(), it["type"].as_str()?) {
                (_, "todo_list") => tareas(&it["items"]),
                (Some("item.completed"), "agent_message") => {
                    l.texto = it["text"].as_str().unwrap_or("").to_string();
                    None
                }
                (Some("item.started"), "command_execution") => Some(paso("Shell", it["command"].as_str().unwrap_or(""))),
                (Some("item.completed"), "file_change") => {
                    let rutas: Vec<&str> = it["changes"].as_array().into_iter().flatten().filter_map(|c| c["path"].as_str()).take(3).collect();
                    Some(paso("Editar", &rutas.join(", ")))
                }
                (Some("item.started"), "mcp_tool_call") => Some(paso(it["tool"].as_str().unwrap_or("Herramienta"), it["server"].as_str().unwrap_or(""))),
                (Some("item.started"), "web_search") => Some(paso("Buscar en la web", it["query"].as_str().unwrap_or(""))),
                (Some("item.completed"), "error") => {
                    l.error = Some(corto(it["message"].as_str().unwrap_or("error"), 400));
                    None
                }
                _ => None,
            }
        }
        "turn.completed" => {
            l.terminado = true;
            let u = &v["usage"];
            l.tokens = u["input_tokens"].as_u64().unwrap_or(0) + u["output_tokens"].as_u64().unwrap_or(0);
            None
        }
        "turn.failed" => {
            l.terminado = true;
            l.error = Some(corto(v["error"]["message"].as_str().unwrap_or("Codex no terminó bien"), 400));
            None
        }
        "error" => {
            l.error = Some(corto(v["message"].as_str().unwrap_or("error"), 400));
            None
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Iniciar sesión con la cuenta (en un PTY, como `claude setup-token`; ver acceso_agente.rs)
// ---------------------------------------------------------------------------------------------

const GEMINI_CUENTA: &str = "F=/home/agente/.gemini/oauth_creds.json; exec 3<&0; NO_BROWSER=true gemini <&3 & P=$!; \
while kill -0 $P 2>/dev/null; do if [ -s $F ]; then sleep 2; kill $P 2>/dev/null; exit 0; fi; sleep 1; done; [ -s $F ]";

/// La orden de inicio de sesión dentro del contenedor.
pub(crate) fn orden_cuenta(tipo: &str) -> Option<Vec<&'static str>> {
    match tipo {
        // Desde Gemini CLI 0.74, con `-p` ya no inicia sesión («Manual authorization is required but the current session
        // is non-interactive»): se abre en modo interactivo (con NO_BROWSER enseña el enlace y pide el código) y, en
        // cuanto guarda la cuenta, se cierra y la orden termina bien. La entrada se guarda en el 3 antes: sin control de
        // trabajos, sh le pone /dev/null a lo que corre en segundo plano.
        "gemini" => Some(vec!["sh", "-c", GEMINI_CUENTA]),
        "codex" => Some(vec!["codex", "login", "--device-auth"]),
        // Enseña el enlace de auth.meta.com y el código que se confirma allí (como Codex) y espera.
        "muse" => Some(vec!["muse", "login"]),
        // La marca solo si el inicio de sesión terminó bien (la cuenta queda en el llavero, no en un archivo).
        "antigravity" => Some(vec!["sh", "-c", "agy-llavero login --no-browser && echo ok > /home/agente/.crewdeck-cuenta/cuenta-agy"]),
        _ => None,
    }
}

/// `settings.json` de Antigravity: con clave, `modelProvider: gemini` (si no, usa la cuenta). Sin preguntas: el
/// límite es el contenedor (decisión del proyecto), y la carpeta de trabajo de confianza.
pub(crate) fn ajustes_agy(con_clave: bool) -> String {
    let mut v = serde_json::json!({
        "toolPermission": "always-proceed",
        "trustedWorkspaces": ["/home/agente/trabajo"],
        "showTips": false,
        "showFeedbackSurvey": false,
        "disableSlashCommands": true,
    });
    if con_clave {
        v["modelProvider"] = serde_json::json!("gemini");
    }
    v.to_string()
}

/// `settings.json` de Gemini según la manera de entrar (sin clave: la cuenta de Google).
pub(crate) fn ajustes_gemini(con_clave: bool) -> String {
    let tipo = if con_clave { "gemini-api-key" } else { "oauth-personal" };
    serde_json::json!({
        "general": { "disableAutoUpdate": true, "disableUpdateNag": true },
        "privacy": { "usageStatisticsEnabled": false },
        "security": { "folderTrust": { "enabled": false }, "auth": { "selectedType": tipo } },
    })
    .to_string()
}

fn limpio(u: &str) -> bool {
    u.len() < 2000 && u.chars().all(|c| c.is_ascii_graphic() && !"\"'<>\\`".contains(c))
}

/// El enlace de inicio de sesión que enseña el CLI (texto de la pantalla), solo de las páginas de ese servicio.
pub(crate) fn enlace_de(tipo: &str, pantalla: &str) -> Option<String> {
    let hosts: &[&str] = match tipo {
        "gemini" | "antigravity" => &["accounts.google.com"],
        "codex" => &["auth.openai.com"],
        "muse" => &["auth.meta.com"],
        _ => return None,
    };
    pantalla.split_whitespace().rev().find_map(|p| {
        let p = p.trim_end_matches(['.', ',', ')']);
        let r = p.strip_prefix("https://")?;
        let host = r.split(['/', '?', '#']).next().unwrap_or("");
        (hosts.contains(&host) && limpio(p)).then(|| p.to_string())
    })
}

/// El código de dispositivo de Codex (p. ej. «ABCD-12345»): letras mayúsculas y números con un guion.
pub(crate) fn codigo_dispositivo(pantalla: &str) -> Option<String> {
    pantalla.split(|c: char| c.is_whitespace() || c == '«' || c == '»' || c == '"').rev().find_map(|p| {
        let (a, b) = p.split_once('-')?;
        let ok = |x: &str, n: std::ops::RangeInclusive<usize>| n.contains(&x.len()) && x.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        (ok(a, 4..=5) && ok(b, 4..=6) && !b.contains('-') && p.chars().any(|c| c.is_ascii_uppercase())).then(|| p.to_string())
    })
}

/// El CLI dijo que no (código rechazado, cuenta sin permiso…).
pub(crate) fn fallo_cuenta(pantalla: &str) -> bool {
    let t = pantalla.to_lowercase();
    ["invalid_grant", "failed to login", "error logging in", "authentication failed", "device code login is not enabled", "access_denied", "sign-in failed", "sign-in request expired", "sign-in was denied"].iter().any(|x| t.contains(x))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn listas_de_tareas() {
        // Claude (TodoWrite)
        let c = tareas(&json!([{"content":"Leer","status":"completed","activeForm":"Leyendo"},{"content":"Probar","status":"in_progress","activeForm":"Probando"},{"content":"Subir","status":"pending"}])).unwrap();
        assert!(c.starts_with(MARCA_TAREAS));
        let l: Value = serde_json::from_str(c.strip_prefix(MARCA_TAREAS).unwrap()).unwrap();
        assert_eq!(l[1], json!({"texto":"Probando","estado":"haciendo"}));
        assert_eq!(resumen_tareas(&c).as_deref(), Some("Lista de tareas: 1 de 3 hechas"));
        // Gemini (write_todos)
        let (_, pasos) = leer_todo("gemini", &[json!({"type":"tool_use","tool_name":"write_todos","parameters":{"todos":[{"description":"A","status":"cancelled"},{"description":"B","status":"completed"}]}})]);
        assert_eq!(resumen_tareas(&pasos[0]).as_deref(), Some("Lista de tareas: 1 de 2 hechas"));
        // Codex (todo_list, también al actualizarse)
        let (_, pasos) = leer_todo("codex", &[json!({"type":"item.updated","item":{"type":"todo_list","items":[{"text":"X","completed":true},{"text":"Y","completed":false}]}})]);
        assert!(pasos[0].contains(r#""estado":"pendiente""#));
        assert!(tareas(&json!([])).is_none() && resumen_tareas("Shell: ls").is_none());
    }

    fn leer_todo(tipo: &str, lineas: &[Value]) -> (Lectura, Vec<String>) {
        let mut l = Lectura::default();
        let pasos = lineas.iter().filter_map(|v| leer(tipo, v, &mut l)).collect();
        (l, pasos)
    }

    #[test]
    fn claude_con_otro_servidor() {
        let d = credenciales_claude("deepseek");
        assert!(d.contains("ANTHROPIC_BASE_URL=https://api.deepseek.com/anthropic ") && d.contains("ANTHROPIC_AUTH_TOKEN=\"$(cat /home/agente/.crewdeck-cuenta/token") && !d.contains("OAUTH"));
        let l = credenciales_claude("claude-local");
        assert!(l.contains("ANTHROPIC_BASE_URL=\"$(cat /home/agente/.crewdeck-cuenta/base") && l.contains("ANTHROPIC_AUTH_TOKEN=ollama ") && l.contains("CLAUDE_CODE_AUTO_COMPACT_WINDOW=57344"));
        assert!(credenciales_claude("claude").starts_with("CLAUDE_CODE_OAUTH_TOKEN="));
        assert_eq!(args_eleccion("deepseek", "deepseek-v4-pro", "max"), " --model deepseek-v4-pro --effort max");
        assert!(guion_terminal("deepseek", "", "", "", 0).unwrap().contains("export ANTHROPIC_BASE_URL=https://api.deepseek.com/anthropic"));
        assert!(es_claude("claude-local") && es_claude("deepseek") && !es_claude("opencode") && de("deepseek").is_none());
    }

    #[test]
    fn turno_de_muse() {
        // Registros reales de `muse exec --json --provider echo` (1.5.5), recortados; la herramienta, con la forma probable.
        let ses = json!({"kind":"session","id":"01a2d57c-75e6-7f60-90da-3d323e019313"});
        let (l, pasos) = leer_todo("muse", &[
            json!({"schema_version":1,"stream":ses,"record_type":"event","payload_type":"run.lifecycle.started","payload":{"kind":"run_started","prompt":"Hola"}}),
            json!({"stream":ses,"payload_type":"tool.execution.started","payload":{"tool":"shell","arguments":{"command":"ls -la"}}}),
            json!({"stream":ses,"payload_type":"run.output.delta","payload":{"kind":"run_output_delta","text":"echo: "}}),
            json!({"stream":ses,"payload_type":"run.output.delta","payload":{"kind":"run_output_delta","text":"Hola"}}),
            json!({"stream":{"kind":"exec.usage","id":"x"},"payload_type":"run.usage","payload":{"kind":"run_usage","models":[{"model":"muse-spark-1.2","input_tokens":100,"cached_tokens":0,"output_tokens":20,"reasoning_tokens":5,"calls":1}]}}),
            json!({"stream":ses,"payload_type":"run.terminal.completed","payload":{"kind":"run_terminal","terminal":"completed","text":"echo: Hola","reason":null}}),
        ]);
        assert_eq!(pasos, vec!["Shell: ls -la"]);
        assert_eq!((l.texto.as_str(), l.sesion.as_deref(), l.tokens, l.terminado, l.error.is_none()), ("echo: Hola", Some("01a2d57c-75e6-7f60-90da-3d323e019313"), 125, true, true));
        let (l, _) = leer_todo("muse", &[json!({"stream":ses,"payload_type":"run.terminal.cancelled","payload":{"terminal":"cancelled","text":"","reason":"step cap reached"}})]);
        assert_eq!(l.error.as_deref(), Some("step cap reached"));
        let g = guion_con("muse", Some("01a2d57c-75e6-7f60-90da-3d323e019313"), "muse-spark-1.2", "ultra", "", 0).unwrap();
        assert!(g.contains("exec muse exec --model muse-spark-1.2 --reasoning-effort ultra --json --yolo --contributor-mode off"), "{g}");
        assert!(g.contains("--session-id 01a2d57c-75e6-7f60-90da-3d323e019313 \"$1\"") && g.contains("export META_API_KEY=") && !g.contains('\n'));
        assert!(!guion("muse", Some("x; reboot")).unwrap().contains("--session-id"));
        assert!(guion_terminal("muse", "", "", "", 0).unwrap().contains("exec muse --yolo --contributor-mode off"));
        assert!(clave_valida("muse", "LLM|0123456789abcdef|xyz-0123") && !clave_valida("muse", "abc$(reboot)0123456789abcdef") && !clave_valida("muse", "corta"));
        let pantalla = "Open this page to sign in:\n  https://auth.meta.com/oauth/device/?code=ABCD-EF12\nconfirm this code matches:\n  ABCD-EF12\n\nWaiting for approval…";
        assert_eq!(enlace_de("muse", pantalla).as_deref(), Some("https://auth.meta.com/oauth/device/?code=ABCD-EF12"));
        assert_eq!(codigo_dispositivo(pantalla).as_deref(), Some("ABCD-EF12"));
        assert!(fallo_cuenta("muse: sign-in failed (HTTP 400)"));
        assert_eq!(orden_cuenta("muse"), Some(vec!["muse", "login"]));
    }

    #[test]
    fn turno_de_gemini() {
        let (l, pasos) = leer_todo("gemini", &[
            json!({"type":"init","timestamp":"t","session_id":"9f1c2b7e-1111-2222-3333-444455556666","model":"gemini-2.5-pro"}),
            json!({"type":"message","role":"user","content":"hola"}),
            json!({"type":"tool_use","tool_name":"run_shell_command","tool_id":"t1","parameters":{"command":"free -h\nmás","description":"Ver memoria libre"}}),
            json!({"type":"tool_result","tool_id":"t1","status":"success","output":"..."}),
            json!({"type":"message","role":"assistant","content":"Tienes ","delta":true}),
            json!({"type":"message","role":"assistant","content":"4 GB libres.","delta":true}),
            json!({"type":"result","status":"success","stats":{"total_tokens":1234,"input_tokens":1000,"output_tokens":234}}),
        ]);
        assert_eq!(l.sesion.as_deref(), Some("9f1c2b7e-1111-2222-3333-444455556666"));
        assert_eq!(pasos, vec!["run_shell_command: Ver memoria libre"]);
        assert_eq!(l.texto, "Tienes 4 GB libres.");
        assert!(l.terminado && l.error.is_none());
        assert_eq!(l.tokens, 1234);
        let (l, _) = leer_todo("gemini", &[json!({"type":"error","severity":"error","message":"API key not valid. Please pass a valid API key."}), json!({"type":"result","status":"error"})]);
        assert_eq!(l.error.as_deref(), Some("API key not valid. Please pass a valid API key."));
    }

    #[test]
    fn turno_de_codex() {
        let (l, pasos) = leer_todo("codex", &[
            json!({"type":"thread.started","thread_id":"0199a213-81c0-7800-8aa1-bbab2a035a53"}),
            json!({"type":"turn.started"}),
            json!({"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"bash -lc ls","status":"in_progress"}}),
            json!({"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"bash -lc ls","exit_code":0,"status":"completed"}}),
            json!({"type":"item.completed","item":{"id":"item_2","type":"file_change","changes":[{"path":"notas.md","kind":"update"}],"status":"completed"}}),
            json!({"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"Listo: actualicé notas.md."}}),
            json!({"type":"turn.completed","usage":{"input_tokens":24763,"cached_input_tokens":24448,"output_tokens":122}}),
        ]);
        assert_eq!(l.sesion.as_deref(), Some("0199a213-81c0-7800-8aa1-bbab2a035a53"));
        assert_eq!(pasos, vec!["Shell: bash -lc ls", "Editar: notas.md"]);
        assert_eq!(l.texto, "Listo: actualicé notas.md.");
        assert!(l.terminado && l.error.is_none());
        assert_eq!(l.tokens, 24885);
        let (l, _) = leer_todo("codex", &[json!({"type":"turn.failed","error":{"message":"You've hit your usage limit."}})]);
        assert_eq!(l.error.as_deref(), Some("You've hit your usage limit."));
    }

    #[test]
    fn guiones_sin_texto_dentro() {
        let g = guion("gemini", Some("9f1c2b7e-1111")).unwrap();
        assert!(g.contains("--resume 9f1c2b7e-1111") && g.contains("\"$1\"") && g.contains("--approval-mode yolo"));
        let c = guion("codex", Some("0199a213-81c0")).unwrap();
        assert!(c.contains("exec resume 0199a213-81c0 --json") && c.contains("CODEX_API_KEY"));
        // Una sesión rara no se pasa (iría al guion).
        assert!(!guion("codex", Some("x; rm -rf /")).unwrap().contains("resume"));
        assert!(!guion("gemini", None).unwrap().contains("--resume"));
        assert!(guion("claude", None).is_none());
        // Modelo y esfuerzo elegidos: solo valores válidos y de la lista de cada motor.
        assert_eq!(args_eleccion("claude", "opus", "high"), " --model opus --effort high");
        assert_eq!(args_eleccion("claude", "opus; reboot", "turbo"), "");
        assert_eq!(args_eleccion("claude", "-x", ""), "");
        assert_eq!(args_eleccion("gemini", "flash", "high"), " -m flash");
        assert_eq!(args_eleccion("antigravity", "gemini-helium-high", "max"), " --model gemini-helium-high --effort max");
        assert_eq!(args_eleccion("opencode", "x", "high"), "");
        let c = guion_con("codex", Some("0199a213-81c0"), "gpt-5", "high", "", 0).unwrap();
        assert!(c.contains("exec codex exec -m gpt-5 -c model_reasoning_effort=high resume 0199a213-81c0"));
        assert!(guion_con("gemini", None, "pro", "", "x", 0).unwrap().ends_with(" -m pro"));
        assert_eq!(guion_con("gemini", None, "", "", "", 0).unwrap(), guion("gemini", None).unwrap());
        assert!(guion_con("antigravity", None, "gemini-helium-high", "", "revisor", 0).unwrap().ends_with(" --model gemini-helium-high --agent revisor"));
        assert!(guion_terminal("claude", "opus", "high", "", 0).unwrap().ends_with("exec claude --permission-mode bypassPermissions $([ -d /memoria ] && echo --add-dir /memoria) --model opus --effort high"));
        assert!(guion_terminal("antigravity", "", "", "revisor", 0).unwrap().ends_with("--dangerously-skip-permissions --agent revisor"));
        assert!(guion_terminal("eco", "", "", "", 0).is_none());
        assert!(!guion_con("antigravity", None, "", "", "x; reboot", 0).unwrap().contains("--agent"));
        // Tamaño de contexto: como la Sala de chat (autoCompactWindow), Codex con su tope de compactar.
        assert_eq!(contexto_tokens("150k"), 150_000);
        assert_eq!(contexto_tokens("8k"), 8000);
        assert_eq!(contexto_tokens("999k"), 0);
        assert_eq!(contexto_tokens("1m"), 0);
        assert_eq!(contexto_o_normal("claude", ""), "150k");
        assert_eq!(contexto_o_normal("claude", "200k"), "200k");
        assert_eq!(contexto_o_normal("claude", "16k"), "150k");
        assert_eq!(contexto_o_normal("ollama", ""), "");
        assert_eq!(contexto_o_normal("gemini", "150k"), "");
        assert_eq!(args_contexto("claude", 150_000), " --settings '{\"autoCompactWindow\":150000}'");
        assert_eq!(args_contexto("gemini", 150_000), "");
        assert_eq!(args_contexto("claude", 0), "");
        let c = guion_con("codex", Some("0199a213-81c0"), "", "", "", 100_000).unwrap();
        assert!(c.contains("exec codex exec -c model_auto_compact_token_limit=100000 resume 0199a213-81c0"), "{c}");
        assert!(guion_terminal("claude", "", "", "", 200_000).unwrap().ends_with("--settings '{\"autoCompactWindow\":200000}'"));
        // Lo que dicen `agy models` y `agy agents` (como en el chat UI de Antigravity).
        let m = leer_modelos_agy("Fetching available models...\ngemini-helium-high\tGemini Helium (High)\ngemini-4-hydrogen-low\tGemini Hydrogen (Low)\nmalo;x\tNo\n");
        assert_eq!(m.len(), 2);
        assert_eq!(m[0]["id"], "gemini-helium-high");
        assert_eq!(m[1]["nombre"], "Gemini Hydrogen (Low)");
        let a = leer_agentes_agy("Available agents:\nrevisor  Revisa código\nNo agents found\n");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0]["nombre"], "Revisa código");
    }

    #[test]
    fn antigravity() {
        let g = guion("antigravity", Some("0b1c2d3e-4f50-6172-8394-a5b6c7d8e9f0")).unwrap();
        assert!(g.contains("exec agy-llavero -p \"$1\" --output-format stream-json --dangerously-skip-permissions") && g.contains("--conversation 0b1c2d3e-4f50") && g.contains("GEMINI_API_KEY"));
        assert!(!guion("antigravity", Some("x y")).unwrap().contains("--conversation"));
        let ev = [
            json!({"event":"init","conversation_id":"0b1c2d3e-aaaa","init":{"cwd":"/home/agente/trabajo","permission_mode":"always-proceed"}}),
            json!({"event":"step_update","step_update":{"conversation_id":"0b1c2d3e-aaaa","step_index":1,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"ls"}}}}),
            json!({"event":"step_update","step_update":{"conversation_id":"0b1c2d3e-aaaa","step_index":1,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"ls -la"},"output":"x"}}}),
            json!({"event":"step_update","step_update":{"conversation_id":"0b1c2d3e-aaaa","step_index":2,"state":"ACTIVE","step_type":"agent_response","text_delta":"Hola"}}),
            json!({"event":"result","result":{"conversation_id":"0b1c2d3e-aaaa","status":"SUCCESS","response":"Hola, Lucas.","usage":{"input_tokens":50,"output_tokens":7,"total_tokens":60}}}),
        ];
        let (l, pasos) = leer_todo("antigravity", &ev);
        assert_eq!(pasos, vec!["run_command: ls -la"]);
        assert_eq!((l.texto.as_str(), l.sesion.as_deref(), l.tokens, l.terminado, l.error.is_none()), ("Hola, Lucas.", Some("0b1c2d3e-aaaa"), 60, true, true));
        let (l, _) = leer_todo("antigravity", &[json!({"event":"result","result":{"status":"ERROR","error":{"type":"auth","message":"authentication required"}}})]);
        assert_eq!(l.error.as_deref(), Some("authentication required"));
        // Tal cual lo da agy 1.6.2 sin cuenta (VM, 22-dic): el error es texto y la conversación viene vacía.
        let real = json!({"event":"result","result":{"conversation_id":"","status":"ERROR","response":"","error":"authentication failed or timed out","duration_seconds":0,"num_turns":0,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0},"finished_reason":"error"}});
        let (l, _) = leer_todo("antigravity", &[real]);
        assert_eq!((l.error.as_deref(), l.sesion.as_deref(), l.terminado), (Some("authentication failed or timed out"), None, true));
        assert!(clave_valida("antigravity", "AIzaSyA0123456789abcdefghij") && !clave_valida("antigravity", "sk-0123456789abcdefghijkl"));
        assert!(ajustes_agy(true).contains("\"modelProvider\":\"gemini\"") && !ajustes_agy(false).contains("modelProvider") && ajustes_agy(false).contains("always-proceed"));
        assert_eq!(enlace_de("antigravity", "Visit https://accounts.google.com/o/oauth2/auth?x=1 and paste").as_deref(), Some("https://accounts.google.com/o/oauth2/auth?x=1"));
        assert!(orden_cuenta("antigravity").unwrap().join(" ").contains("login --no-browser && echo ok >"));
    }

    #[test]
    fn opencode_con_ia_local() {
        let v: serde_json::Value = serde_json::from_str(&opencode_ia_local("http://crewdeck-ollama:11434/", "llama3.2:3b")).unwrap();
        assert_eq!(v["provider"]["crewdeck"]["options"]["baseURL"], "http://crewdeck-ollama:11434/v1");
        assert_eq!(v["provider"]["crewdeck"]["npm"], "@ai-sdk/openai-compatible");
        assert_eq!(v["provider"]["crewdeck"]["models"]["llama3.2:3b"]["name"], "llama3.2:3b");
    }

    #[test]
    fn opencode() {
        let g = guion("opencode", Some("ses_3f9a1b2c")).unwrap();
        assert!(g.contains("-s ses_3f9a1b2c") && g.contains("--format json --auto -m \"$M\"") && g.ends_with("\"$1\"") && !g.contains('\n'));
        assert!(g.contains("anthropic) export ANTHROPIC_API_KEY=") && g.contains("openrouter) export OPENROUTER_API_KEY="));
        assert!(g.contains("deepseek) export DEEPSEEK_API_KEY=") && guion("opencode", None).unwrap().contains("deepseek) export DEEPSEEK_API_KEY="));
        assert!(!guion("opencode", Some("ses_1 ; reboot")).unwrap().contains("-s "));
        let mut l = Lectura::default();
        let ev = [
            json!({"type":"step_start","sessionID":"ses_abc123","part":{"type":"step-start"}}),
            json!({"type":"tool_use","sessionID":"ses_abc123","part":{"type":"tool","tool":"bash","state":{"status":"completed","input":{"command":"ls -la\nmás","description":"Ver la carpeta"}}}}),
            json!({"type":"text","sessionID":"ses_abc123","part":{"type":"text","text":"Hola, "}}),
            json!({"type":"text","sessionID":"ses_abc123","part":{"type":"text","text":"Lucas."}}),
            json!({"type":"step_finish","sessionID":"ses_abc123","part":{"type":"step-finish","reason":"stop","cost":0.0123,"tokens":{"input":100,"output":20,"reasoning":5,"cache":{"read":0,"write":0}}}}),
        ];
        let pasos: Vec<String> = ev.iter().filter_map(|v| leer("opencode", v, &mut l)).collect();
        assert_eq!(pasos, vec!["bash: Ver la carpeta"]);
        assert_eq!((l.texto.as_str(), l.sesion.as_deref(), l.tokens, l.terminado), ("Hola, Lucas.", Some("ses_abc123"), 125, true));
        assert!((l.coste - 0.0123).abs() < 1e-9);
        leer("opencode", &json!({"type":"error","sessionID":"","error":{"name":"ProviderAuthError","data":{"message":"invalid x-api-key"}}}), &mut l);
        assert_eq!(l.error.as_deref(), Some("invalid x-api-key"));
        assert!(clave_de_proveedor("anthropic", "sk-ant-api03-0123456789abcdef") && !clave_de_proveedor("openai", "sk-ant-api03-0123456789abcdef"));
        assert!(clave_de_proveedor("openrouter", "sk-or-v1-0123456789abcdef") && !clave_de_proveedor("openai", "sk-or-v1-0123456789abcdef"));
        assert!(clave_de_proveedor("google", "AIzaSyA0123456789abcdefghij") && !clave_de_proveedor("ollama", "sk-0123456789abcdefghijkl"));
        assert!(clave_de_proveedor("deepseek", "sk-prueba-no-es-una-clave-real") && !clave_de_proveedor("deepseek", "AIzaSyA0123456789abcdefghij"));
        assert_eq!(modelo_completo("deepseek", "deepseek-flash"), "deepseek/deepseek-flash");
        assert!(clave_de_proveedor("meta", "LLM|1234567890abcdef|XyZ-0123456789") && !clave_de_proveedor("meta", "corta") && !clave_de_proveedor("meta", "abc$(reboot)0123456789abcdef"));
        assert!(g.contains("meta) export META_API_KEY="));
        assert_eq!(modelo_completo("meta", "muse-spark-1.1"), "meta/muse-spark-1.1");
        let v: serde_json::Value = serde_json::from_str(&opencode_meta("meta/muse-spark-1.1")).unwrap();
        assert_eq!(v["provider"]["meta"]["options"]["baseURL"], BASE_META);
        assert_eq!(v["provider"]["meta"]["options"]["apiKey"], "{env:META_API_KEY}");
        assert_eq!(v["provider"]["meta"]["models"]["muse-spark-1.1"]["name"], "muse-spark-1.1");
        assert_eq!(modelo_completo("anthropic", "claude-sonnet-5-5"), "anthropic/claude-sonnet-5-5");
        assert_eq!(modelo_completo("anthropic", "anthropic/claude-sonnet-5-5"), "anthropic/claude-sonnet-5-5");
        assert_eq!(modelo_completo("openrouter", "anthropic/claude-sonnet-5-5"), "openrouter/anthropic/claude-sonnet-5-5");
        for m in ["gpt-5", "anthropic/claude-sonnet-5-5", "qwen3:8b", "x@latest"] {
            assert!(modelo_valido(m), "{m}");
        }
        for m in ["", "-m x", "/etc", "a b", "a;b", "a\"b", "../x", "$(x)", &"a".repeat(101)] {
            assert!(!modelo_valido(m), "{m}");
        }
    }

    #[test]
    fn claves() {
        assert!(clave_valida("gemini", &format!("AIza{}", "x".repeat(35))));
        assert!(!clave_valida("gemini", "sk-proj-abcdefghijklmnopqrstuvwxyz"));
        assert!(clave_valida("codex", "sk-proj-abcdefghijklmnopqrstuvwxyz_0123"));
        assert!(!clave_valida("codex", "sk-con espacio-abcdefghijklmnopq"));
        assert!(!clave_valida("codex", "sk-corta"));
    }

    #[test]
    fn enlaces_y_codigos() {
        let p = "Welcome to Codex\n1. Open this link in your browser and sign in to your account\n   https://auth.openai.com/codex/device\n2. Enter this one-time code (expires in 15 minutes)\n   ABCD-12345\n";
        assert_eq!(enlace_de("codex", p).as_deref(), Some("https://auth.openai.com/codex/device"));
        assert_eq!(codigo_dispositivo(p).as_deref(), Some("ABCD-12345"));
        assert!(enlace_de("gemini", p).is_none());
        let g = "Please visit the following URL to authorize the application:\n\nhttps://accounts.google.com/o/oauth2/v2/auth?redirect_uri=https%3A%2F%2Fcodeassist.google.com%2Fauthcode&code_challenge=x\n\nEnter the authorization code:";
        assert!(enlace_de("gemini", g).unwrap().starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        for malo in ["https://accounts.google.com.malo.com/x", "http://accounts.google.com/x", "https://malo.com/accounts.google.com"] {
            assert!(enlace_de("gemini", malo).is_none(), "{malo}");
        }
        assert!(codigo_dispositivo("node-22 bookworm-slim gemini-cli").is_none());
        assert!(fallo_cuenta("Error: Device code login is not enabled for this workspace"));
    }

    #[test]
    fn ajustes_de_gemini() {
        assert!(ajustes_gemini(true).contains("gemini-api-key"));
        assert!(ajustes_gemini(false).contains("oauth-personal"));
    }
}
