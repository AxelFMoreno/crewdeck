# Prueba del encargo 68b (VPN por WebSocket y teléfonos con permiso de VPN) con un núcleo de verdad.
#   python3 -I pruebas/vpn-ws-local.py <binario crewdeck x86_64>
# Sin root: un ayudante de mentira en un socket propio (CREWDECK_AYUDANTE_SOCKET) y un «WireGuard» de eco por UDP.
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18405
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-vpnws-')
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


import base64, socket, socketserver, threading

CLAVE = 'Prueba-' + secrets.token_hex(6)
SRV = 'S' * 43 + '='
def clave_wg(n): return base64.b64encode(bytes([n]) * 32).decode()

# Ayudante de mentira (lo que haría root): guarda los pares que le manda el núcleo.
SOCK = os.path.join(DATOS, 'ayudante.sock')
PARES = {'ultimo': None, 'pedidos': []}
class Ayudante(socketserver.StreamRequestHandler):
    def handle(self):
        p = json.loads(self.rfile.readline())
        PARES['pedidos'].append(p['accion'])
        if p['accion'] == 'vpn_apagar':
            r = {'ok': {}}
        elif p['accion'] in ('vpn_activar', 'vpn_pares'):
            PARES['ultimo'] = p['args']
            r = {'ok': {'nat': True, 'ufw': True}}
        elif p['accion'] == 'vpn_estado':
            r = {'ok': {'publica': SRV, 'instalada': True, 'activa': True, 'pares': [], 'reenvio': True, 'ufw': True, 'nat': True}}
        else:
            r = {'error': 'acción desconocida: ' + p['accion']}
        self.wfile.write((json.dumps(r) + '\n').encode())
ay = socketserver.ThreadingUnixStreamServer(SOCK, Ayudante)
threading.Thread(target=ay.serve_forever, daemon=True).start()
def claves(): return [x['clave'] for x in (PARES['ultimo'] or {}).get('pares', [])]

# «WireGuard» de mentira: eco por UDP.
eco = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); eco.bind(('127.0.0.1', 0))
PUERTO_WG = eco.getsockname()[1]
def responder():
    while True:
        try: b, de = eco.recvfrom(4096)
        except OSError: return
        eco.sendto(b'eco:' + b, de)
threading.Thread(target=responder, daemon=True).start()

# Cliente WebSocket mínimo (RFC 6455).
class WS:
    def __init__(self, token, ruta='/api/vpn/ws'):
        self.s = socket.create_connection(('127.0.0.1', PUERTO), timeout=5)
        k = base64.b64encode(secrets.token_bytes(16)).decode()
        h = f'GET {ruta} HTTP/1.1\r\nHost: 127.0.0.1:{PUERTO}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {k}\r\nSec-WebSocket-Version: 13\r\n'
        if token: h += f'Authorization: Bearer {token}\r\n'
        self.s.sendall((h + '\r\n').encode())
        cab = b''
        while b'\r\n\r\n' not in cab:
            t = self.s.recv(1)
            if not t: break
            cab += t
        self.estado = int(cab.split(b' ')[1]) if cab else 0
        self.resto = b''
        if self.estado != 101:
            try: self.cuerpo = self.s.recv(4096).decode(errors='replace')
            except OSError: self.cuerpo = ''
    def mandar(self, datos, op=2):
        m = secrets.token_bytes(4)
        n = len(datos)
        cab = bytes([0x80 | op]) + (bytes([0x80 | n]) if n < 126 else bytes([0x80 | 126]) + n.to_bytes(2, 'big'))
        self.s.sendall(cab + m + bytes(b ^ m[i % 4] for i, b in enumerate(datos)))
    def _leer(self, n):
        while len(self.resto) < n:
            t = self.s.recv(4096)
            if not t: raise EOFError
            self.resto += t
        r, self.resto = self.resto[:n], self.resto[n:]
        return r
    def recibir(self):
        """→ (opcode, datos); (None, b'') si se cerró la conexión."""
        try:
            a, b = self._leer(2)
            n = b & 0x7f
            if n == 126: n = int.from_bytes(self._leer(2), 'big')
            elif n == 127: n = int.from_bytes(self._leer(8), 'big')
            return a & 0x0f, self._leer(n)
        except (EOFError, OSError):
            return None, b''
    def cerrar(self):
        try: self.s.close()
        except OSError: pass

