# Prueba del encargo 63a (Gemini CLI y Codex) con un núcleo de verdad, un `docker` de mentira (cada contenedor es una
# carpeta) y un `gemini` y un `codex` de mentira que imitan su JSON por líneas y su inicio de sesión.
#   python3 -I pruebas/agentes63-local.py <binario crewdeck x86_64>
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18410
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-ag63-')
class Nucleo:
    def __init__(self):
        self.u = f'http://127.0.0.1:{PUERTO}'
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.log = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
    def arrancar(self, extra=None):
        env = {'PATH': os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO), **(extra or {})}
        self.p = subprocess.Popen([BIN, 'servir'], stdout=self.log, stderr=subprocess.STDOUT, env=env)
        for _ in range(80):
            if self.api('GET', '/api/estado')[0] == 200: return
            time.sleep(.25)
    def parar(self):
        self.p.terminate()
        try: self.p.wait(10)
        except subprocess.TimeoutExpired: self.p.kill()
    def api(self, m, r, d=None):
        q = urllib.request.Request(self.u + r, method=m, data=json.dumps(d).encode() if d is not None else None, headers={'content-type': 'application/json', 'origin': self.u})
        try:
            with self.op.open(q, timeout=60) as x: s, t = x.status, x.read()
        except urllib.error.HTTPError as e: s, t = e.code, e.read()
        except OSError as e: return 0, str(e)
        try: return s, json.loads(t or b'null')
        except ValueError: return s, t.decode(errors='replace')
    def crudo(self, m, r, b=None, tipo='application/octet-stream'):
        q = urllib.request.Request(self.u + r, method=m, data=b, headers={'content-type': tipo, 'origin': self.u})
        try:
            with self.op.open(q, timeout=60) as x: return x.status, dict(x.headers), x.read()
        except urllib.error.HTTPError as e: return e.code, dict(e.headers), e.read()


import glob, stat

CLAVE = 'Prueba-' + secrets.token_hex(6)
FALSO = os.path.join(DATOS, 'falso'); FBIN = os.path.join(FALSO, 'bin'); CONT = os.path.join(FALSO, 'contenedores')
os.makedirs(FBIN); os.makedirs(CONT)
def ejecutable(nombre, texto):
    p = os.path.join(FBIN, nombre); open(p, 'w').write(texto); os.chmod(p, 0o755)

# docker de mentira: cada contenedor es una carpeta; «exec» corre la orden aquí con /home/agente → su carpeta.
ejecutable('docker', f"""#!/usr/bin/env python3
import json, os, subprocess, sys
F, FBIN, CONT = {FALSO!r}, {FBIN!r}, {CONT!r}
a = sys.argv[1:]
open(os.path.join(F, 'ordenes.log'), 'a').write(json.dumps(a) + '\\n')
def casa(n): return os.path.join(CONT, n, 'home')
if a[:1] == ['version']: print('27.0'); sys.exit(0)
if a[:2] == ['image', 'inspect']: print('sha256:x'); sys.exit(0)
if a[:1] == ['run']:
    n = a[a.index('--name') + 1]; os.makedirs(os.path.join(casa(n), 'trabajo'), exist_ok=True)
    open(os.path.join(CONT, n, 'imagen'), 'w').write(a[-1]); print('id-' + n); sys.exit(0)
if a[:1] == ['inspect']:
    n = a[-1]
    if not os.path.isdir(os.path.join(CONT, n)): print('Error: No such object: ' + n, file=sys.stderr); sys.exit(1)
    f = a[a.index('-f') + 1] if '-f' in a else ''
    if 'Status' in f: print('running')
    elif 'Image' in f: print(open(os.path.join(CONT, n, 'imagen')).read())
    else: print('[]')
    sys.exit(0)
if a[:1] in (['start'], ['stop'], ['rm'], ['volume']): sys.exit(0)
if a[:1] == ['exec']:
    i, env = 1, {{}}
    while a[i].startswith('-'):
        if a[i] in ('-e', '-w', '-u'):
            if a[i] == '-e': k, v = a[i + 1].split('=', 1); env[k] = v
            i += 2
        else: i += 1
    n, orden = a[i], a[i + 1:]
    h = casa(n)
    if not os.path.isdir(h): print('Error: No such container: ' + n, file=sys.stderr); sys.exit(1)
    orden = [x.replace('/home/agente', h) for x in orden]
    e = dict(os.environ, HOME=h, PATH=FBIN + ':' + os.environ['PATH'], **env)
    sys.exit(subprocess.call(orden, env=e, cwd=os.path.join(h, 'trabajo')))
sys.exit(0)
""")

