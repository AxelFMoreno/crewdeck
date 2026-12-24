# Prueba de los complementos (encargo 56) con un núcleo de verdad y un `docker` de mentira en su PATH.
#   python3 -I pruebas/complementos-local.py <binario crewdeck x86_64>
# Catálogo, instalar la caja en segundo plano (órdenes fijas, probar.js copiado por base64), la prueba del administrador,
# la herramienta del agente por su socket (y su CLAUDE.md), el interruptor, reinicio, quitar y el fallo sin internet.
# La caja de verdad (imagen de Playwright y Chromium) va en la VM.
import base64, glob, http.client, http.cookiejar, json, os, secrets, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 18398
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-comp56-')
class Nucleo:
    def __init__(self):
        self.u = f'http://127.0.0.1:{PUERTO}'
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.log = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
    def arrancar(self, extra=None):
        env = {'PATH': FALSO + ':' + os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO), **(extra or {})}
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



# docker de mentira: imita lo que usa la caja de pruebas (y lo justo de los agentes eco). Apunta cada orden en ordenes.log.
FALSO = os.path.join(DATOS, 'falso')
os.makedirs(os.path.join(FALSO, 'caja'))
PNG = base64.b64encode(bytes([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) + b'\x00' * 40).decode()
with open(os.path.join(FALSO, 'docker'), 'w') as f:
    f.write(f"""#!/usr/bin/env python3
import base64, json, os, subprocess, sys, time
F = {FALSO!r}
a = sys.argv[1:]
open(os.path.join(F, 'ordenes.log'), 'a').write(json.dumps(a) + '\\n')
caja = os.path.join(F, 'contenedor')
def no_hay():
    print('Error response from daemon: No such container: crewdeck-pruebas', file=sys.stderr); sys.exit(1)
if a[:1] == ['pull']:
    if os.path.exists(os.path.join(F, 'pull-falla')):
        print('Error response from daemon: Get "https://mcr.microsoft.com/v2/": dial tcp: lookup mcr.microsoft.com: no such host', file=sys.stderr); sys.exit(1)
    time.sleep(1.5); print('Status: Downloaded newer image'); sys.exit(0)
if a[:2] == ['rm', '-f']:
    if a[2] == 'crewdeck-pruebas':
        if not os.path.exists(caja): no_hay()
        os.remove(caja)
    sys.exit(0)
if a[:1] == ['run'] and 'crewdeck-pruebas' in a:
    open(caja, 'w').write(' '.join(a)); print('abc123'); sys.exit(0)
if a[:2] == ['exec', 'crewdeck-pruebas']:
    if not os.path.exists(caja): no_hay()
    if a[2:4] == ['sh', '-c']:
        orden = a[4].replace('/home/pwuser/caja', os.path.join(F, 'caja'))
        if 'npm install' in orden:
            open(os.path.join(F, 'npm.txt'), 'w').write(orden); sys.exit(0)
        if ' && exec node ' in orden:
            # Cada prueba vuelve a escribir probar.js y después lo corre: lo primero de verdad, node de mentira.
            escribe, corre = orden.split(' && exec node ', 1)
            if subprocess.call(['sh', '-c', escribe]) != 0: sys.exit(1)
            open(os.path.join(F, 'reescrito.log'), 'a').write('1\\n')
            a = a[:2] + ['node'] + corre.split(' ')
        else:
            sys.exit(subprocess.call(['sh', '-c', orden]))
    if a[2] == 'node':
        p = json.loads(base64.b64decode(a[4]))
        open(os.path.join(F, 'probadas.log'), 'a').write(json.dumps(p) + '\\n')
        if 'roto' in p['url']:
            print('Error: Cannot find module playwright', file=sys.stderr); sys.exit(1)
        print('aviso de node')
        print(json.dumps({{'estado': 200, 'url': p['url'], 'titulo': 'Página de ' + p['url'], 'consola': [], 'red': [], 'error': None, 'captura': {PNG!r}}}))
        sys.exit(0)
if a[:1] == ['inspect']:
    print('running'); sys.exit(0)
if a[:1] == ['exec'] and '-i' in a:
    d = sys.stdin.read()
    open(os.path.join(F, 'reglas-%d.txt' % time.time_ns()), 'w').write(d); sys.exit(0)
sys.exit(0)
""")
os.chmod(os.path.join(FALSO, 'docker'), 0o755)

def socket_agente(metodo, ruta, cuerpo=None):
    s = glob.glob(os.path.join(DATOS, 'sockets', 'agente-*', 'nucleo.sock'))[0]
    class C(http.client.HTTPConnection):
        def connect(self):
            self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); self.sock.settimeout(120); self.sock.connect(s)
    c = C('crewdeck')
    c.request(metodo, ruta, body=json.dumps(cuerpo) if cuerpo is not None else None, headers={'content-type': 'application/json'})
    r = c.getresponse()
    return r.status, json.loads(r.read() or b'null')

