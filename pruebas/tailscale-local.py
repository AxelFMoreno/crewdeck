# Prueba del encargo 68a (Tailscale) con un núcleo de verdad y un `tailscale` de mentira (CREWDECK_TAILSCALE_BIN).
#   python3 -I pruebas/tailscale-local.py <binario crewdeck x86_64>
# La instalación (root: repositorio, paquete, reenvío, operador) y Tailscale de verdad van en la VM.
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18404
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-tailscale68-')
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



# ---------- tailscale de mentira: guarda su estado en un archivo y apunta cada orden ----------
FALSO = os.path.join(DATOS, 'falso'); os.makedirs(FALSO)
BIN_TS = os.path.join(FALSO, 'tailscale')
with open(BIN_TS, 'w') as f:
    f.write(f"""#!/usr/bin/env python3
import json, os, sys, time
F = {FALSO!r}
a = sys.argv[1:]
open(os.path.join(F, 'ordenes.log'), 'a').write(json.dumps(a) + '\\n')
E = os.path.join(F, 'estado.json')
st = json.load(open(E)) if os.path.exists(E) else {{'b': 'NeedsLogin', 'sesion': False}}
def guardar(): json.dump(st, open(E, 'w'))
if os.path.exists(os.path.join(F, 'caido')):
    print("failed to connect to local tailscaled; it doesn't appear to be running (sudo systemctl start tailscaled ?)", file=sys.stderr); sys.exit(1)
if a == ['status', '--json']:
    v = {{'BackendState': st['b']}}
    if st['b'] == 'NeedsLogin' and st.get('url'): v['AuthURL'] = st['url']
    if st['b'] == 'Running':
        v['Self'] = {{'HostName': st.get('nombre'), 'DNSName': (st.get('nombre') or '') + '.tail1234.ts.net.', 'TailscaleIPs': ['100.101.102.103', 'fd7a:115c:a1e0::1'], 'PrimaryRoutes': st.get('aprobadas', [])}}
        v['CurrentTailnet'] = {{'Name': 'lucas@ejemplo.com'}}
        v['Peer'] = {{'x': {{'Online': True}}, 'y': {{'Online': False}}}}
    print(json.dumps(v)); sys.exit(0)
if a[:1] == ['set']:
    st['operador'] = a[1].split('=', 1)[1]; guardar(); sys.exit(0)
if a[:1] == ['up']:
    # --reset deja el operador vacío si no se nombra.
    st['operador'] = next((x.split('=', 1)[1] for x in a if x.startswith('--operator=')), '')
    st['nombre'] = next((x.split('=', 1)[1] for x in a if x.startswith('--hostname=')), None)
    st['rutas'] = next((x.split('=', 1)[1] for x in a if x.startswith('--advertise-routes=')), None)
    if st['sesion']:
        st['b'] = 'Running'; guardar(); sys.exit(0)
    url = 'https://login.tailscale.com/a/' + ('root987' if os.environ.get('TS_ROOT') else 'abc123def')
    # Con root (modo «Más cerrado»), status no da el AuthURL: el núcleo usa el que root leyó de la salida.
    st['b'] = 'NeedsLogin'; st['url'] = None if os.environ.get('TS_ROOT') else url; guardar()
    print('To authenticate, visit:\\n\\n\\t' + url, file=sys.stderr, flush=True)
    for _ in range(600):
        if os.path.exists(os.path.join(F, 'aceptar')):
            st['b'] = 'Running'; st['sesion'] = True; st.pop('url', None)
            st['aprobadas'] = [st['rutas']] if os.path.exists(os.path.join(F, 'aprobar-ruta')) and st['rutas'] else []
            guardar(); print('Success.'); sys.exit(0)
        time.sleep(.1)
    sys.exit(1)
if a == ['down']:
    st['b'] = 'Stopped'; guardar(); sys.exit(0)
if a == ['logout']:
    st = {{'b': 'NeedsLogin', 'sesion': False}}; guardar(); sys.exit(0)
print('orden no esperada', a, file=sys.stderr); sys.exit(2)
""")
os.chmod(BIN_TS, 0o755)
# ---------- ayudante de mentira (root): la lista cerrada tailscale_* sobre el mismo tailscale de mentira ----------
import socket, socketserver, threading
SOCK = os.path.join(DATOS, 'ayudante.sock'); PEDIDOS = []
def subred_local():
    try:
        r = json.loads(subprocess.run(['ip', '-j', '-4', 'route'], capture_output=True, text=True).stdout)
        dev = next(x['dev'] for x in r if x['dst'] == 'default')
        return next(x['dst'] for x in r if x.get('dev') == dev and x['dst'] != 'default' and x['dst'].split('.')[0] in ('10', '172', '192'))
    except Exception: return None
