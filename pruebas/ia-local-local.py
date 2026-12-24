# Prueba de la IA local (encargo 64) con un núcleo de verdad, un Ollama de mentira (HTTP en Python) y un `docker` de mentira.
#   python3 -I pruebas/ia-local-local.py <binario crewdeck x86_64>
# Instalar (órdenes de docker según la GPU, Open WebUI, el fallo sin internet), bajar y borrar modelos con su avance,
# «Usar como agente» en una sala, que conteste en la sala y en «Probar» con las reglas como mensaje de sistema,
# Ollama caído, cambiar el modelo, reinicio, quitar con agentes (409), encontrar uno ya instalado y añadirlo.
# El Ollama de verdad (y con GPU) va en la VM.
import http.cookiejar, http.server, json, os, secrets, socketserver, subprocess, sys, tempfile, threading, time, urllib.error, urllib.request

BIN, PUERTO, PUERTO_OLLAMA = sys.argv[1], 18464, 18435
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-ia64-')
URL_OLLAMA = f'http://127.0.0.1:{PUERTO_OLLAMA}'
class Nucleo:
    def __init__(self):
        self.u = f'http://127.0.0.1:{PUERTO}'
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.log = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
    def arrancar(self, extra=None):
        env = {'PATH': FALSO + ':' + os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO), 'CREWDECK_OLLAMA_URL': URL_OLLAMA, **(extra or {})}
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

# docker de mentira: apunta cada orden en ordenes.log. Con «pull-falla», el pull falla como sin internet.
FALSO = os.path.join(DATOS, 'falso')
os.makedirs(FALSO)
with open(os.path.join(FALSO, 'docker'), 'w') as f:
    f.write(f"""#!/usr/bin/env python3
import json, os, sys
F = {FALSO!r}
a = sys.argv[1:]
open(os.path.join(F, 'ordenes.log'), 'a').write(json.dumps(a) + '\\n')
if a[:1] == ['pull'] and os.path.exists(os.path.join(F, 'pull-falla')):
    print('Error response from daemon: Get "https://registry-1.docker.io/v2/": dial tcp: lookup registry-1.docker.io: no such host', file=sys.stderr); sys.exit(1)
if a[:1] == ['info']:
    print('{{}}'); sys.exit(0)
if a[:1] == ['inspect'] or a[:1] == ['image']:
    print('Error: No such object', file=sys.stderr); sys.exit(1)
if a[:2] == ['network', 'create'] and os.path.exists(os.path.join(F, 'red')):
    print('Error response from daemon: network with name crewdeck-ia already exists', file=sys.stderr); sys.exit(1)
if a[:2] == ['network', 'create']:
    open(os.path.join(F, 'red'), 'w').close()
print('abc123'); sys.exit(0)
""")
os.chmod(os.path.join(FALSO, 'docker'), 0o755)
# Sin «docker info», que es de la detección de la GPU.
ordenes = lambda: [x for x in (json.loads(l) for l in open(os.path.join(FALSO, 'ordenes.log'))) if x[:1] != ['info']] if os.path.exists(os.path.join(FALSO, 'ordenes.log')) else []