# gemini de mentira: stream-json con clave (GEMINI_API_KEY) o con la cuenta (~/.gemini/oauth_creds.json).
ejecutable('gemini', """#!/usr/bin/env python3
import json, os, sys, uuid
a = sys.argv[1:]; h = os.environ['HOME']
open(os.path.join(h, 'gemini-args.log'), 'a').write(json.dumps({'args': a, 'clave': bool(os.environ.get('GEMINI_API_KEY'))}) + '\\n')
texto = a[a.index('-p') + 1]
creds = os.path.join(h, '.gemini', 'oauth_creds.json')
clave = os.environ.get('GEMINI_API_KEY', '')
if '--output-format' in a and a[a.index('--output-format') + 1] == 'text':
    # Inicio de sesión con la cuenta de Google (NO_BROWSER): enlace, código y luego la respuesta.
    assert os.environ.get('NO_BROWSER') == 'true'
    print('Please visit the following URL to authorize the application:\\n\\nhttps://accounts.google.com/o/oauth2/v2/auth?client_id=x&redirect_uri=https%3A%2F%2Fcodeassist.google.com%2Fauthcode\\n\\nEnter the authorization code: ', end='', flush=True)
    c = sys.stdin.readline().strip()
    if c != '4/0Ab-bueno': print('\\nError: invalid_grant'); sys.exit(1)
    os.makedirs(os.path.dirname(creds), exist_ok=True); open(creds, 'w').write('{"refresh_token":"x"}'); print('\\nlisto'); sys.exit(0)
def ev(x): print(json.dumps(x), flush=True)
if not clave and not os.path.exists(creds):
    print('Please set an Auth method in your settings.json', file=sys.stderr); sys.exit(41)
s = a[a.index('--resume') + 1] if '--resume' in a else str(uuid.uuid4())
ev({'type': 'init', 'session_id': s, 'model': 'gemini-2.5-pro'})
if 'MALA' in clave:
    ev({'type': 'error', 'severity': 'error', 'message': 'API key not valid. Please pass a valid API key.'}); ev({'type': 'result', 'status': 'error'}); sys.exit(1)
ev({'type': 'tool_use', 'tool_name': 'run_shell_command', 'tool_id': 't1', 'parameters': {'command': 'ls', 'description': 'Ver la carpeta'}})
ev({'type': 'message', 'role': 'assistant', 'content': 'Gemini: ', 'delta': True})
ev({'type': 'message', 'role': 'assistant', 'content': texto + (' (con clave)' if clave else ' (con cuenta)'), 'delta': True})
ev({'type': 'result', 'status': 'success', 'stats': {'total_tokens': 42}})
""")

# codex de mentira: «login --device-auth» (espera a que la prueba cree «aprobado») y «exec --json».
ejecutable('codex', """#!/usr/bin/env python3
import json, os, sys, time, uuid
a = sys.argv[1:]; h = os.environ['HOME']; d = os.path.join(h, '.codex'); os.makedirs(d, exist_ok=True)
open(os.path.join(h, 'codex-args.log'), 'a').write(json.dumps({'args': a, 'clave': bool(os.environ.get('CODEX_API_KEY'))}) + '\\n')
if a[:2] == ['login', '--device-auth']:
    if os.path.exists(os.path.join(d, 'sin-dispositivo')):
        print('Error: device code login is not enabled for this workspace', flush=True); sys.exit(1)
    print('Welcome to Codex [v0.179.0]\\n\\nFollow these steps to sign in with ChatGPT using device code authorization:\\n\\n1. Open this link in your browser and sign in to your account\\n   https://auth.openai.com/codex/device\\n\\n2. Enter this one-time code (expires in 15 minutes)\\n   ABCD-12345\\n', flush=True)
    for _ in range(600):
        if os.path.exists(os.path.join(d, 'aprobado')):
            open(os.path.join(d, 'auth.json'), 'w').write('{"tokens":{}}'); print('Successfully logged in'); sys.exit(0)
        time.sleep(0.1)
    sys.exit(1)
def ev(x): print(json.dumps(x), flush=True)
if a[:1] == ['exec']:
    clave = os.environ.get('CODEX_API_KEY', '')
    if not clave and not os.path.exists(os.path.join(d, 'auth.json')):
        ev({'type': 'error', 'message': 'Not logged in'}); sys.exit(1)
    s = a[2] if a[1:2] == ['resume'] else str(uuid.uuid4())
    for x in ['--json', '--skip-git-repo-check', '--dangerously-bypass-approvals-and-sandbox']: assert x in a, x
    texto = a[-1]
    ev({'type': 'thread.started', 'thread_id': s})
    if 'MALA' in clave: ev({'type': 'turn.failed', 'error': {'message': 'Incorrect API key provided'}}); sys.exit(1)
    ev({'type': 'item.started', 'item': {'id': 'i1', 'type': 'command_execution', 'command': 'bash -lc ls', 'status': 'in_progress'}})
    ev({'type': 'item.completed', 'item': {'id': 'i2', 'type': 'agent_message', 'text': 'Codex: ' + texto + (' (con clave)' if clave else ' (con cuenta)')}})
    ev({'type': 'turn.completed', 'usage': {'input_tokens': 10, 'output_tokens': 5}})
    sys.exit(0)
sys.exit(2)
""")

