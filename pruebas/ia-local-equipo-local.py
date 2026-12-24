# Prueba de la IA local en otro equipo (encargo 64, respuestas del proyecto del 2026-12-21) con un núcleo de verdad,
# un `ssh` de mentira en el PATH, un Ollama de mentira y un receptor UDP del paquete mágico.
#   python3 -I pruebas/ia-local-equipo-local.py <binario crewdeck x86_64>
# - Al instalar en otro equipo hay que elegir: «red» (puerto 11434 en la red) o «crewdeck» (127.0.0.1 de ese equipo y
#   un túnel `ssh -N -L` con la llave de Crewdeck, que se vuelve a abrir si se cae).
# - Si a su agente le llega un turno y Ollama no responde: Wake-on-LAN, «Encendiendo el equipo de la IA…» en la sala
#   y la respuesta cuando arranca.
# - Apagado tras N minutos sin usar la IA (aquí un «minuto» dura 1 s) con `sudo -n systemctl poweroff`, los botones
#   Encender y Apagar, y que este servidor (equipo 0) nunca se apaga.
# Los equipos «remotos»: gpu-red en 127.0.0.2 (por eso, al ser loopback, Crewdeck no lo apaga nunca), gpu-tunel como
# «gpu-tunel.casa» (un nombre que no es de_casa: con túnel vale) y yo-mismo como «yo.casa», que responde con el
# /etc/machine-id de este equipo (es este servidor vinculado por la red: no se apaga). El ssh de mentira traduce esos
# nombres a 127.0.0.3 y 127.0.0.4; el Ollama de mentira escucha en 0.0.0.0:11434 y sabe por qué dirección le llegan.
# El ssh de mentira hace de túnel de verdad (reenvía TCP) y apunta cada orden.
import http.cookiejar, http.server, json, os, secrets, socket, socketserver, subprocess, sys, tempfile, threading, time, urllib.error, urllib.request

BIN, PUERTO, PUERTO_LOCAL, PUERTO_WOL = sys.argv[1], 18465, 18436, 18409
RED_HOST, TUNEL_HOST, YO_HOST = '127.0.0.2', '127.0.0.3', '127.0.0.4'
TUNEL_NOMBRE, YO_NOMBRE = 'gpu-tunel.casa', 'yo.casa'
MAC = 'aa:bb:cc:dd:ee:03'
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-ia64e-')
FALSO = os.path.join(DATOS, 'falso')
os.makedirs(FALSO)
apagado = lambda h: os.path.join(FALSO, f'apagado-{h}')