n = Nucleo()
n.arrancar({'CREWDECK_AYUDANTE_SOCKET': SOCK})
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    ok(n.api('POST', '/api/usuarios', {'usuario': 'lucia', 'contrasena': 'otra-clave-123', 'rol': 'miembro', 'mi_contrasena': CLAVE})[0] == 201, 'crear un miembro')
    lucia = Nucleo(); lucia.api('POST', '/api/sesion', {'usuario': 'lucia', 'contrasena': 'otra-clave-123'})

    print('Con la VPN apagada')
    s, d = n.api('GET', '/api/dispositivos')
    ok(s == 200 and d.get('vpn_disponible') is False, 'no se ofrece la VPN')
    s, d = n.api('POST', '/api/dispositivos/codigo', {'direccion': n.u, 'vpn': True})
    ok(s == 409 and 'Enciende' in d.get('error', ''), f'pedir un código con VPN: 409 ({s})')

    print('Encender la VPN')
    s, d = n.api('POST', '/api/vpn/activar', {'mi_contrasena': CLAVE, 'endpoint': 'casa.ejemplo.org', 'puerto': PUERTO_WG})
    ok(s == 200 and d.get('activa'), f'encendida en el puerto {PUERTO_WG} ({s} {d})')
    s, d = n.api('GET', '/api/dispositivos')
    ok(d.get('vpn_disponible') is True, 'ahora sí se ofrece al administrador')
    s, d = lucia.api('GET', '/api/dispositivos')
    ok(s == 200 and d.get('vpn_disponible') is False, 'a un miembro no')
    s, d = lucia.api('POST', '/api/dispositivos/codigo', {'direccion': n.u, 'vpn': True})
    ok(s == 403, f'un miembro que la pide igual: 403 ({s})')

    print('Teléfono sin VPN')
    s, c = n.api('POST', '/api/dispositivos/codigo', {'direccion': n.u})
    ok(s == 200 and c.get('vpn') is False, 'código normal')
    s, sin = Nucleo().api('POST', '/api/dispositivos/conectar', {'codigo': c['codigo'], 'nombre': 'Moto', 'modelo': 'g84'})
    ok(s == 201 and sin.get('vpn') is None, 'se conecta sin VPN')
    w = WS(sin['token'])
    ok(w.estado == 403 and 'permiso' in w.cuerpo, f'su token no abre el WebSocket: {w.estado}'); w.cerrar()
    w = WS(None)
    ok(w.estado == 401, f'sin token: {w.estado}'); w.cerrar()
    w = WS('cualquiera')
    ok(w.estado == 401, f'con un token inventado: {w.estado}'); w.cerrar()

    print('Teléfono con VPN')
    s, c = n.api('POST', '/api/dispositivos/codigo', {'direccion': n.u, 'vpn': True})
    ok(s == 200 and c.get('vpn') is True, 'código con VPN')
    app = Nucleo()
    s, d = app.api('POST', '/api/dispositivos/conectar', {'codigo': c['codigo'], 'nombre': 'Galaxy', 'modelo': 'S23'})
    ok(s == 400 and 'actualiza la app' in d.get('error', ''), f'una app vieja, sin clave: 400 ({s})')
    s, d = app.api('POST', '/api/dispositivos/conectar', {'codigo': c['codigo'], 'nombre': 'Galaxy', 'modelo': 'S23', 'clave_wg': 'no-es-clave'})
    ok(s == 400, f'una clave rara: 400 ({s})')
    s, tel = app.api('POST', '/api/dispositivos/conectar', {'codigo': c['codigo'], 'nombre': 'Galaxy', 'modelo': 'S23', 'clave_wg': clave_wg(1)})
    v = tel.get('vpn') or {}
    ok(s == 201 and v.get('ws') == '/api/vpn/ws' and v.get('direccion', '').startswith('10.73.0.') and v.get('clave_servidor') == SRV, f'el código no se gastó: 201 con la VPN ({v})')
    ok(v.get('endpoint') == f'casa.ejemplo.org:{PUERTO_WG}' and '10.73.0.0/24' in v.get('permitidas', []) and v.get('keepalive') == 25 and v.get('ws_publico') is None, 'endpoint directo, rutas y keepalive (sin túnel, sin ws_publico)')
    ok('PrivateKey' not in json.dumps(tel) and 'privada' not in json.dumps(tel), 'ninguna clave privada en la respuesta')
    ok(clave_wg(1) in claves(), 'el ayudante recibió el par del teléfono')
    s, d = n.api('GET', '/api/dispositivos')
    g = next((x for x in d['dispositivos'] if x['nombre'] == 'Galaxy'), {})
    ok(g.get('permisos') == ['fotos', 'vpn'] and g.get('vpn_ip') == v['direccion'].split('/')[0], f'la lista dice sus permisos y su IP ({g.get("permisos")}, {g.get("vpn_ip")})')
    s, d = n.api('GET', '/api/vpn')
    ok(any(x['nombre'].startswith('Teléfono ') and 'Galaxy' in x['nombre'] for x in d.get('dispositivos', [])), 'y sale en la lista de la VPN')

    print('El puente')
    w = WS(tel['token'])
    ok(w.estado == 101, f'su token abre el WebSocket: {w.estado}')
    w.mandar(b'\x01paquete')
    op, b = w.recibir()
    ok(op == 2 and b == b'eco:\x01paquete', f'el paquete va por UDP a WireGuard y vuelve ({op}, {b!r})')
    w.mandar(b'otro')
    op, b = w.recibir()
    ok(b == b'eco:otro', 'otro paquete')
    w.mandar(b'texto', op=1)
    w.mandar(b'tras-texto')
    op, b = w.recibir()
    ok(b == b'eco:tras-texto', 'los mensajes de texto se ignoran sin cerrar')
    w2 = WS(tel['token'])
    ok(w2.estado == 101, 'una segunda conexión del mismo teléfono')
    op, b = w.recibir()
    ok(op in (8, None), f'cierra la anterior ({op})')
    w2.mandar(b'nueva')
    ok(w2.recibir()[1] == b'eco:nueva', 'la nueva funciona')
    w2.mandar(b'y' * 5000)
    op, b = w2.recibir()
    ok(op in (8, None), f'un mensaje de más de 2048 bytes cierra la conexión ({op})')
    w.cerrar(); w2.cerrar()

    print('Volver a conectar y quitar')
    s, c = n.api('POST', '/api/dispositivos/codigo', {'direccion': n.u, 'vpn': True})
    s, tel2 = Nucleo().api('POST', '/api/dispositivos/conectar', {'codigo': c['codigo'], 'nombre': 'Galaxy', 'modelo': 'S23', 'clave_wg': clave_wg(2)})
    ok(s == 201 and tel2['dispositivo']['id'] == tel['dispositivo']['id'], 'el mismo teléfono otra vez (misma fila)')
    ok(clave_wg(2) in claves() and clave_wg(1) not in claves(), 'su par viejo se quitó y está el nuevo')
    ok(WS(tel['token']).estado == 401, 'el token viejo ya no sirve')
    s, c = n.api('POST', '/api/dispositivos/codigo', {'direccion': n.u})
    s, tel3 = Nucleo().api('POST', '/api/dispositivos/conectar', {'codigo': c['codigo'], 'nombre': 'Galaxy', 'modelo': 'S23'})
    ok(s == 201 and clave_wg(2) not in claves(), 'conectarlo sin VPN le quita el par')
    ok(WS(tel3['token']).estado == 403, 'y ya no abre el WebSocket')
    s, c = n.api('POST', '/api/dispositivos/codigo', {'direccion': n.u, 'vpn': True})
    s, tel4 = Nucleo().api('POST', '/api/dispositivos/conectar', {'codigo': c['codigo'], 'nombre': 'Pixel', 'modelo': 'Pixel 8', 'clave_wg': clave_wg(3)})
    ok(s == 201 and clave_wg(3) in claves(), 'otro teléfono con VPN')
    s, d = n.api('DELETE', f'/api/dispositivos/{tel4["dispositivo"]["id"]}', {'mi_contrasena': CLAVE})
    ok(s == 200 and clave_wg(3) not in claves(), 'quitar el teléfono quita su par')
    s, d = n.api('GET', '/api/vpn')
    ok(not any('Pixel' in x['nombre'] for x in d.get('dispositivos', [])), 'y desaparece de la VPN')

    print('VPN apagada')
    s, c = n.api('POST', '/api/dispositivos/codigo', {'direccion': n.u, 'vpn': True})
    s, tel5 = Nucleo().api('POST', '/api/dispositivos/conectar', {'codigo': c['codigo'], 'nombre': 'Tablet', 'modelo': 'Tab', 'clave_wg': clave_wg(4)})
    ok(s == 201, 'una tablet con VPN')
    s, d = n.api('POST', '/api/vpn/apagar', {'mi_contrasena': CLAVE})
    ok(s == 200, f'apagar la VPN ({s})')
    w = WS(tel5['token'])
    ok(w.estado == 503, f'con la VPN apagada, el WebSocket da 503 ({w.estado})'); w.cerrar()
    s, b = n.api('GET', '/api/bitacora?tipo=sistema')
    txt = json.dumps(b, ensure_ascii=False)
    ok('conectó el teléfono «Galaxy» con VPN' in txt and 'entró a la VPN por el túnel' in txt, 'la bitácora lo cuenta')
finally:
    n.parar()
    ay.shutdown()
print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'))
sys.exit(1 if fallos else 0)