# opencode de mentira: «run --format json --auto -m proveedor/modelo [-s id] texto», con la clave en la variable del proveedor.
ejecutable('opencode', """#!/usr/bin/env python3
import json, os, sys, time
a = sys.argv[1:]; h = os.environ['HOME']
VARS = {'anthropic': 'ANTHROPIC_API_KEY', 'openai': 'OPENAI_API_KEY', 'google': 'GOOGLE_GENERATIVE_AI_API_KEY', 'openrouter': 'OPENROUTER_API_KEY'}
claves = {k: v for k, v in os.environ.items() if k.endswith('_API_KEY')}
open(os.path.join(h, 'opencode-args.log'), 'a').write(json.dumps({'args': a, 'claves': sorted(claves)}) + '\\n')
assert a[:4] == ['run', '--format', 'json', '--auto'], a
m = a[a.index('-m') + 1]; s = a[a.index('-s') + 1] if '-s' in a else 'ses_nueva01'; texto = a[-1]
prov = m.split('/', 1)[0]
def ev(t, **x): print(json.dumps({'type': t, 'timestamp': int(time.time() * 1000), 'sessionID': s, **x}), flush=True)
if prov == 'crewdeck':
    import urllib.request, urllib.error
    cfg = json.load(open(os.path.join(h, '.config', 'opencode', 'opencode.json')))['provider']['crewdeck']
    mod = m.split('/', 1)[1]
    assert mod in cfg['models'] and cfg['npm'] == '@ai-sdk/openai-compatible' and not claves, (mod, cfg, claves)
    q = urllib.request.Request(cfg['options']['baseURL'] + '/chat/completions', data=json.dumps({'model': mod, 'messages': [{'role': 'user', 'content': texto}]}).encode(), headers={'content-type': 'application/json'})
    try: r = json.load(urllib.request.urlopen(q, timeout=10))
    except urllib.error.HTTPError as x:
        ev('error', error={'name': 'APIError', 'data': {'message': json.load(x)['error']['message']}}); sys.exit(1)
    ev('text', part={'type': 'text', 'text': r['choices'][0]['message']['content']})
    ev('step_finish', part={'type': 'step-finish', 'reason': 'stop', 'cost': 0, 'tokens': {'input': 50, 'output': 10, 'reasoning': 0, 'cache': {'read': 0, 'write': 0}}})
    sys.exit(0)
clave = os.environ.get(VARS.get(prov, '-'), '')
if not clave or len(claves) != 1:
    ev('error', error={'name': 'ProviderAuthError', 'data': {'message': 'No API key for ' + prov}}); sys.exit(1)
if 'MALA' in clave:
    ev('error', error={'name': 'APIError', 'data': {'message': 'invalid x-api-key'}}); sys.exit(1)
if 'no-existe' in m:
    ev('error', error={'name': 'UnknownError', 'data': {'message': 'Model not found: ' + m}}); sys.exit(1)
ev('step_start', part={'type': 'step-start'})
ev('tool_use', part={'type': 'tool', 'tool': 'bash', 'state': {'status': 'completed', 'input': {'command': 'ls', 'description': 'Ver la carpeta'}, 'output': ''}})
ev('text', part={'type': 'text', 'text': 'OpenCode (' + m + '): '})
ev('text', part={'type': 'text', 'text': texto})
ev('step_finish', part={'type': 'step-finish', 'reason': 'stop', 'cost': 0.0123, 'tokens': {'input': 100, 'output': 20, 'reasoning': 5, 'cache': {'read': 0, 'write': 0}}})
""")