# ssh de mentira. Túnel (-N -L): reenvía 127.0.0.1:P → <host>:11434 y se cae si el equipo «se apaga».
# Órdenes (`-- orden`): docker, la GPU, sudo -n -l (con «sin-sudo», pide contraseña) y el apagado (crea «apagado-<host>»).
with open(os.path.join(FALSO, 'ssh'), 'w') as f:
    f.write(f"""#!/usr/bin/env python3
import json, os, socket, sys, threading, time
F = {FALSO!r}
a = sys.argv[1:]
open(os.path.join(F, 'ssh.log'), 'a').write(json.dumps(a) + '\\n')
destino = next((x for x in a if '@' in x), '')
nombre = destino.split('@', 1)[1] if destino else ''
host = {{'gpu-tunel.casa': '127.0.0.3', 'yo.casa': '127.0.0.4'}}.get(nombre, nombre)
apagado = os.path.join(F, 'apagado-' + host)
if os.path.exists(apagado):
    print(f'ssh: connect to host {{host}} port 22: No route to host', file=sys.stderr); sys.exit(255)
if '-N' in a and '-L' in a:
    l = a[a.index('-L') + 1].split(':')
    s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try: s.bind((l[0], int(l[1]))); s.listen(16)
    except OSError: print('bind: Address already in use', file=sys.stderr); print('Could not request local forwarding.', file=sys.stderr); sys.exit(255)
    open(os.path.join(F, 'tunel-' + host + '.pid'), 'w').write(str(os.getpid()))
    def tubo(x, y):
        try:
            while True:
                b = x.recv(65536)
                if not b: break
                y.sendall(b)
        except OSError: pass
        for z in (x, y):
            try: z.shutdown(socket.SHUT_RDWR)
            except OSError: pass
    def atender():
        while True:
            c, _ = s.accept()
            try: r = socket.create_connection((host, int(l[3])))
            except OSError: c.close(); continue
            threading.Thread(target=tubo, args=(c, r), daemon=True).start()
            threading.Thread(target=tubo, args=(r, c), daemon=True).start()
    threading.Thread(target=atender, daemon=True).start()
    while not os.path.exists(apagado): time.sleep(.2)
    print('client_loop: send disconnect: Broken pipe', file=sys.stderr); sys.exit(255)
orden = a[a.index('--') + 1] if '--' in a else ''
if orden in ('true', ''): sys.exit(0)
if orden == 'id -un': print('lucas'); sys.exit(0)
if orden == 'cat /etc/machine-id':
    print(open('/etc/machine-id').read().strip() if host == '127.0.0.4' else '0123456789abcdef0123456789abcdef'); sys.exit(0)
if orden.startswith('for d in /dev/nvidia0'): sys.exit(0)
if orden == 'sudo -n -l /usr/bin/systemctl poweroff':
    if os.path.exists(os.path.join(F, 'sin-sudo')): print('sudo: a password is required', file=sys.stderr); sys.exit(1)
    print('/usr/bin/systemctl poweroff'); sys.exit(0)
if orden == 'sudo -n /usr/bin/systemctl poweroff':
    open(apagado, 'w').close(); sys.exit(0)
if orden.startswith('docker'):
    if "'info'" in orden: print('{{}}'); sys.exit(0)
    print('abc123'); sys.exit(0)
print('orden desconocida: ' + orden, file=sys.stderr); sys.exit(1)
""")
os.chmod(os.path.join(FALSO, 'ssh'), 0o755)
def ssh_log(): return [json.loads(l) for l in open(os.path.join(FALSO, 'ssh.log'))] if os.path.exists(os.path.join(FALSO, 'ssh.log')) else []
def ordenes(host): return [x[x.index('--') + 1] for x in ssh_log() if '--' in x and any(y.endswith('@' + host) for y in x)]
def tuneles(host): return [x for x in ssh_log() if '-N' in x and any(y.endswith('@' + host) for y in x)]
def pid_tunel(host):
    try: return int(open(os.path.join(FALSO, f'tunel-{host}.pid')).read())
    except (OSError, ValueError): return None
def vivo(pid):
    try: os.kill(pid, 0); return open(f'/proc/{pid}/stat').read().split()[2] != 'Z'
    except OSError: return False