class Ayudante(socketserver.StreamRequestHandler):
    def handle(self):
        p = json.loads(self.rfile.readline()); PEDIDOS.append(p); acc, a = p['accion'], p['args']
        ts = lambda *x: subprocess.run([BIN_TS, *x], capture_output=True, text=True, env=dict(os.environ, TS_ROOT='1'))
        r = {'error': 'Acción desconocida'}
        if acc == 'tailscale_modo' and a.get('modo') in ('sencillo', 'cerrado'):
            ts('set', '--operator=' + ('crewdeck' if a['modo'] == 'sencillo' else '')); r = {'ok': {}}
        elif acc in ('tailscale_down', 'tailscale_logout'):
            ts(acc.split('_')[1]); r = {'ok': {}}
        elif acc == 'tailscale_up' and isinstance(a.get('red_casa'), bool):
            ts('set', '--operator=')
            sub = subred_local() if a['red_casa'] else None
            args = ['up', '--reset', '--accept-dns=false', '--accept-routes=false', '--hostname=prueba', '--timeout=600s'] + ([f'--advertise-routes={sub}'] if sub else [])
            h = subprocess.Popen([BIN_TS, *args], stderr=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True, env=dict(os.environ, TS_ROOT='1'))
            enlace = None
            for l in h.stderr:
                if 'https://login.tailscale.com/' in l: enlace = l.strip(); break
            threading.Thread(target=h.wait, daemon=True).start()
            r = {'ok': {'enlace': enlace, 'subred': sub}}
        self.wfile.write((json.dumps(r) + '\n').encode())
ay = socketserver.ThreadingUnixStreamServer(SOCK, Ayudante)
threading.Thread(target=ay.serve_forever, daemon=True).start()