# Antigravity: el «agy-llavero» de verdad (sacado del Dockerfile) con un dbus-run-session, un gnome-keyring-daemon y
# un agy de mentira. El llavero de mentira guarda la clave con la que se abrió; agy exige la sesión de D-Bus.
import re as _re
_df = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'nucleo', 'imagenes', 'antigravity', 'Dockerfile')).read()
_bloque = _df[_df.index("RUN printf '%s\\n' '#!/bin/sh'"):_df.index('> /usr/local/bin/agy-llavero')]
_guion = subprocess.run(['bash', '-c', _bloque[len('RUN '):].replace('\\\n', ' ')], capture_output=True, text=True).stdout
assert _guion.startswith('#!/bin/sh') and 'dbus-run-session' in _guion, _guion
ejecutable('agy-llavero', _guion)
ejecutable('dbus-run-session', """#!/bin/sh
[ "$1" = "--" ] && shift
export DBUS_SESSION_BUS_ADDRESS=unix:path=/falso
exec "$@"
""")
ejecutable('gnome-keyring-daemon', """#!/bin/sh
[ -n "$DBUS_SESSION_BUS_ADDRESS" ] || exit 3
mkdir -p "$HOME/.local/share/keyrings"; cat > "$HOME/.local/share/keyrings/abierto-con"
""")
ejecutable('agy', """#!/usr/bin/env python3
import json, os, sys, uuid
a = sys.argv[1:]; h = os.environ['HOME']
open(os.path.join(h, 'agy-args.log'), 'a').write(json.dumps({'args': a, 'clave': bool(os.environ.get('GEMINI_API_KEY')), 'dbus': bool(os.environ.get('DBUS_SESSION_BUS_ADDRESS'))}) + '\\n')
llavero = os.path.join(h, '.local', 'share', 'keyrings')
cuenta = os.path.join(llavero, 'login.keyring')
abierto = os.path.exists(os.path.join(llavero, 'abierto-con')) and open(os.path.join(llavero, 'abierto-con')).read() == open(os.path.join(h, '.crewdeck-llavero')).read()
if a[:2] == ['login', '--no-browser']:
    if not abierto: print('Error: no secret service available'); sys.exit(1)
    print('Open this URL in a browser on another machine:\\n  https://accounts.google.com/o/oauth2/v2/auth?client_id=agy&redirect_uri=urn%3Aietf\\nPaste the authorization code: ', end='', flush=True)
    c = sys.stdin.readline().strip()
    if c != '4/0Ab-bueno': print('\\nError: invalid_grant'); sys.exit(1)
    open(cuenta, 'w').write('cuenta'); print('\\nSigned in.'); sys.exit(0)
def ev(e, **x): print(json.dumps({'event': e, **x}), flush=True)
ajustes = json.load(open(os.path.join(h, '.gemini', 'antigravity-cli', 'settings.json')))
assert ajustes['toolPermission'] == 'always-proceed' and '--dangerously-skip-permissions' in a and a[a.index('--output-format') + 1] == 'stream-json'
c = a[a.index('--conversation') + 1] if '--conversation' in a else str(uuid.uuid4())
texto = a[a.index('-p') + 1]
clave = os.environ.get('GEMINI_API_KEY', '')
con_clave = ajustes.get('modelProvider') == 'gemini'
ev('init', conversation_id=c, init={'cwd': os.getcwd(), 'permission_mode': 'always-proceed'})
if (con_clave and not clave) or (not con_clave and not (abierto and os.path.exists(cuenta))):
    ev('result', result={'conversation_id': c, 'status': 'ERROR', 'error': {'type': 'auth', 'message': 'authentication required'}}); sys.exit(1)
if 'MALA' in clave:
    ev('result', result={'conversation_id': c, 'status': 'ERROR', 'error': {'type': 'api', 'message': 'API key not valid. Please pass a valid API key.'}}); sys.exit(1)
ev('step_update', step_update={'conversation_id': c, 'step_index': 1, 'state': 'DONE', 'step_type': 'tool', 'tool_name': 'run_command', 'tool_info': {'name': 'run_command', 'parameters': {'CommandLine': 'ls'}, 'output': ''}})
r = 'Antigravity: ' + texto + (' (con clave)' if con_clave else ' (con suscripción)')
ev('step_update', step_update={'conversation_id': c, 'step_index': 2, 'state': 'ACTIVE', 'step_type': 'agent_response', 'text_delta': r[:5]})
ev('result', result={'conversation_id': c, 'status': 'SUCCESS', 'response': r, 'usage': {'input_tokens': 30, 'output_tokens': 6, 'total_tokens': 36}})
""")

# Ollama de mentira en la red (no en 127.0.0.1: desde un contenedor no se llega ahí), con la API compatible con OpenAI.
import http.server, socket, socketserver, threading
def ip_de_red():
    x = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try: x.connect(('192.0.2.1', 9)); return x.getsockname()[0]
    finally: x.close()
OLL = {'pedidos': []}
class Ollama(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def resp(self, c, v):
        b = json.dumps(v).encode(); self.send_response(c); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self):
        if self.path == '/api/version': return self.resp(200, {'version': '0.12.6'})
        if self.path == '/api/tags': return self.resp(200, {'models': [{'name': n, 'model': n, 'size': 1, 'details': {}} for n in ('qwen2.5-coder:7b', 'roto:1b')]})
        self.resp(404, {'error': 'no'})
    def do_POST(self):
        b = json.loads(self.rfile.read(int(self.headers.get('Content-Length') or 0)) or b'{}')
        if self.path == '/v1/chat/completions':
            OLL['pedidos'].append(b)
            if b['model'] == 'roto:1b': return self.resp(400, {'error': {'message': 'registry.ollama.ai/library/roto:1b does not support tools'}})
            return self.resp(200, {'choices': [{'message': {'role': 'assistant', 'content': 'Ollama (' + b['model'] + '): ' + b['messages'][-1]['content']}}]})
        self.resp(404, {'error': 'no'})
class SrvOll(socketserver.ThreadingMixIn, http.server.HTTPServer): daemon_threads = True
IP = ip_de_red()
SOLL = SrvOll(('0.0.0.0', 0), Ollama); threading.Thread(target=SOLL.serve_forever, daemon=True).start()
URL_OLL = f'http://{IP}:{SOLL.server_address[1]}'
SLOC = SrvOll(('127.0.0.1', 0), Ollama); threading.Thread(target=SLOC.serve_forever, daemon=True).start()

def casa(id_): return os.path.join(CONT, f'crewdeck-agente-{id_}', 'home')
def esperar(f, s=20):
    for _ in range(int(s * 4)):
        try:
            if f(): return True
        except Exception: pass
        time.sleep(.25)
    return False