# Ollama de mentira en 0.0.0.0:11434 (los «remotos») y en 127.0.0.1:18436 (este servidor). Un equipo «apagado» no contesta.
OL = {'modelos': {'qwen2.5:7b': 4_683_087_332}, 'desde': [], 'chats': []}
class Ollama(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def log_message(self, *a): pass
    def apagado(self):
        ip = self.connection.getsockname()[0]
        OL['desde'].append(ip)
        if os.path.exists(apagado(ip)):
            self.close_connection = True
            return True
        return False
    def responder(self, codigo, v):
        b = json.dumps(v).encode()
        self.send_response(codigo); self.send_header('Content-Type', 'application/json'); self.send_header('Content-Length', str(len(b))); self.end_headers(); self.wfile.write(b)
    def lineas(self, l):
        self.send_response(200); self.send_header('Content-Type', 'application/x-ndjson'); self.send_header('Transfer-Encoding', 'chunked'); self.end_headers()
        for v in l:
            b = (json.dumps(v) + '\n').encode()
            self.wfile.write(b'%x\r\n%s\r\n' % (len(b), b)); self.wfile.flush()
        self.wfile.write(b'0\r\n\r\n'); self.wfile.flush()
    def cuerpo(self):
        n = int(self.headers.get('Content-Length') or 0)
        return json.loads(self.rfile.read(n) or b'{}')
    def do_GET(self):
        if self.apagado(): return
        if self.path == '/api/version': return self.responder(200, {'version': '0.12.6'})
        if self.path == '/api/tags': return self.responder(200, {'models': [{'name': n, 'model': n, 'size': t, 'details': {'family': 'qwen2', 'parameter_size': '7.6B'}} for n, t in OL['modelos'].items()]})
        self.responder(404, {'error': 'no existe'})
    def do_POST(self):
        if self.apagado(): return
        b = self.cuerpo()
        if self.path == '/api/chat':
            OL['chats'].append((self.connection.getsockname()[0], b))
            ultimo = b['messages'][-1]['content'].strip().splitlines()[-1]
            return self.lineas([{'message': {'role': 'assistant', 'content': 'Desde la GPU: ' + ultimo}, 'done': False}, {'message': {'role': 'assistant', 'content': ''}, 'done': True, 'total_duration': 2_000_000}])
        self.responder(404, {'error': 'no existe'})
class Servidor(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True
    def handle_error(self, *a): pass
for dir_ in [('0.0.0.0', 11434), ('127.0.0.1', PUERTO_LOCAL)]:
    srv = Servidor(dir_, Ollama)
    threading.Thread(target=srv.serve_forever, daemon=True).start()

# Receptor del paquete mágico: lo apunta y, como un equipo de verdad, «arranca» a los 3 s.
WOL = []
def receptor():
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    u.bind(('127.0.0.1', PUERTO_WOL))
    while True:
        p, _ = u.recvfrom(1024)
        WOL.append(p)
        mac = bytes.fromhex(MAC.replace(':', ''))
        if p == b'\xff' * 6 + mac * 16:
            def arrancar():
                time.sleep(3)
                try: os.remove(apagado(TUNEL_HOST))
                except OSError: pass
            threading.Thread(target=arrancar, daemon=True).start()
threading.Thread(target=receptor, daemon=True).start()
magicos = lambda: [p for p in WOL if p == b'\xff' * 6 + bytes.fromhex(MAC.replace(':', '')) * 16]

class Nucleo:
    def __init__(self):
        self.u = f'http://127.0.0.1:{PUERTO}'
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.log = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
    def arrancar(self):
        env = {'PATH': FALSO + ':' + os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO),
               'CREWDECK_OLLAMA_URL': f'http://127.0.0.1:{PUERTO_LOCAL}', 'CREWDECK_WOL_DESTINO': f'127.0.0.1:{PUERTO_WOL}',
               'CREWDECK_IA_ESPERA_ENCENDER': '25', 'CREWDECK_IA_VIGILAR_SEG': '1', 'CREWDECK_IA_MINUTO_SEG': '1'}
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
            with self.op.open(q, timeout=90) as x: s, t = x.status, x.read()
        except urllib.error.HTTPError as e: s, t = e.code, e.read()
        except OSError as e: return 0, str(e)
        try: return s, json.loads(t or b'null')
        except ValueError: return s, t.decode(errors='replace')

def ia(): return n.api('GET', '/api/ia-local')[1]
def sv(id_): return next(x for x in ia()['servidores'] if x['id'] == id_)
def esperar(cond, segundos=30):
    r = None
    for _ in range(segundos * 4):
        try:
            r = cond()
            if r: return r
        except (KeyError, StopIteration, TypeError): pass
        time.sleep(.25)
    return r
def mensajes(sala): return n.api('GET', f'/api/salas/{sala}/mensajes')[1]['mensajes']

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, A = n.api('POST', '/api/equipos', {'nombre': 'gpu-red', 'host': RED_HOST, 'usuario': 'lucas'})
    ok(s == 201, f'equipo gpu-red vinculado por SSH (de mentira) ({s}, {A})')
    s, B = n.api('POST', '/api/equipos', {'nombre': 'gpu-tunel', 'host': TUNEL_NOMBRE, 'usuario': 'lucas'})
    ok(s == 201, 'equipo gpu-tunel vinculado (por nombre, gpu-tunel.casa)')
    s, Y = n.api('POST', '/api/equipos', {'nombre': 'yo-mismo', 'host': YO_NOMBRE, 'usuario': 'lucas'})
    ok(s == 201, 'equipo yo-mismo vinculado (es este servidor, por su nombre de la red)')
    A, B, Y = A['id'], B['id'], Y['id']

    print('Instalar en otro equipo: hay que elegir')
    for malo in [None, '', 'todo', 'RED']:
        cuerpo = {'equipo': A, 'mi_contrasena': CLAVE, **({} if malo is None else {'exposicion': malo})}
        s, r = n.api('POST', '/api/ia-local/instalar', cuerpo)
        ok(s == 400 and 'Elige cómo se llega' in r['error'], f'sin elegir bien («{malo}»): 400')
    s, r = n.api('POST', '/api/ia-local/instalar', {'equipo': A, 'exposicion': 'red', 'webui': True, 'mi_contrasena': CLAVE})
    ok(s == 202, '«Abierto en la red de casa» en gpu-red (con Open WebUI)')
    SA = r['id']
    x = esperar(lambda: sv(SA)['estado'] != 'preparando' and sv(SA))
    ok(x['estado'] == 'lista' and x['responde'] and x['exposicion'] == 'red' and x['url'] == f'http://{RED_HOST}:11434', f'lista, por la red ({x["estado"]}, {x.get("error")})')
    run = next(o for o in ordenes(RED_HOST) if o.startswith("docker 'run'") and 'crewdeck-ollama' in o)
    ok("'11434:11434'" in run and '127.0.0.1:11434' not in run, 'Ollama publicado en el 11434 de la red de ese equipo')
    ok(any("'3080:8080'" in o and '127.0.0.1:3080' not in o and 'crewdeck-open-webui' in o for o in ordenes(RED_HOST)), 'y Open WebUI también en la red (es lo que se eligió)')
    ok(x['webui_acceso'] is None, 'en otro equipo, sin acceso de Mis apps (se abre por su puerto)')
    ok(x['energia'] == {'puede': False} and 'tunel' not in x, 'su dirección es de loopback: es este mismo equipo, sin encender ni apagar')

    s, r = n.api('POST', '/api/ia-local/instalar', {'equipo': B, 'exposicion': 'crewdeck', 'webui': True, 'mi_contrasena': CLAVE})
    ok(s == 400 and 'Open WebUI' in r['error'], f'Open WebUI con «Solo a través de Crewdeck» en otro equipo: 400 ({r.get("error")})')
    s, r = n.api('POST', '/api/ia-local/instalar', {'equipo': B, 'exposicion': 'red', 'mi_contrasena': CLAVE})
    ok(s == 400 and 'Solo a través de Crewdeck' in r['error'], 'gpu-tunel.casa no es una dirección de casa: abierto en la red, no (400, y sugiere el túnel)')
    s, r = n.api('POST', '/api/ia-local/instalar', {'equipo': B, 'exposicion': 'crewdeck', 'mi_contrasena': CLAVE})
    ok(s == 202, '«Solo a través de Crewdeck» en gpu-tunel.casa (un nombre que no es de casa: con túnel vale)')
    SB = r['id']
    x = esperar(lambda: sv(SB)['estado'] != 'preparando' and sv(SB))
    ok(x['estado'] == 'lista' and x['responde'] and x['exposicion'] == 'crewdeck', f'lista, por el túnel ({x["estado"]}, {x.get("error")})')
    runs = [o for o in ordenes(TUNEL_NOMBRE) if o.startswith("docker 'run'")]
    ok(any("'127.0.0.1:11434:11434'" in o and 'crewdeck-ollama' in o for o in runs), 'Ollama solo en 127.0.0.1 de ese equipo')
    ok(not any('crewdeck-open-webui' in o for o in runs), 'sin Open WebUI')
    t = tuneles(TUNEL_NOMBRE)
    ok(len(t) >= 1, 'abrió un túnel SSH')
    t0 = t[0]
    L = t0[t0.index('-L') + 1]
    ok(L.startswith('127.0.0.1:') and L.endswith(':127.0.0.1:11434') and 'BatchMode=yes' in t0 and 'ExitOnForwardFailure=yes' in t0 and 'StrictHostKeyChecking=yes' in t0, f'ssh -N -L {L}, sin preguntar y con la huella conocida')
    ok(t0[t0.index('-i') + 1].startswith(DATOS), 'con la llave propia de Crewdeck')
    ok(x['tunel']['abierto'] is True and x['tunel']['error'] is None and x['tunel']['abriendo'] is False, 'la tarjeta dice que el túnel está abierto')
    ok(TUNEL_HOST in OL['desde'], 'Ollama recibe las peticiones por el túnel')
    ok([m['nombre'] for m in x['modelos']] == ['qwen2.5:7b'], 'y se ven sus modelos')

    print('El túnel se vuelve a abrir solo')
    p1 = pid_tunel(TUNEL_HOST)
    os.kill(p1, 9)
    p2 = esperar(lambda: (pid_tunel(TUNEL_HOST) != p1 and vivo(pid_tunel(TUNEL_HOST))) and pid_tunel(TUNEL_HOST), 15)
    ok(p2 and p2 != p1, f'al caerse, Crewdeck lo vuelve a abrir ({p1} → {p2})')
    # La pantalla no espera mientras el vigilante lo abre: a lo sumo un momento «sin conexión».
    ok(esperar(lambda: sv(SB)['responde'], 5), 'y sigue respondiendo')

    print('Apagado automático: opciones y permisos')
    open(os.path.join(FALSO, 'sin-sudo'), 'w').close()
    s, r = n.api('PUT', f'/api/ia-local/servidores/{SB}', {'apagar_min': 15})
    ok(s == 409 and 'sudo systemctl poweroff' in r['error'] and 'Arreglar' in r['error'], f'si no puede apagar sin contraseña: 409 y lo explica ({r.get("error")})')
    os.remove(os.path.join(FALSO, 'sin-sudo'))
    ok(n.api('PUT', f'/api/ia-local/servidores/{SB}', {'apagar_min': 7})[0] == 400, '7 minutos: 400 (solo 15, 30 o 60)')
    s, r = n.api('PUT', f'/api/ia-local/servidores/{SB}', {'apagar_min': 60})
    ok(s == 200 and r['apagar_min'] == 60 and sv(SB)['apagar_min'] == 60, 'con permiso: guardado')
    ok(n.api('PUT', f'/api/ia-local/servidores/{SB}', {'apagar_min': 0})[1]['apagar_min'] is None, '0 lo quita')
    s, r = n.api('POST', '/api/ia-local/servidores', {'nombre': 'Este', 'url': f'http://127.0.0.1:{PUERTO_LOCAL}'})
    S0 = r['id']
    ok(s == 201 and sv(S0)['equipo'] == 0 and sv(S0)['energia'] == {'puede': False}, 'el Ollama de este servidor: sin encender ni apagar')
    ok(n.api('PUT', f'/api/ia-local/servidores/{S0}', {'apagar_min': 15})[0] == 400, 'este servidor no se apaga solo: 400')
    for acc in ['apagar', 'encender']:
        ok(n.api('POST', f'/api/ia-local/servidores/{S0}/energia', {'accion': acc})[0] == 400, f'{acc} este servidor: 400')
    ok(not any('poweroff' in o and '-l' not in o for o in ordenes(RED_HOST) + ordenes(TUNEL_NOMBRE)), 'nada se apagó')
    ok(n.api('PUT', f'/api/ia-local/servidores/{SA}', {'apagar_min': 15})[0] == 400, 'gpu-red (loopback) tampoco se apaga solo: 400')

    print('Este servidor vinculado por su nombre de la red: lo dice su machine-id')
    s, r = n.api('POST', '/api/ia-local/instalar', {'equipo': Y, 'exposicion': 'crewdeck', 'mi_contrasena': CLAVE})
    SY = r['id']
    x = esperar(lambda: sv(SY)['estado'] != 'preparando' and sv(SY))
    ok(x['estado'] == 'lista' and x['energia']['puede'], 'instalado en yo-mismo (a simple vista parece otro equipo)')
    s, r = n.api('PUT', f'/api/ia-local/servidores/{SY}', {'apagar_min': 15})
    ok(s == 409 and 'este mismo servidor' in r['error'], f'apagar solo: 409, tiene el machine-id de este servidor ({r.get("error")})')
    s, r = n.api('POST', f'/api/ia-local/servidores/{SY}/energia', {'accion': 'apagar', 'confirmar': 'yo-mismo'})
    ok(s == 502 and 'este mismo servidor' in r['error'], 'el botón Apagar tampoco')
    ok('cat /etc/machine-id' in ordenes(YO_NOMBRE) and not any('poweroff' in o and '-l' not in o for o in ordenes(YO_NOMBRE)), 'lo comprobó con /etc/machine-id y no mandó apagar')
    open(apagado(YO_HOST), 'w').close()
    s, r = n.api('DELETE', f'/api/ia-local/servidores/{SY}')
    ok(s == 200 and r['quitado'] and r['aviso'] and 'se reemplazan' in r['aviso'], f'quitar con el equipo apagado: se quita igual y lo explica ({r.get("aviso")})')
    os.remove(apagado(YO_HOST))

    print('Encender al llegar un turno')
    s, sala = n.api('POST', '/api/salas', {'nombre': 'Taller'})
    SALA = sala['id']
    s, ag = n.api('POST', '/api/ia-local/agentes', {'servidor': SB, 'modelo': 'qwen2.5:7b', 'nombre': 'Tuno', 'salas': [SALA]})
    ok(s == 201 and ag['estado'] == 'funcionando', 'agente Tuno con el modelo de gpu-tunel')
    AG = ag['id']
    s, r = n.api('POST', f'/api/ia-local/servidores/{SB}/energia', {'accion': 'encender'})
    ok(s == 409 and 'MAC' in r['error'], 'Encender sin MAC: 409')
    open(apagado(TUNEL_HOST), 'w').close()   # el equipo «se apaga» (el túnel se cae)
    time.sleep(10.5)  # la versión se guarda 10 s
    a = n.api('GET', f'/api/agentes/{AG}')[1]
    ok(a['estado'] == 'sin_conexion', 'apagado: el agente sale sin conexión')
    t0 = time.time(); ia(); n.api('GET', '/api/agentes'); dt = time.time() - t0
    x = sv(SB)
    ok(dt < 2 and not x['responde'] and x['tunel']['abierto'] is False, f'con el equipo apagado, IA local y Agentes no esperan al túnel ({dt:.2f} s)')
    s, r = n.api('POST', f'/api/agentes/{AG}/preguntar', {'texto': 'hola'})
    ok(s == 409 and 'escribes su MAC' in r['error'], f'sin MAC, Probar lo explica ({r.get("error")})')
    n.api('POST', f'/api/salas/{SALA}/mensajes', {'texto': '¿Hay alguien?', 'para': [AG]})
    m = esperar(lambda: next((x for x in mensajes(SALA) if 'no puede hablar con su IA local' in x['texto']), None), 15)
    ok(m and 'MAC' in m['texto'], f'sin MAC: la sala dice que no responde y cómo arreglarlo ({m and m["texto"]})')
    ok(not magicos(), 'sin MAC no se manda ningún paquete')
    s, r = n.api('PUT', f'/api/equipos/{B}/mac', {'mac': MAC})
    ok(s == 200 and sv(SB)['energia']['mac'] == MAC, 'MAC guardada (la tarjeta la muestra)')
    antes = len(mensajes(SALA))
    n.api('POST', f'/api/salas/{SALA}/mensajes', {'texto': 'Despierta, por favor', 'para': [AG]})
    m = esperar(lambda: next((x for x in mensajes(SALA) if 'Encendiendo el equipo de la IA' in x['texto']), None), 15)
    ok(m is not None and m['de']['tipo'] == 'sistema', 'la sala dice «Encendiendo el equipo de la IA…»')
    ok(esperar(lambda: magicos(), 5), 'llega el paquete mágico con su MAC (6 × FF y 16 veces la MAC)')
    r = esperar(lambda: next((x for x in mensajes(SALA)[antes:] if x['de']['tipo'] == 'agente' and x['de']['id'] == AG), None), 40)
    ok(r and r['texto'].startswith('Desde la GPU:') and 'Despierta, por favor' in r['texto'], f'cuando arranca, contesta ({r and r["texto"]})')
    ok(OL['chats'][-1][0] == TUNEL_HOST, 'por el túnel, que se volvió a abrir')
    h = n.api('GET', f'/api/equipos/energia/historial?equipo={B}')[1]
    hl = h if isinstance(h, list) else h.get('historial', h.get('lineas', []))
    ok(any(x.get('accion') == 'encender' and 'IA local' in (x.get('por') or '') for x in hl), f'queda en el historial de energía ({hl[:2]})')

    print('Apagar tras N minutos sin usar la IA (un «minuto» = 1 s)')
    ok(n.api('PUT', f'/api/ia-local/servidores/{SB}', {'apagar_min': 15})[0] == 200, 'apagar tras 15 minutos')
    time.sleep(5)
    ok(not os.path.exists(apagado(TUNEL_HOST)), 'antes de tiempo, no se apaga')
    ok(esperar(lambda: os.path.exists(apagado(TUNEL_HOST)), 30), 'tras 15 «minutos» sin usarla, Crewdeck lo apaga')
    ok('sudo -n /usr/bin/systemctl poweroff' in ordenes(TUNEL_NOMBRE), 'con la orden de apagado de Crewdeck para los equipos')
    x = esperar(lambda: sv(SB)['energia']['apagado'] and sv(SB), 5)
    ok(x and x['tunel']['abierto'] is False, 'la tarjeta lo sabe y el túnel se cerró')
    n_apagados = ordenes(TUNEL_NOMBRE).count('sudo -n /usr/bin/systemctl poweroff')
    time.sleep(4)
    ok(ordenes(TUNEL_NOMBRE).count('sudo -n /usr/bin/systemctl poweroff') == n_apagados, 'no lo vuelve a intentar mientras siga sin usarse')
    ok(not any('poweroff' in o and '-l' not in o for o in ordenes(RED_HOST)), 'gpu-red (sin apagado automático) sigue encendido')
    h = n.api('GET', f'/api/equipos/energia/historial?equipo={B}')[1]
    hl = h if isinstance(h, list) else h.get('historial', h.get('lineas', []))
    ok(any(x.get('accion') == 'apagar' and '15 min sin usar' in (x.get('por') or '') for x in hl), 'queda en el historial de energía')

    print('Botones Encender y Apagar')
    n.api('PUT', f'/api/ia-local/servidores/{SB}', {'apagar_min': 0})
    WOL.clear()
    s, r = n.api('POST', f'/api/ia-local/servidores/{SB}/energia', {'accion': 'encender'})
    ok(s == 200 and 'encendido' in r['mensaje'], 'Encender')
    ok(esperar(lambda: magicos(), 5), 'manda el paquete mágico')
    ok(esperar(lambda: sv(SB)['energia']['encendiendo'], 3), 'la tarjeta dice «Encendiendo…»')
    x = esperar(lambda: sv(SB)['responde'] and not sv(SB)['energia']['encendiendo'] and sv(SB), 30)
    ok(x and x['tunel']['abierto'], 'arranca y responde por el túnel')
    ok(n.api('POST', f'/api/ia-local/servidores/{SB}/energia', {'accion': 'reiniciar'})[0] == 400, 'otra acción: 400')
    s, r = n.api('POST', f'/api/ia-local/servidores/{SB}/energia', {'accion': 'apagar'})
    ok(s == 428 and 'gpu-tunel' in r['error'] and not os.path.exists(apagado(TUNEL_HOST)), 'Apagar sin escribir el nombre: 428 y no apaga')
    s, r = n.api('POST', f'/api/ia-local/servidores/{SB}/energia', {'accion': 'apagar', 'confirmar': 'GPU-Tunel'})
    ok(s == 200 and 'gpu-tunel se está apagando' in r['mensaje'] and os.path.exists(apagado(TUNEL_HOST)), 'Apagar con el nombre del equipo')

    print('Quitar cierra el túnel')
    os.remove(apagado(TUNEL_HOST))
    esperar(lambda: sv(SB)['responde'], 20)
    p = pid_tunel(TUNEL_HOST)
    n.api('DELETE', f'/api/agentes/{AG}')
    s, r = n.api('DELETE', f'/api/ia-local/servidores/{SB}')
    ok(s == 200, 'quitar el servidor de gpu-tunel')
    ok(esperar(lambda: not vivo(p), 5), 'y su túnel se cierra')

    t = json.dumps(n.api('GET', '/api/bitacora?tipo=sistema')[1], ensure_ascii=False)
    ok('(abierto en la red de casa)' in t and '(solo a través de Crewdeck)' in t and 'activó apagar el equipo de «Ollama en gpu-tunel» tras 15 minutos' in t, 'la bitácora dice cómo se instaló y el apagado automático')
except Exception:
    import traceback; traceback.print_exc(); fallos += 1
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