def ordenes(): return [json.loads(l) for l in open(os.path.join(FALSO, 'ordenes.log'))] if os.path.exists(os.path.join(FALSO, 'ordenes.log')) else []
def esperar(n, cond, seg=15):
    for _ in range(seg * 5):
        r = n.api('GET', '/api/tailscale')[1]
        if cond(r): return r
        time.sleep(.2)
    return r

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar({'CREWDECK_TAILSCALE_BIN': os.path.join(FALSO, 'no-existe')})
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(n.api('POST', '/api/usuarios', {'usuario': 'lucia', 'contrasena': 'otra-clave-123', 'rol': 'miembro', 'mi_contrasena': CLAVE})[0] == 201, 'un miembro')
    m = Nucleo(); m.api('POST', '/api/sesion', {'usuario': 'lucia', 'contrasena': 'otra-clave-123'})

    print('Sin instalar')
    s, r = n.api('GET', '/api/tailscale')
    ok(s == 200 and r['instalado'] is False and r['estado'] == 'no', f'sin el programa: no instalado ({r})')
    ok(n.api('POST', '/api/tailscale/conectar', {'mi_contrasena': CLAVE})[0] == 409, 'y no deja conectar')
    ok(m.api('GET', '/api/tailscale')[0] == 403, 'un miembro no')
    n.parar()

    n.arrancar({'CREWDECK_TAILSCALE_BIN': BIN_TS, 'CREWDECK_AYUDANTE_SOCKET': SOCK})
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    print('Conectar')
    s, r = n.api('GET', '/api/tailscale')
    ok(s == 200 and r['instalado'] and r['estado'] == 'sin-sesion' and r['enlace'] is None, f'instalado, sin sesión ({r})')
    sub = r.get('subred_casa')
    ok(sub is None or (sub.endswith(('/24', '/16', '/8', '/23', '/22', '/20', '/21')) and sub.split('.')[0] in ('10', '172', '192')), f'la subred de casa de esta máquina, privada ({sub})')
    ok(n.api('POST', '/api/tailscale/conectar', {'mi_contrasena': 'mala', 'red_casa': False})[0] == 403, 'conectar pide la contraseña')
    s, r = n.api('POST', '/api/tailscale/conectar', {'mi_contrasena': CLAVE, 'red_casa': False})
    ok(s == 202 and r['subred'] is None, f'202, sin la red de casa ({s} {r})')
    r = esperar(n, lambda r: r.get('estado') == 'inicia-sesion')
    ok(r['estado'] == 'inicia-sesion' and r['enlace'] == 'https://login.tailscale.com/a/abc123def' and '<svg' in (r['qr'] or ''), 'el enlace para iniciar sesión, con su QR')
    up = next(x for x in ordenes() if x[:1] == ['up'])
    ok(up[:4] == ['up', '--reset', '--accept-dns=false', '--accept-routes=false'] and any(x.startswith('--hostname=') for x in up) and not any(x.startswith('--advertise-routes') for x in up), f'las órdenes de up ({up})')
    ok('--operator=crewdeck' in up and not PEDIDOS, 'modo «Sencillo»: up mantiene a crewdeck de operador y no pasa por root')
    open(os.path.join(FALSO, 'aceptar'), 'w').write('1')
    r = esperar(n, lambda r: r.get('estado') == 'conectado')
    ok(r['estado'] == 'conectado' and r['ip'] == '100.101.102.103' and r['ipv6'] == 'fd7a:115c:a1e0::1' and r['red'] == 'lucas@ejemplo.com' and r['en_linea'] == 1 and r['dns'].endswith('.tail1234.ts.net'), f'conectado ({r})')
    ok(r['subred'] is None and r['ruta_aprobada'] is False, 'sin la red de casa')
    for _ in range(25):
        b = json.dumps(n.api('GET', '/api/bitacora?tipo=sistema')[1], ensure_ascii=False)
        if 'Tailscale conectado' in b: break
        time.sleep(.2)
    ok('empezó a conectar Tailscale' in b and 'Tailscale conectado' in b, 'queda en la bitácora')

    print('Desconectar y volver')
    s, r = n.api('POST', '/api/tailscale/desconectar')
    ok(s == 200 and r['estado'] == 'apagado' and ['down'] in ordenes(), 'desconectar')
    if sub:
        s, r = n.api('POST', '/api/tailscale/conectar', {'mi_contrasena': CLAVE, 'red_casa': True})
        ok(s == 202 and r['subred'] == sub, 'volver a conectar, ahora con la red de casa')
        r = esperar(n, lambda r: r.get('estado') == 'conectado')
        ok(r['estado'] == 'conectado' and r['subred'] == sub and r['ruta_aprobada'] is False, 'conectado (ya tenía sesión), con la ruta sin aprobar')
        ok(f'--advertise-routes={sub}' in [x for x in ordenes() if x[:1] == ['up']][-1], 'anuncia la red de casa')
    else:
        print('   (esta máquina no tiene ruta de casa: se salta la parte de la subred)')

    print('Cerrar sesión')
    ok(n.api('POST', '/api/tailscale/cerrar-sesion', {'mi_contrasena': 'mala'})[0] == 403, 'cerrar sesión pide la contraseña')
    s, r = n.api('POST', '/api/tailscale/cerrar-sesion', {'mi_contrasena': CLAVE})
    ok(s == 200 and r['estado'] == 'sin-sesion' and ['logout'] in ordenes(), 'sesión cerrada')

    print('Modo «Más cerrado»')
    estado_ts = lambda: json.load(open(os.path.join(FALSO, 'estado.json')))
    ok(n.api('GET', '/api/tailscale')[1].get('modo') == 'sencillo', 'hasta ahora, modo «Sencillo»')
    ok(n.api('POST', '/api/tailscale/conectar', {'mi_contrasena': CLAVE, 'modo': 'root'})[0] == 400, 'un modo que no existe: 400')
    os.replace(os.path.join(FALSO, 'aceptar'), os.path.join(FALSO, 'aceptar.antes'))
    antes = len(ordenes())
    s, r = n.api('POST', '/api/tailscale/conectar', {'mi_contrasena': CLAVE, 'modo': 'cerrado', 'red_casa': bool(sub)})
    ok(s == 202 and r.get('modo') == 'cerrado' and r.get('subred') == sub, f'202, modo «Más cerrado» ({s} {r})')
    ok(PEDIDOS[-1] == {'accion': 'tailscale_up', 'args': {'red_casa': bool(sub)}}, f'al ayudante solo le llega red_casa ({PEDIDOS[-1]})')
    ok(not any(x[:1] == ['up'] and '--operator=crewdeck' in x for x in ordenes()[antes:]) and estado_ts().get('operador') == '', 'up lo hace root y crewdeck deja de ser operador')
    r = esperar(n, lambda r: r.get('estado') == 'inicia-sesion')
    ok(r.get('enlace') == 'https://login.tailscale.com/a/root987' and '<svg' in (r.get('qr') or ''), f'el enlace que root leyó de up, con su QR ({r.get("enlace")})')
    open(os.path.join(FALSO, 'aceptar'), 'w').write('1')
    r = esperar(n, lambda r: r.get('estado') == 'conectado')
    ok(r['estado'] == 'conectado' and r.get('modo') == 'cerrado' and r.get('enlace') is None, 'conectado, y lo recuerda')
    s, r = n.api('POST', '/api/tailscale/desconectar')
    ok(s == 200 and r['estado'] == 'apagado' and PEDIDOS[-1]['accion'] == 'tailscale_down', 'desconectar pasa por root')
    s, r = n.api('POST', '/api/tailscale/cerrar-sesion', {'mi_contrasena': CLAVE})
    ok(s == 200 and r['estado'] == 'sin-sesion' and PEDIDOS[-1] == {'accion': 'tailscale_logout', 'args': {}}, 'cerrar sesión también')
    print('Volver a «Sencillo»')
    s, r = n.api('POST', '/api/tailscale/conectar', {'mi_contrasena': CLAVE, 'modo': 'sencillo'})
    ok(s == 202 and r.get('modo') == 'sencillo' and PEDIDOS[-1] == {'accion': 'tailscale_modo', 'args': {'modo': 'sencillo'}}, 'root le devuelve el operador a crewdeck')
    r = esperar(n, lambda r: r.get('estado') == 'conectado')
    ok(r['estado'] == 'conectado' and r.get('modo') == 'sencillo' and estado_ts().get('operador') == 'crewdeck', 'y el núcleo conecta como operador')

    print('Si tailscaled no responde')
    open(os.path.join(FALSO, 'caido'), 'w').write('1')
    s, r = n.api('GET', '/api/tailscale')
    ok(s == 200 and r['estado'] == 'parado' and 'tailscaled' in r.get('error', ''), f'lo dice ({r.get("error")})')
    s, r = n.api('POST', '/api/tailscale/conectar', {'mi_contrasena': CLAVE})
    ok(s == 502, f'y no intenta conectar ({s})')
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