def ultimas_reglas():
    # Cada vez se escriben dos archivos (CLAUDE.md y .gitconfig): el último que sea de reglas.
    l = [p for p in sorted(glob.glob(os.path.join(FALSO, 'reglas-*.txt'))) if '# Reglas generales' in open(p).read()]
    return open(l[-1]).read() if l else ''

def esperar_estado(que, segundos=30):
    for _ in range(segundos * 4):
        r = n.api('GET', '/api/complementos')[1]
        i = r['complementos'][0]['instalados']
        if i and i[0]['estado'] in que: return i[0]
        time.sleep(.25)
    return i[0] if i else None

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, r = n.api('GET', '/api/complementos')
    ok(s == 200 and [c['id'] for c in r['complementos']] == ['pruebas', 'ia-local', 'git-local', 'compilador', 'multimedia'] and [c['instalable'] for c in r['complementos']] == [True, False, False, False, False], 'el catálogo: solo la caja se instala')
    ok(r['destinos'][0]['id'] == 0 and r['destinos'][0]['este_servidor'], 'se puede instalar en este servidor')

    print('Agente eco (antes de la caja)')
    s, ag = n.api('POST', '/api/agentes', {'nombre': 'Eco', 'tipo': 'eco'})
    ok(s in (200, 201) and glob.glob(os.path.join(DATOS, 'sockets', 'agente-*', 'crewdeck-probar')), f'el agente tiene crewdeck-probar en su carpeta ({s})')
    s, r = socket_agente('POST', '/probar', {'url': 'http://192.168.0.10/'})
    ok(s == 409 and 'Ajustes → Complementos' in r.get('error', ''), f'sin caja, la herramienta lo dice ({s})')

    print('Instalar')
    for cuerpo, st, que in [({'equipo': 0}, 403, ''), ({'equipo': 99, 'mi_contrasena': CLAVE}, 400, 'no se puede instalar')]:
        s, r = n.api('POST', '/api/complementos/pruebas/instalar', cuerpo)
        ok(s == st and que in r.get('error', ''), f'{cuerpo}: {s} {r.get("error")}')
    ok(n.api('POST', '/api/complementos/ia-local/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})[0] == 409, 'uno que aún no se instala: 409')
    ok(n.api('POST', '/api/complementos/nada/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})[0] == 404, 'uno que no existe: 404')
    s, r = n.api('POST', '/api/complementos/pruebas/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})
    ok(s == 202 and r['estado'] == 'preparando', 'empieza en segundo plano')
    i = esperar_estado(['preparando'], 2)
    ok(i and i['estado'] == 'preparando' and 'Bajando la imagen' in (i['fase'] or ''), f'mientras baja la imagen, lo dice ({i})')
    ok(n.api('POST', '/api/complementos/pruebas/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})[0] == 409, 'otra vez en el mismo equipo mientras se instala: 409')
    i = esperar_estado(['lista', 'error'])
    ok(i and i['estado'] == 'lista' and i['agentes'] is True, f'lista ({i})')
    ordenes = [json.loads(l) for l in open(os.path.join(FALSO, 'ordenes.log'))]
    caja = [o for o in ordenes if 'crewdeck-pruebas' in o or o[:1] == ['pull']]
    ok(caja[0] == ['pull', 'mcr.microsoft.com/playwright:v1.49.1-noble'], 'primero baja la imagen fijada')
    run = next(o for o in caja if o[:1] == ['run'])
    ok(all(x in run for x in ['--memory', '2g', '--user', 'pwuser', '--restart', 'unless-stopped']), 'el contenedor con memoria limitada y sin root')
    ok('playwright@1.49.1' in open(os.path.join(FALSO, 'npm.txt')).read(), 'instala la versión fijada de Playwright')
    js = open(os.path.join(FALSO, 'caja', 'probar.js')).read()
    ok(js.startswith('// probar.js (Crewdeck)') and 'chromium.launch' in js, 'copia probar.js tal cual (por base64)')
    ok(json.loads(open(os.path.join(FALSO, 'probadas.log')).readline())['url'] == 'about:blank', 'y comprueba el navegador')

    print('Probar')
    s, r = n.api('POST', f'/api/complementos/instalados/{i["id"]}/probar', {'url': 'file:///etc/passwd'})
    ok(s == 400, f'file:// no: {s}')
    s, r = n.api('POST', f'/api/complementos/instalados/{i["id"]}/probar', {'url': "http://192.168.0.10:8080/?q=$(reboot);x&y=1", 'movil': True})
    ok(s == 200 and r['estado'] == 200 and r['captura'] and base64.b64decode(r['captura'])[:4] == b'\x89PNG', f'el administrador prueba y recibe la captura ({s})')
    ultima = json.loads(open(os.path.join(FALSO, 'probadas.log')).read().splitlines()[-1])
    ok(ultima == {'url': "http://192.168.0.10:8080/?q=$(reboot);x&y=1", 'movil': True, 'completa': False}, 'la dirección llega intacta (viaja en base64)')
    js = open(os.path.join(FALSO, 'caja', 'probar.js')).read()
    ok(os.path.exists(os.path.join(FALSO, 'reescrito.log')) and "proxy: { server: 'http://127.0.0.1:'" in js and not glob.glob(os.path.join(FALSO, 'caja', '.probar.*')),
       'cada prueba vuelve a escribir probar.js (con el bloqueo de la red de casa) sin dejar temporales')
    s, r = n.api('POST', f'/api/complementos/instalados/{i["id"]}/probar', {'url': 'http://roto/'})
    ok(s == 502 and 'Cannot find module' in r.get('error', ''), f'si la caja falla, dice por qué ({r.get("error")})')

    print('El agente')
    # Las reglas se reescriben justo después de quedar lista: se espera un momento.
    for _ in range(40):
        if '# Caja de pruebas' in ultimas_reglas(): break
        time.sleep(.25)
    ok('# Caja de pruebas' in ultimas_reglas() and '/run/crewdeck/crewdeck-probar' in ultimas_reglas(), 'su CLAUDE.md ya explica la caja de pruebas')
    s, r = socket_agente('POST', '/probar', {'url': 'http://192.168.0.10/', 'completa': True})
    ok(s == 200 and r['titulo'] == 'Página de http://192.168.0.10/' and r['captura'], f'crewdeck-probar: la usa por su socket ({s})')
    s, r = socket_agente('POST', '/probar', {'url': 'javascript:alert(1)'})
    ok(s == 400, f'una dirección mala: 400 ({s})')
    s, r = n.api('GET', '/api/bitacora?tipo=agente')
    ok('Eco probó http://192.168.0.10/ en la caja de pruebas' in json.dumps(r, ensure_ascii=False), 'queda en la bitácora')
    s, r = n.api('PATCH', f'/api/complementos/instalados/{i["id"]}', {'agentes': False})
    ok(s == 200 and r['agentes'] is False, 'apagar el interruptor')
    ok(ultimas_reglas() and '# Caja de pruebas' not in ultimas_reglas(), 'su CLAUDE.md ya no la menciona')
    s, r = socket_agente('POST', '/probar', {'url': 'http://192.168.0.10/'})
    ok(s == 409, f'y la herramienta dice que no hay ({s})')

    print('Reiniciar y quitar')
    n.parar(); n.arrancar()
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    i = n.api('GET', '/api/complementos')[1]['complementos'][0]['instalados'][0]
    ok(i['estado'] == 'lista' and i['agentes'] is False, 'tras reiniciar sigue lista (y el interruptor apagado)')
    s, r = n.api('DELETE', f'/api/complementos/instalados/{i["id"]}')
    ok(s == 200 and not os.path.exists(os.path.join(FALSO, 'contenedor')), 'quitar: borra el contenedor')
    ok(n.api('GET', '/api/complementos')[1]['complementos'][0]['instalados'] == [], 'y sale de la lista')

    print('Si falla')
    open(os.path.join(FALSO, 'pull-falla'), 'w').close()
    n.api('POST', '/api/complementos/pruebas/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})
    i = esperar_estado(['lista', 'error'])
    ok(i['estado'] == 'error' and 'no such host' in (i['error'] or ''), f'sin internet: error con el motivo ({i["error"]})')
    os.remove(os.path.join(FALSO, 'pull-falla'))
    s, r = n.api('POST', '/api/complementos/pruebas/instalar', {'equipo': 0, 'mi_contrasena': CLAVE})
    i = esperar_estado(['lista', 'error'])
    ok(s == 202 and i['estado'] == 'lista', 'reintentar en el mismo equipo funciona')
    s, r = n.api('GET', '/api/bitacora?tipo=sistema')
    t = json.dumps(r, ensure_ascii=False)
    ok('mandó instalar la caja de pruebas' in t and 'Caja de pruebas lista' in t and 'quitó la caja de pruebas' in t and 'No se pudo instalar' in t, 'instalar, lista, quitar y el fallo quedan en la bitácora')
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