n = Nucleo()
n.arrancar({'PATH': FBIN + ':' + os.environ['PATH']})
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, t = n.api('GET', '/api/agentes/tipos')
    g = next((x for x in t if x['tipo'] == 'gemini'), {}); c = next((x for x in t if x['tipo'] == 'codex'), {})
    ok(g.get('maneras') == ['cuenta', 'clave'] and g.get('pegar_codigo') is True and 'aistudio' in (g.get('donde_clave') or ''), f'tipos: Gemini con cuenta y clave ({g})')
    ok(c.get('maneras') == ['cuenta', 'clave'] and c.get('pegar_codigo') is False, 'Codex con cuenta (código de dispositivo) y clave')

    print('Gemini con clave')
    s, ag = n.api('POST', '/api/agentes', {'nombre': 'Gemi', 'tipo': 'gemini'})
    gid = ag.get('id')
    ok(s == 200 and esperar(lambda: n.api('GET', f'/api/agentes/{gid}')[1]['estado'] == 'funcionando'), f'creado y funcionando ({s})')
    s, r = n.api('POST', f'/api/agentes/{gid}/vincular', {'token': 'sk-proj-de-openai-0123456789abcdef'})
    ok(s == 400 and 'AIza' in r.get('error', ''), f'una clave de OpenAI en Gemini: 400 ({r})')
    s, r = n.api('POST', f'/api/agentes/{gid}/vincular', {'token': 'AIzaMALA' + 'x' * 31})
    ok(s == 400 and 'no funcionó' in r.get('error', '') and 'API key not valid' in r.get('error', ''), f'una clave que Google rechaza: 400 con su motivo ({r.get("error")})')
    ok(not os.path.exists(os.path.join(casa(gid), '.crewdeck-token')), 'y no se queda guardada')
    BUENA = 'AIza' + 'b' * 35
    s, r = n.api('POST', f'/api/agentes/{gid}/vincular', {'token': BUENA})
    ok(s == 200 and r.get('vinculado') is True, f'con una clave buena: vinculado ({s})')
    k = os.path.join(casa(gid), '.crewdeck-token')
    ok(open(k).read().strip() == BUENA and stat.S_IMODE(os.stat(k).st_mode) == 0o600, 'la clave, dentro del contenedor con permisos 600')
    ok('gemini-api-key' in open(os.path.join(casa(gid), '.gemini', 'settings.json')).read(), 'settings.json dice que entra con clave')
    s, r = n.api('POST', f'/api/agentes/{gid}/preguntar', {'texto': 'hola "comillas" $HOME `x`'})
    ok(s == 200 and r.get('texto') == 'Gemini: hola "comillas" $HOME `x` (con clave)' and not r.get('error'), f'pregunta: responde con el texto tal cual ({r.get("texto")})')
    ok('# Reglas generales' in open(os.path.join(casa(gid), '.gemini', 'GEMINI.md')).read(), 'antes del turno, sus reglas en ~/.gemini/GEMINI.md')
    logs = open(os.path.join(FALSO, 'ordenes.log')).read() + open(os.path.join(casa(gid), 'gemini-args.log')).read()
    ok(BUENA not in logs, 'la clave nunca va en los argumentos (ni de docker ni de gemini)')
    a = json.loads(open(os.path.join(casa(gid), 'gemini-args.log')).read().splitlines()[-1])['args']
    ok('--approval-mode' in a and a[a.index('--approval-mode') + 1] == 'yolo' and 'stream-json' in a, 'modo automático y stream-json')
    s, r = n.api('DELETE', f'/api/agentes/{gid}/vincular')
    ok(s == 200 and r.get('vinculado') is False and not os.path.exists(k), 'desvincular borra la clave')

    print('Gemini con la cuenta de Google')
    s, r = n.api('POST', f'/api/agentes/{gid}/acceso')
    ok(s == 200 and r.get('enlace', '').startswith('https://accounts.google.com/o/oauth2/v2/auth?') and r.get('pegar_codigo') is True, f'enlace de Google ({s} {r})')
    ok('oauth-personal' in open(os.path.join(casa(gid), '.gemini', 'settings.json')).read(), 'settings.json pasa a la cuenta de Google')
    s, r = n.api('POST', f'/api/agentes/{gid}/acceso/codigo', {'codigo': '4/0Ab-malo-malo'})
    ok(s == 400 and 'Google' in r.get('error', '') or 'no' in r.get('error', ''), f'un código malo: 400 ({r.get("error")})')
    s, r = n.api('POST', f'/api/agentes/{gid}/acceso')
    s, r = n.api('POST', f'/api/agentes/{gid}/acceso/codigo', {'codigo': '4/0Ab-bueno'})
    ok(s == 200 and r.get('vinculado') is True, f'con el código bueno: vinculado ({s} {r.get("error")})')
    s, r = n.api('POST', f'/api/agentes/{gid}/preguntar', {'texto': 'qué tal'})
    ok(r.get('texto') == 'Gemini: qué tal (con cuenta)', f'responde con la cuenta, sin clave ({r.get("texto")})')

    print('Codex con la cuenta de ChatGPT')
    s, ag = n.api('POST', '/api/agentes', {'nombre': 'Codi', 'tipo': 'codex'})
    cid = ag.get('id')
    ok(esperar(lambda: n.api('GET', f'/api/agentes/{cid}')[1]['estado'] == 'funcionando'), 'creado y funcionando')
    s, r = n.api('POST', f'/api/agentes/{cid}/acceso')
    ok(s == 200 and r.get('enlace') == 'https://auth.openai.com/codex/device' and r.get('codigo') == 'ABCD-12345' and r.get('pegar_codigo') is False, f'enlace y código de dispositivo ({r})')
    s, r = n.api('GET', f'/api/agentes/{cid}/acceso')
    ok(r == {'en_marcha': True, 'fallo': False, 'vinculado': False}, f'mientras tanto: en marcha, sin vincular ({r})')
    open(os.path.join(casa(cid), '.codex', 'aprobado'), 'w').write('')
    ok(esperar(lambda: n.api('GET', f'/api/agentes/{cid}/acceso')[1]['vinculado'], 10), 'al terminar en OpenAI: vinculado')
    s, r = n.api('POST', f'/api/agentes/{cid}/preguntar', {'texto': 'hola codex'})
    ok(r.get('texto') == 'Codex: hola codex (con cuenta)' and not r.get('error'), f'responde con la cuenta ({r.get("texto")})')
    ok('# Reglas generales' in open(os.path.join(casa(cid), '.codex', 'AGENTS.md')).read(), 'y sus reglas en ~/.codex/AGENTS.md')

    print('Codex con clave')
    s, r = n.api('DELETE', f'/api/agentes/{cid}/vincular')
    ok(r.get('vinculado') is False and not os.path.exists(os.path.join(casa(cid), '.codex', 'auth.json')), 'desvincular borra también auth.json')
    s, r = n.api('POST', f'/api/agentes/{cid}/vincular', {'token': 'sk-MALA-0123456789abcdefghij'})
    ok(s == 400 and 'Incorrect API key' in r.get('error', ''), f'una clave mala: 400 ({r.get("error")})')
    s, r = n.api('POST', f'/api/agentes/{cid}/vincular', {'token': 'sk-proj-buena-0123456789abcdefghij'})
    ok(s == 200 and r.get('vinculado'), 'una buena: vinculado')
    s, r = n.api('POST', f'/api/agentes/{cid}/preguntar', {'texto': 'otra'})
    ok(r.get('texto') == 'Codex: otra (con clave)', 'responde con CODEX_API_KEY')
    ok('sk-proj-buena' not in open(os.path.join(FALSO, 'ordenes.log')).read() + open(os.path.join(casa(cid), 'codex-args.log')).read(), 'la clave no va en los argumentos')

    print('OpenCode con clave (63b)')
    s, ag = n.api('POST', '/api/agentes', {'nombre': 'Opi', 'tipo': 'opencode'})
    oid = ag.get('id')
    ok(esperar(lambda: n.api('GET', f'/api/agentes/{oid}')[1]['estado'] == 'funcionando'), 'creado y funcionando')
    s, t = n.api('GET', '/api/agentes/tipos')
    o = next((x for x in t if x['tipo'] == 'opencode'), {})
    ok(o.get('maneras') == ['clave'] and [p['id'] for p in o.get('proveedores') or []] == ['anthropic', 'openai', 'google', 'openrouter'], f'tipo con sus proveedores ({o.get("maneras")})')
    ok(n.api('POST', f'/api/agentes/{oid}/acceso')[0] == 400, 'no tiene «iniciar sesión»')
    BUENA_OC = 'sk-ant-api03-' + 'c' * 30
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'token': BUENA_OC, 'proveedor': 'ollama', 'modelo': 'x'})
    ok(s == 400 and 'proveedor' in r.get('error', ''), f'un proveedor fuera de la lista: 400 ({r.get("error")})')
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'token': BUENA_OC, 'proveedor': 'anthropic', 'modelo': '-x; reboot'})
    ok(s == 400 and 'modelo' in r.get('error', ''), 'un modelo raro: 400')
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'token': 'sk-or-v1-' + 'c' * 30, 'proveedor': 'anthropic', 'modelo': 'claude-sonnet-5-5'})
    ok(s == 400 and 'sk-ant-' in r.get('error', ''), 'una clave de otro proveedor: 400')
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'token': 'sk-ant-MALA-' + 'c' * 30, 'proveedor': 'anthropic', 'modelo': 'claude-sonnet-5-5'})
    ok(s == 400 and 'invalid x-api-key' in r.get('error', ''), f'una clave que el proveedor rechaza: 400 con el motivo ({r.get("error")})')
    ok(not os.path.exists(os.path.join(casa(oid), '.crewdeck-token')) and not os.path.exists(os.path.join(casa(oid), '.crewdeck-modelo')), 'y no queda nada guardado')
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'token': BUENA_OC, 'proveedor': 'anthropic', 'modelo': 'anthropic/claude-sonnet-5-5'})
    ok(s == 200 and r.get('vinculado') is True, f'con todo bien: vinculado ({s} {r.get("error")})')
    ok(open(os.path.join(casa(oid), '.crewdeck-modelo')).read() == 'anthropic/claude-sonnet-5-5' and open(os.path.join(casa(oid), '.crewdeck-proveedor')).read() == 'anthropic', 'guarda el proveedor y el modelo (sin repetir «anthropic/»)')
    antes = n.api('GET', f'/api/agentes/{oid}')[1]
    s, r = n.api('POST', f'/api/agentes/{oid}/preguntar', {'texto': 'hola "oc" $HOME'})
    ok(s == 200 and r.get('texto') == 'OpenCode (anthropic/claude-sonnet-5-5): hola "oc" $HOME' and r.get('tokens') == 125 and abs(r.get('coste_usd', 0) - 0.0123) < 1e-9, f'responde, con tokens y coste ({r})')
    despues = n.api('GET', f'/api/agentes/{oid}')[1]
    ok(despues.get('tokens', 0) - antes.get('tokens', 0) == 125, f'los tokens se suman al agente ({antes.get("tokens")} → {despues.get("tokens")})')
    ok('# Reglas generales' in open(os.path.join(casa(oid), '.config', 'opencode', 'AGENTS.md')).read(), 'sus reglas en ~/.config/opencode/AGENTS.md')
    lg = [json.loads(x) for x in open(os.path.join(casa(oid), 'opencode-args.log')).read().splitlines()]
    ok(all(x['claves'] == ['ANTHROPIC_API_KEY'] for x in lg) and BUENA_OC not in json.dumps(lg) + open(os.path.join(FALSO, 'ordenes.log')).read(), 'solo la variable de su proveedor, y la clave fuera de los argumentos')
    ok(n.api('GET', f'/api/agentes/{gid}')[1].get('tokens', 0) >= 42, 'Gemini también cuenta sus tokens')
    s, r = n.api('DELETE', f'/api/agentes/{oid}/vincular')
    ok(r.get('vinculado') is False and not os.path.exists(os.path.join(casa(oid), '.crewdeck-modelo')), 'desvincular borra la clave y el modelo')

    print('Antigravity (63c)')
    s, ag = n.api('POST', '/api/agentes', {'nombre': 'Agi', 'tipo': 'antigravity'})
    aid = ag.get('id')
    ok(esperar(lambda: n.api('GET', f'/api/agentes/{aid}')[1]['estado'] == 'funcionando'), 'creado y funcionando')
    t = next((x for x in n.api('GET', '/api/agentes/tipos')[1] if x['tipo'] == 'antigravity'), {})
    ok(t.get('maneras') == ['cuenta', 'clave'] and t.get('pegar_codigo') is True and 'aistudio' in (t.get('donde_clave') or ''), 'tipo con suscripción y clave')
    s, r = n.api('POST', f'/api/agentes/{aid}/vincular', {'token': 'AIzaMALA' + 'x' * 31})
    ok(s == 400 and 'API key not valid' in r.get('error', ''), f'una clave que Google rechaza: 400 ({r.get("error")})')
    BUENA_AG = 'AIza' + 'e' * 35
    s, r = n.api('POST', f'/api/agentes/{aid}/vincular', {'token': BUENA_AG})
    ok(s == 200 and r.get('vinculado') is True, f'con una clave buena: vinculada ({s})')
    aj = json.load(open(os.path.join(casa(aid), '.gemini', 'antigravity-cli', 'settings.json')))
    ok(aj.get('modelProvider') == 'gemini' and aj.get('toolPermission') == 'always-proceed', 'sus ajustes: con clave (modelProvider gemini) y sin preguntas')
    s, r = n.api('POST', f'/api/agentes/{aid}/preguntar', {'texto': 'hola "agy" $HOME'})
    ok(r.get('texto') == 'Antigravity: hola "agy" $HOME (con clave)' and r.get('tokens') == 36, f'responde con la clave, con tokens ({r.get("texto")} {r.get("tokens")})')
    ok('# Reglas generales' in open(os.path.join(casa(aid), '.gemini', 'AGENTS.md')).read(), 'sus reglas en ~/.gemini/AGENTS.md')
    lg = [json.loads(x) for x in open(os.path.join(casa(aid), 'agy-args.log')).read().splitlines()]
    ok(all(x['dbus'] for x in lg) and BUENA_AG not in json.dumps(lg) + open(os.path.join(FALSO, 'ordenes.log')).read(), 'siempre dentro de la sesión de D-Bus, y la clave fuera de los argumentos')
    ll = os.path.join(casa(aid), '.crewdeck-llavero')
    ok(len(open(ll).read()) == 64 and stat.S_IMODE(os.stat(ll).st_mode) == 0o600, 'la clave del llavero: al azar, propia del contenedor (600)')
    n.api('DELETE', f'/api/agentes/{aid}/vincular')
    print('Antigravity con la suscripción')
    s, r = n.api('POST', f'/api/agentes/{aid}/acceso')
    ok(s == 200 and r.get('enlace', '').startswith('https://accounts.google.com/o/oauth2/v2/auth?') and r.get('pegar_codigo') is True, f'enlace de Google ({s} {r})')
    ok('modelProvider' not in json.load(open(os.path.join(casa(aid), '.gemini', 'antigravity-cli', 'settings.json'))), 'sus ajustes pasan a la cuenta')
    s, r = n.api('POST', f'/api/agentes/{aid}/acceso/codigo', {'codigo': '4/0Ab-malo'})
    ok(s == 400 and not os.path.exists(os.path.join(casa(aid), '.crewdeck-cuenta-agy')), f'un código malo: 400 y sin marca ({r.get("error")})')
    n.api('POST', f'/api/agentes/{aid}/acceso')
    s, r = n.api('POST', f'/api/agentes/{aid}/acceso/codigo', {'codigo': '4/0Ab-bueno'})
    ok(s == 200 and r.get('vinculado') is True and os.path.exists(os.path.join(casa(aid), '.local', 'share', 'keyrings', 'login.keyring')), f'con el código bueno: vinculada, con la cuenta en el llavero ({s} {r.get("error")})')
    s, r = n.api('POST', f'/api/agentes/{aid}/preguntar', {'texto': 'qué tal'})
    ok(r.get('texto') == 'Antigravity: qué tal (con suscripción)', f'responde con la suscripción ({r.get("texto")})')
    s, r = n.api('DELETE', f'/api/agentes/{aid}/vincular')
    ok(r.get('vinculado') is False and not os.path.exists(os.path.join(casa(aid), '.local', 'share', 'keyrings', 'login.keyring')), 'desvincular borra la marca y la cuenta del llavero')

    print('OpenCode con la IA local (63)')
    s, sv = n.api('POST', '/api/ia-local/servidores', {'url': URL_OLL, 'nombre': 'Ollama de la red'})
    ok(s == 201, f'un Ollama de la red de casa ({s} {sv})')
    SV = sv.get('id')
    s, sl = n.api('POST', '/api/ia-local/servidores', {'url': f'http://127.0.0.1:{SLOC.server_address[1]}', 'nombre': 'Ollama de dentro'})
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'proveedor': 'ia_local', 'servidor': sl.get('id'), 'modelo': 'qwen2.5-coder:7b'})
    ok(s == 400 and 'solo dentro de su equipo' in r.get('error', ''), f'uno que escucha en 127.0.0.1: 400, el contenedor no llega ({r.get("error")})')
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'proveedor': 'ia_local', 'servidor': SV, 'modelo': 'gemma3:4b'})
    ok(s == 400 and 'no está bajado' in r.get('error', ''), f'un modelo que no está bajado: 400 ({r.get("error")})')
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'proveedor': 'ia_local', 'servidor': SV, 'modelo': 'roto:1b'})
    ok(s == 400 and 'does not support tools' in r.get('error', '') and not os.path.exists(os.path.join(casa(oid), '.config', 'opencode', 'opencode.json')), f'un modelo que falla en la prueba: 400 con el motivo, y no queda nada ({r.get("error")})')
    ok(n.api('GET', f'/api/agentes/{oid}')[1].get('ia_local') is None, 'ni queda anotado')
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'proveedor': 'ia_local', 'servidor': SV, 'modelo': 'qwen2.5-coder:7b'})
    ok(s == 200 and r.get('vinculado') is True and (r.get('ia_local') or {}).get('modelo') == 'qwen2.5-coder:7b', f'con un modelo bueno: vinculado, sin clave ({s} {r.get("error")} {r.get("ia_local")})')
    cfg = json.load(open(os.path.join(casa(oid), '.config', 'opencode', 'opencode.json')))
    ok(cfg['provider']['crewdeck']['options']['baseURL'] == URL_OLL + '/v1' and open(os.path.join(casa(oid), '.crewdeck-modelo')).read() == 'crewdeck/qwen2.5-coder:7b' and not os.path.exists(os.path.join(casa(oid), '.crewdeck-token')), 'su opencode.json apunta al Ollama; modelo «crewdeck/…» y sin clave')
    s, r = n.api('POST', f'/api/agentes/{oid}/preguntar', {'texto': 'hola local'})
    ok(s == 200 and r.get('texto') == 'Ollama (qwen2.5-coder:7b): hola local' and r.get('coste_usd') == 0, f'responde con la IA local, sin coste ({r})')
    s, r = n.api('DELETE', f'/api/ia-local/servidores/{SV}')
    ok(s == 409 and 'Opi' in r.get('error', ''), f'el Ollama no se quita mientras OpenCode lo usa ({r.get("error")})')
    s, r = n.api('POST', f'/api/agentes/{oid}/vincular', {'token': BUENA_OC, 'proveedor': 'anthropic', 'modelo': 'claude-sonnet-5-5'})
    ok(s == 200 and r.get('ia_local') is None and not os.path.exists(os.path.join(casa(oid), '.config', 'opencode', 'opencode.json')), 'cambiar a una clave suelta la IA local')
    n.api('POST', f'/api/agentes/{oid}/vincular', {'proveedor': 'ia_local', 'servidor': SV, 'modelo': 'qwen2.5-coder:7b'})
    s, r = n.api('DELETE', f'/api/agentes/{oid}/vincular')
    ok(r.get('vinculado') is False and r.get('ia_local') is None and n.api('DELETE', f'/api/ia-local/servidores/{SV}')[0] == 200, 'desvincular la suelta y el Ollama ya se puede quitar')

    print('Codex sin el código de dispositivo activado')
    n.api('DELETE', f'/api/agentes/{cid}/vincular')
    open(os.path.join(casa(cid), '.codex', 'sin-dispositivo'), 'w').write('')
    s, r = n.api('POST', f'/api/agentes/{cid}/acceso')
    ok(s == 502 and 'Seguridad' in r.get('error', ''), f'explica dónde activarlo ({s} {r.get("error")})')
finally:
    n.parar()
print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'))
sys.exit(1 if fallos else 0)