# Ollama de mentira: /api/version, /api/tags, /api/pull (avance en líneas), /api/delete y /api/chat (en trozos).
OL = {'modelos': {}, 'chats': []}
class Ollama(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def responder(self, codigo, v):
        b = json.dumps(v).encode()
        self.send_response(codigo); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def lineas(self, l, pausa=0):
        self.send_response(200); self.send_header('Content-Type', 'application/x-ndjson'); self.send_header('Transfer-Encoding', 'chunked'); self.end_headers()
        for v in l:
            b = (json.dumps(v) + '\n').encode()
            self.wfile.write(b'%x\r\n%s\r\n' % (len(b), b)); self.wfile.flush()
            time.sleep(pausa)
        self.wfile.write(b'0\r\n\r\n'); self.wfile.flush()
    def cuerpo(self):
        n = int(self.headers.get('Content-Length') or 0)
        return json.loads(self.rfile.read(n) or b'{}')
    def do_GET(self):
        if self.path == '/api/version': return self.responder(200, {'version': '0.12.6'})
        if self.path == '/api/tags': return self.responder(200, {'models': [{'name': n, 'model': n, 'size': t, 'details': {'family': 'llama', 'parameter_size': '3.2B', 'quantization_level': 'Q4_K_M'}} for n, t in OL['modelos'].items()]})
        self.responder(404, {'error': 'no existe'})
    def do_DELETE(self):
        if self.path == '/api/delete':
            m = self.cuerpo().get('model')
            if m not in OL['modelos']: return self.responder(404, {'error': f"model '{m}' not found"})
            del OL['modelos'][m]; return self.responder(200, {})
        self.responder(404, {'error': 'no existe'})
    def do_POST(self):
        b = self.cuerpo()
        if self.path == '/api/pull':
            m = b.get('model')
            if m == 'no-existe:1b': return self.lineas([{'status': 'pulling manifest'}, {'error': 'pull model manifest: file does not exist'}])
            total = 2_000_000_000
            l = [{'status': 'pulling manifest'}] + [{'status': 'pulling 6a0746a1ec1a', 'digest': 'sha256:6a07', 'total': total, 'completed': total * i // 8} for i in range(1, 9)] + [{'status': 'verifying sha256 digest'}, {'status': 'writing manifest'}, {'status': 'success'}]
            self.lineas(l, .35)
            OL['modelos'][m] = total
            return
        if self.path == '/api/chat':
            OL['chats'].append(b)
            m = b.get('model')
            if m not in OL['modelos']: return self.responder(404, {'error': f"model '{m}' not found, try pulling it first"})
            ultimo = b['messages'][-1]['content'].strip().splitlines()[-1]
            trozos = ['<think>razono un poco', '</think>', 'Hola, soy ', m, '. Me llegó: ', ultimo]
            return self.lineas([{'model': m, 'message': {'role': 'assistant', 'content': t}, 'done': False} for t in trozos] + [{'model': m, 'message': {'role': 'assistant', 'content': ''}, 'done': True, 'total_duration': 1_234_000_000}], .05)
        self.responder(404, {'error': 'no existe'})
class Servidor(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True
    def handle_error(self, *a): pass  # curl corta conexiones al terminar: no es un fallo
OLS = {'s': None}
def ollama_arriba():
    if OLS['s']: return
    OLS['s'] = Servidor(('127.0.0.1', PUERTO_OLLAMA), Ollama)
    threading.Thread(target=OLS['s'].serve_forever, daemon=True).start()
def ollama_abajo():
    if not OLS['s']: return
    OLS['s'].shutdown(); OLS['s'].server_close(); OLS['s'] = None

def ia(): return n.api('GET', '/api/ia-local')[1]
def esperar(cond, segundos=30):
    for _ in range(segundos * 4):
        d = ia()
        if cond(d): return d
        time.sleep(.25)
    return d
def mensajes(sala): return n.api('GET', f'/api/salas/{sala}/mensajes')[1]['mensajes']

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})

    print('Complementos y estado inicial')
    c = next(x for x in n.api('GET', '/api/complementos')[1]['complementos'] if x['id'] == 'ia-local')
    ok(c['enlace'] == '#/ajustes/ia-local' and c['instalable'] is False and 'Ajustes → IA local' in c['nota'], f'el complemento lleva a Ajustes → IA local ({c["nota"]})')
    d = ia()
    ok(d['servidores'] == [] and d['detectado'] is None and d['destinos'][0]['id'] == 0 and len(d['sugeridos']) == 5, 'sin Ollama: lista vacía, nada encontrado, se puede instalar aquí y hay sugeridos')
    s, r = n.api('POST', '/api/ia-local/servidores', {'nombre': 'Lejos', 'url': 'http://8.8.8.8:11434'})
    ok(s == 400 and 'casa' in r['error'], f'una dirección de fuera: 400 ({r.get("error")})')
    s, r = n.api('POST', '/api/ia-local/servidores', {'url': URL_OLLAMA})
    ok(s == 502 and 'No contesta' in r['error'], f'una dirección donde no hay Ollama: 502 ({r.get("error")})')
    s, g = n.api('GET', '/api/ia-local/gpu?equipo=0')
    ok(s == 200 and g['uso'] in ('cpu', 'nvidia', 'amd') and g['imagen'].startswith('ollama/ollama:0.12.6'), f'detecta la GPU de este equipo ({g.get("uso")}, {g.get("nombre")}, {g.get("imagen")})')
    ok(n.api('GET', '/api/ia-local/gpu?equipo=99')[0] == 400, 'GPU de un equipo que no existe: 400')

    print('Instalar')
    ok(n.api('POST', '/api/ia-local/instalar', {'equipo': 0, 'webui': True})[0] == 403, 'sin contraseña: 403')
    open(os.path.join(FALSO, 'pull-falla'), 'w').close()
    s, r = n.api('POST', '/api/ia-local/instalar', {'equipo': 0, 'webui': True, 'mi_contrasena': CLAVE})
    ok(s == 202 and r['estado'] == 'preparando', 'empieza en segundo plano')
    d = esperar(lambda d: d['servidores'] and d['servidores'][0]['estado'] != 'preparando')
    sv = d['servidores'][0]
    ok(sv['estado'] == 'error' and 'no such host' in (sv['error'] or ''), f'sin internet: error con el motivo ({sv["error"]})')
    os.remove(os.path.join(FALSO, 'pull-falla'))
    os.remove(os.path.join(FALSO, 'ordenes.log'))
    s, r = n.api('POST', '/api/ia-local/instalar', {'equipo': 0, 'webui': True, 'mi_contrasena': CLAVE})
    ok(s == 202 and r['id'] == sv['id'], 'reintentar en el mismo equipo usa la misma fila')
    ok(n.api('POST', '/api/ia-local/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})[0] == 409, 'otra vez mientras se instala: 409')
    # Ollama «arranca» cuando docker run termina: aquí lo levantamos nosotros.
    for _ in range(40):
        if any(o[:1] == ['run'] for o in ordenes()): break
        time.sleep(.25)
    ollama_arriba()
    d = esperar(lambda d: d['servidores'][0]['estado'] != 'preparando')
    sv = d['servidores'][0]
    ok(sv['estado'] == 'lista' and sv['responde'] and sv['version'] == '0.12.6' and sv['instalado'] and sv['webui'] and sv['equipo'] == 0, f'lista y responde ({sv["estado"]}, {sv.get("error")})')
    ok(sv['gpu'] == g['uso'] and sv['url'] == URL_OLLAMA and sv['webui_puerto'] == 3080 and sv['webui_host'] is None, 'con su GPU, su dirección y Open WebUI en el 3080')
    o = ordenes()
    ok(o[0] == ['pull', g['imagen']] and o[1] == ['pull', 'ghcr.io/open-webui/open-webui:v0.14.3'], 'baja las imágenes fijadas (Ollama según la GPU y Open WebUI)')
    ok(['network', 'create', 'crewdeck-ia'] in o and ['rm', '-f', 'crewdeck-ollama'] in o, 'prepara la red y quita un contenedor viejo')
    runs = [x for x in o if x[:1] == ['run']]
    ok(len(runs) == 2 and '127.0.0.1:11434:11434' in runs[0] and 'crewdeck-ollama:/root/.ollama' in runs[0] and runs[0][-1] == g['imagen'], 'Ollama solo para este equipo (127.0.0.1) y con su volumen')
    ok(('--gpus' in runs[0]) == (g['uso'] == 'nvidia') and ('--device' in runs[0]) == (g['uso'] == 'amd'), 'las opciones de GPU según lo detectado')
    ok('OLLAMA_BASE_URL=http://crewdeck-ollama:11434' in runs[1] and '127.0.0.1:3080:8080' in runs[1] and '--network' in runs[1], 'Open WebUI solo en 127.0.0.1, en la misma red de Docker, hablando con Ollama')
    ok(runs[1][-1] == 'ghcr.io/open-webui/open-webui:v0.14.3', 'con la imagen fijada de Open WebUI (v0.14.3)')
    acc = next((a for a in n.api('GET', '/api/accesos')[1]['accesos'] if a['nombre'] == 'Open WebUI'), None)
    ok(acc and acc['tipo'] == 'contenedor' and acc['puerto'] == 3080 and acc['contenedor'] == 'crewdeck-open-webui' and sv['webui_acceso'] == acc['id'], f'se abre por el intermediario: un acceso de Mis apps de contenedor ({acc})')
    ACC = acc and acc['id']
    ok(n.api('POST', '/api/ia-local/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})[0] == 409, 'ya instalado en ese equipo: 409')
    ok(ia()['detectado'] is None, 'el Ollama de este servidor ya está en la lista: no sale como encontrado')

    print('Modelos')
    SID = sv['id']
    ok(sv['modelos'] == [], 'sin modelos todavía')
    for malo in ['', '../x', 'a b', 'x;reboot']:
        ok(n.api('POST', f'/api/ia-local/servidores/{SID}/modelos', {'modelo': malo})[0] == 400, f'nombre de modelo malo «{malo}»: 400')
    s, r = n.api('POST', f'/api/ia-local/servidores/{SID}/modelos', {'modelo': 'llama3.2:3b'})
    ok(s == 202 and r['estado'] == 'bajando', 'bajar llama3.2:3b empieza')
    ok(n.api('POST', f'/api/ia-local/servidores/{SID}/modelos', {'modelo': 'gemma3:4b'})[0] == 409, 'otro a la vez en el mismo Ollama: 409')
    d = esperar(lambda d: (d['servidores'][0]['bajando'] or {}).get('total', 0) > 0, 10)
    b = d['servidores'][0]['bajando']
    ok(b['estado'] == 'bajando' and b['modelo'] == 'llama3.2:3b' and b['total'] == 2_000_000_000 and 0 < b['completado'] <= b['total'], f'se ve el avance ({b})')
    d = esperar(lambda d: d['servidores'][0]['bajando']['estado'] != 'bajando')
    sv = d['servidores'][0]
    ok(sv['bajando']['estado'] == 'lista' and [m['nombre'] for m in sv['modelos']] == ['llama3.2:3b'] and sv['modelos'][0]['tam'] == 2_000_000_000 and sv['modelos'][0]['parametros'] == '3.2B', 'bajado: sale en la lista con su tamaño y parámetros')
    n.api('POST', f'/api/ia-local/servidores/{SID}/modelos', {'modelo': 'no-existe:1b'})
    d = esperar(lambda d: d['servidores'][0]['bajando']['estado'] != 'bajando')
    b = d['servidores'][0]['bajando']
    ok(b['estado'] == 'error' and 'file does not exist' in b['error'], f'uno que no existe: error con lo que dijo Ollama ({b.get("error")})')

    print('Usar como agente')
    s, sala = n.api('POST', '/api/salas', {'nombre': 'General'})
    ok(s == 200, 'una sala')
    SALA = sala['id']
    ok(n.api('POST', '/api/ia-local/agentes', {'servidor': SID, 'modelo': 'gemma3:4b', 'nombre': 'Lumi', 'salas': [SALA]})[0] == 400, 'con un modelo que no está bajado: 400')
    ok(n.api('POST', '/api/ia-local/agentes', {'servidor': SID, 'modelo': 'llama3.2:3b', 'nombre': 'Lu/mi', 'salas': []})[0] == 400, 'con un nombre malo: 400')
    ok(n.api('POST', '/api/ia-local/agentes', {'servidor': SID, 'modelo': 'llama3.2:3b', 'nombre': 'Lumi', 'salas': [999]})[0] == 400, 'con una sala que no existe: 400')
    ok(n.api('POST', '/api/agentes', {'nombre': 'Otro', 'tipo': 'ollama'})[0] == 400, 'por la ruta de siempre no se crea un agente ollama (necesita servidor y modelo)')
    s, a = n.api('POST', '/api/ia-local/agentes', {'servidor': SID, 'modelo': 'llama3.2:3b', 'nombre': 'Lumi', 'salas': [SALA]})
    ok(s == 201 and a['tipo'] == 'ollama' and a['tipo_nombre'] == 'IA local (Ollama)' and a['estado'] == 'funcionando' and a['vinculado'], f'creado, funcionando y sin cuenta que vincular ({s}, {a.get("estado") if isinstance(a, dict) else a})')
    AID = a['id']
    ok(a['local'] == {'servidor': SID, 'servidor_nombre': sv['nombre'], 'url': URL_OLLAMA, 'modelo': 'llama3.2:3b'}, 'con su modelo y su servidor')
    ok(n.api('POST', '/api/ia-local/agentes', {'servidor': SID, 'modelo': 'llama3.2:3b', 'nombre': 'Lumi'})[0] == 409, 'otro con el mismo nombre: 409')
    sala = next(x for x in n.api('GET', '/api/salas')[1] if x['id'] == SALA)
    ok(any(x['id'] == AID for x in sala['agentes']), 'está en la sala')
    for ruta in ['encender', 'apagar', 'vincular', 'reintentar']:
        s, r = n.api('POST', f'/api/agentes/{AID}/{ruta}', {'token': 'x' * 30})
        ok(s == 400 and 'IA local' in r['error'], f'{ruta}: 400 (no tiene contenedor ni cuenta)')
    ok(not any(f'crewdeck-agente-{AID}' in ' '.join(x) and x[:1] in (['run'], ['build'], ['create']) for x in ordenes()), 'no se creó ningún contenedor para el agente')
    n.api('PUT', f'/api/agentes/{AID}/reglas', {'texto': 'Habla como un pirata amable.'})
    s, r = n.api('POST', f'/api/agentes/{AID}/preguntar', {'texto': '¿Qué tal estás?'})
    ok(s == 200 and r['texto'] == 'Hola, soy llama3.2:3b. Me llegó: ¿Qué tal estás?' and r['coste_usd'] == 0 and r['duracion_ms'] == 1234, f'Probar: contesta sin el <think> y con la duración de Ollama ({r})')
    ch = OL['chats'][-1]
    sistema = ch['messages'][0]
    ok(ch['model'] == 'llama3.2:3b' and ch['stream'] is True and sistema['role'] == 'system', 'pide /api/chat con stream y un mensaje de sistema')
    ok(sistema['content'].startswith('Eres Lumi') and 'Habla como un pirata amable.' in sistema['content'] and 'Nunca abras ni leas' in sistema['content'], 'el sistema lleva quién es, las reglas generales y las suyas')
    s, r = n.api('POST', f'/api/salas/{SALA}/mensajes', {'texto': 'Hola Lumi, ¿me ayudas?', 'para': [AID]})
    ok(s == 200, 'escribirle en la sala')
    m = None
    for _ in range(80):
        m = next((x for x in mensajes(SALA) if x['de']['tipo'] == 'agente' and x['de']['id'] == AID), None)
        if m: break
        time.sleep(.25)
    ok(m and m['texto'] == 'Hola, soy llama3.2:3b. Me llegó: [admin → ti]: Hola Lumi, ¿me ayudas?' and m['tipo'] != 'error', f'contesta en la sala ({m and m["texto"]})')
    ok('Sala «General». Eres Lumi.' in OL['chats'][-1]['messages'][1]['content'], 'recibe el texto de la sala como los demás agentes')
    a = n.api('GET', f'/api/agentes/{AID}')[1]
    ok(a['preguntas'] == 2 and a['coste_usd'] == 0, f'cuenta sus turnos y no cuesta ({a["preguntas"]})')

    print('Cambiar y borrar modelos')
    ok(n.api('PUT', f'/api/ia-local/agentes/{AID}', {'modelo': 'llama3.2:1b'})[0] == 400, 'cambiar a uno no bajado: 400')
    n.api('POST', f'/api/ia-local/servidores/{SID}/modelos', {'modelo': 'llama3.2:1b'})
    esperar(lambda d: d['servidores'][0]['bajando']['estado'] != 'bajando')
    s, a = n.api('PUT', f'/api/ia-local/agentes/{AID}', {'modelo': 'llama3.2:1b'})
    ok(s == 200 and a['local']['modelo'] == 'llama3.2:1b', 'cambiar el modelo')
    s, r = n.api('DELETE', f'/api/ia-local/servidores/{SID}/modelos?modelo=llama3.2:1b')
    ok(s == 409 and 'Lumi' in r['error'], f'borrar el modelo que usa un agente: 409 ({r.get("error")})')
    s, r = n.api('DELETE', f'/api/ia-local/servidores/{SID}/modelos?modelo=llama3.2:3b')
    ok(s == 200 and 'llama3.2:3b' not in OL['modelos'], 'borrar uno libre')
    ok([m['nombre'] for m in ia()['servidores'][0]['modelos']] == ['llama3.2:1b'], 'y sale de la lista')

    print('Ollama caído')
    ollama_abajo()
    time.sleep(10.5)  # la versión se guarda 10 s
    a = n.api('GET', f'/api/agentes/{AID}')[1]
    ok(a['estado'] == 'sin_conexion', f'el agente sale «sin conexión» ({a["estado"]})')
    sv = ia()['servidores'][0]
    ok(not sv['responde'] and sv['modelos'] == [], 'el servidor no responde')
    s, r = n.api('POST', f'/api/agentes/{AID}/preguntar', {'texto': 'hola'})
    ok(s == 409 and 'no responde el Ollama' in r['error'], f'Probar: 409 con el motivo ({r.get("error")})')
    n.api('POST', f'/api/salas/{SALA}/mensajes', {'texto': '¿Sigues ahí?', 'para': [AID]})
    m = None
    for _ in range(40):
        m = next((x for x in mensajes(SALA) if 'no puede hablar con su IA local' in x['texto']), None)
        if m: break
        time.sleep(.25)
    ok(m is not None, f'la sala lo dice ({m and m["texto"]})')
    ollama_arriba()

    print('Reiniciar')
    n.parar(); n.arrancar()
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    a = n.api('GET', f'/api/agentes/{AID}')[1]
    sv = ia()['servidores'][0]
    ok(a['estado'] == 'funcionando' and a['local']['modelo'] == 'llama3.2:1b' and sv['estado'] == 'lista' and sv['agentes'] == [{'id': AID, 'nombre': 'Lumi', 'modelo': 'llama3.2:1b'}], 'tras reiniciar sigue todo (y el servidor sabe qué agentes lo usan)')
    ok(not any(f'crewdeck-agente-{AID}' in ' '.join(x) and x[:1] in (['run'], ['build'], ['create']) for x in ordenes()), 'al arrancar no intenta crearle un contenedor')

    print('Quitar')
    s, r = n.api('DELETE', f'/api/ia-local/servidores/{SID}')
    ok(s == 409 and 'Lumi' in r['error'], f'quitar con un agente que lo usa: 409 ({r.get("error")})')
    ok(n.api('DELETE', f'/api/agentes/{AID}')[0] == 200, 'borrar el agente')
    ok(ia()['servidores'][0]['agentes'] == [], 'y ya no lo usa nadie')
    sala = next(x for x in n.api('GET', '/api/salas')[1] if x['id'] == SALA)
    ok(not any(x['id'] == AID for x in sala['agentes']), 'salió de la sala')

    print('Agente nuevo con un «no responde» reciente en la caché (la carrera vista en la VM)')
    ollama_abajo()
    time.sleep(10.5)  # que caduque el «responde» guardado
    ok(not ia()['servidores'][0]['responde'], 'el núcleo guarda «no responde»')
    ollama_arriba()  # vuelve, pero la caché aún dice que no (10 s)
    s, a2 = n.api('POST', '/api/ia-local/agentes', {'servidor': SID, 'modelo': 'llama3.2:1b', 'nombre': 'Nube', 'salas': [SALA]})
    ok(s == 201 and a2['id'] > AID, f'el id de un agente borrado no se repite ({AID} → {a2.get("id")})')
    n.api('POST', f'/api/salas/{SALA}/mensajes', {'texto': 'Hola Nube', 'para': [a2['id']]})
    m = None
    for _ in range(80):
        m = next((x for x in mensajes(SALA) if (x['de']['tipo'] == 'agente' and x['de']['id'] == a2['id']) or 'Nube no puede hablar' in x['texto']), None)
        if m: break
        time.sleep(.25)
    ok(m and m['de']['tipo'] == 'agente' and m['texto'].endswith('Hola Nube'), f'contesta en seguida, sin perder el turno ({m and m["texto"]})')
    ok(n.api('DELETE', f'/api/agentes/{a2["id"]}')[0] == 200, 'borrarlo también')
    s, a3 = n.api('POST', '/api/ia-local/agentes', {'servidor': SID, 'modelo': 'llama3.2:1b', 'nombre': 'Nube', 'salas': []})
    ok(s == 201 and a3['id'] > a2['id'], f'y el siguiente tampoco repite ({a3.get("id")})')
    n.api('DELETE', f'/api/agentes/{a3["id"]}')
    os.remove(os.path.join(FALSO, 'ordenes.log'))
    s, r = n.api('DELETE', f'/api/ia-local/servidores/{SID}')
    ok(s == 200 and r['volumenes'] is True, 'quitar: avisa de que los modelos se quedan')
    ok(['rm', '-f', 'crewdeck-open-webui'] in ordenes() and ['rm', '-f', 'crewdeck-ollama'] in ordenes() and not any(x[:2] == ['volume', 'rm'] for x in ordenes()), 'borra los dos contenedores y no los volúmenes')
    ok(not any(a['id'] == ACC for a in n.api('GET', '/api/accesos')[1]['accesos']), 'y el acceso de Open WebUI en Mis apps')

    print('Encontrar uno ya instalado')
    d = ia()
    ok(d['servidores'] == [] and d['detectado'] == {'url': URL_OLLAMA, 'version': '0.12.6'}, f'encuentra el Ollama de este servidor ({d["detectado"]})')
    s, r = n.api('POST', '/api/ia-local/servidores', {'nombre': 'Ollama de este servidor', 'url': URL_OLLAMA + '/'})
    ok(s == 201 and r['url'] == URL_OLLAMA, 'añadirlo')
    ok(n.api('POST', '/api/ia-local/servidores', {'url': URL_OLLAMA})[0] == 409, 'otra vez: 409')
    d = ia()
    sv = d['servidores'][0]
    ok(d['detectado'] is None and sv['instalado'] is False and sv['equipo'] == 0 and [m['nombre'] for m in sv['modelos']] == ['llama3.2:1b'], 'sale como añadido, con sus modelos')
    ok(n.api('POST', '/api/ia-local/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})[0] == 409, 'instalar encima de uno añadido: 409')
    os.remove(os.path.join(FALSO, 'ordenes.log'))
    ok(n.api('DELETE', f'/api/ia-local/servidores/{sv["id"]}')[0] == 200 and not ordenes(), 'quitar uno añadido no toca Docker')

    t = json.dumps(n.api('GET', '/api/bitacora?tipo=sistema')[1], ensure_ascii=False)
    ok(all(x in t for x in ['mandó instalar Ollama y Open WebUI', 'Ollama listo en', 'No se pudo instalar Ollama', 'mandó bajar el modelo llama3.2:3b', 'Modelo llama3.2:3b bajado', 'creó el agente de IA local «Lumi»', 'cambió el modelo de «Lumi»', 'borró el modelo llama3.2:3b', 'quitó el Ollama', 'añadió el Ollama']), 'todo queda en la bitácora')
except Exception:
    import traceback; traceback.print_exc(); fallos += 1
finally:
    n.parar()
    ollama_abajo()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
