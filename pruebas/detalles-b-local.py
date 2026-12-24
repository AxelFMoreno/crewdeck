# Prueba del encargo 55b con un núcleo de verdad en una carpeta temporal de esta máquina (sin root).
#   python3 -I pruebas/detalles-b-local.py <binario crewdeck x86_64>
# Horario de energía (validación, próximas veces en hora local, pausa, bitácora, reinicio), NFS y SSH sin el ayudante
# (validación y errores claros, nada a medias) y permisos. Lo que hace root (exportfs, sshd, rtcwake, avahi) va en la VM.
import http.cookiejar, json, os, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18397
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-detb-')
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



RTC = os.path.exists('/sys/class/rtc/rtc0/wakealarm')
CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    ok(n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})[0] == 200, 'cuenta de administrador')
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})

    print('Horario (este servidor; reloj: %s)' % ('sí' if RTC else 'no'))
    s, r = n.api('GET', '/api/equipos/0/horario')
    ok(s == 200 and r['horario'] is None and r['este_servidor'] and r['rtc'] == RTC and r['puede_encender'] == RTC and r['mac'] is False, f'sin horario ({r})')
    ok(n.api('GET', '/api/equipos/999/horario')[0] == 404, 'un equipo que no existe: 404')
    base = {'apagar': '01:00', 'dias_apagar': [1, 2, 3, 4, 5], 'mi_contrasena': CLAVE}
    for cambio, que in [({'apagar': '25:00'}, 'HH:MM'), ({'dias_apagar': []}, 'al menos un día'), ({'dias_apagar': [1, 1]}, 'al menos un día'), ({'dias_apagar': [7]}, 'al menos un día'),
                        ({'apagar': None}, 'al menos una hora'), ({'apagar': None, 'encender': '08:00', 'dias_encender': [1]}, 'también lo apaga' if RTC else 'reloj'),
                        ({'encender': '01:00', 'dias_encender': [1, 2, 3, 4, 5]}, 'misma hora' if RTC else 'reloj')]:
        s, r = n.api('PUT', '/api/equipos/0/horario', {**base, **cambio})
        ok(s == 400 and que in r.get('error', ''), f'{cambio}: {s} {r.get("error")}')
    s, r = n.api('PUT', '/api/equipos/0/horario', {**base, 'mi_contrasena': 'mala'})
    ok(s == 403, f'contraseña mala: {s}')
    s, r = n.api('PUT', '/api/equipos/0/horario', {**base, 'apagar': '1:00'})
    h = r.get('horario') or {}
    ok(s == 200 and h.get('apagar') == '01:00' and h.get('dias_apagar') == [1, 2, 3, 4, 5] and h.get('encender') is None and h.get('activo') is True, f'guardado ({r})')
    ahora = int(time.time())
    ok(isinstance(h.get('proximo_apagar'), int) and ahora < h['proximo_apagar'] <= ahora + 4 * 86400, 'dice cuándo se apagará (en menos de 4 días)')
    lt = time.localtime(h['proximo_apagar'])
    ok(lt.tm_hour == 1 and lt.tm_min == 0 and (lt.tm_wday + 1) % 7 in [1, 2, 3, 4, 5], f'a la 1:00 local de un día de lunes a viernes ({time.strftime("%a %H:%M", lt)})')
    if RTC:
        s, r = n.api('PUT', '/api/equipos/0/horario', {**base, 'encender': '08:00', 'dias_encender': [1, 2, 3, 4, 5]})
        ok(s == 200 and r['horario']['encender'] == '08:00' and time.localtime(r['horario']['proximo_encender']).tm_hour == 8, 'con reloj: también encender a las 8:00')
    s, r = n.api('PUT', '/api/equipos/0/horario', {**base, 'activo': False})
    ok(s == 200 and r['horario']['activo'] is False and r['horario']['proximo_apagar'] is None, 'en pausa: sin próximas veces')
    s, r = n.api('GET', '/api/bitacora?tipo=energia')
    ok(s == 200 and 'puso el horario' in json.dumps(r, ensure_ascii=False), 'queda en la bitácora')
    n.parar(); n.arrancar()
    n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    s, r = n.api('GET', '/api/equipos/0/horario')
    ok(s == 200 and r['horario'] and r['horario']['apagar'] == '01:00' and r['horario']['activo'] is False, 'tras reiniciar sigue ahí (y en pausa: no apaga este equipo)')
    s, r = n.api('DELETE', '/api/equipos/0/horario')
    ok(s == 200 and r['horario'] is None, 'quitar el horario')

    print('NFS sin el ayudante')
    s, r = n.api('GET', '/api/nfs')
    ok(s == 200 and r['ayudante'] is False and r['exportaciones'] == [], f'GET /api/nfs sin ayudante ({r})')
    for red in ['*', '0.0.0.0/0', '8.8.8.8', '10.0.0.0/7', '192.168.0.0/24 rw']:
        s, r = n.api('POST', '/api/nfs', {'fuente': 'disco:datos', 'ruta': '/', 'red': red, 'mi_contrasena': CLAVE})
        ok(s == 400 and 'Red no válida' in r.get('error', ''), f'red {red!r}: {s}')
    s, r = n.api('POST', '/api/nfs', {'fuente': 'personal', 'ruta': '/', 'red': '192.168.0.0/24', 'mi_contrasena': CLAVE})
    ok(s == 400 and 'discos montados' in r.get('error', ''), f'una carpeta que no es de un disco: {s}')
    s, r = n.api('POST', '/api/nfs', {'fuente': 'disco:datos', 'ruta': '/', 'red': '192.168.0.0/24', 'mi_contrasena': CLAVE})
    ok(s in (400, 404, 503), f'válida pero sin disco montado: {s} {r.get("error")}')
    ok(n.api('GET', '/api/nfs')[1]['exportaciones'] == [], 'no queda nada a medias')
    ok(n.api('DELETE', '/api/nfs/1')[0] == 404, 'quitar una que no existe: 404')

    print('SSH sin el ayudante')
    s, r = n.api('GET', '/api/sistema/ssh')
    ok(s == 200 and r == {'ayudante': False}, f'GET sin ayudante ({r})')
    s, r = n.api('PUT', '/api/sistema/ssh', {'permitir_contrasena': True, 'mi_contrasena': CLAVE})
    ok(s == 428 and 'permitir' in r.get('error', ''), f'permitir sin escribir «permitir»: {s}')
    s, r = n.api('PUT', '/api/sistema/ssh', {'permitir_contrasena': False, 'mi_contrasena': 'mala'})
    ok(s == 403, f'contraseña mala: {s}')
    s, r = n.api('PUT', '/api/sistema/ssh', {'permitir_contrasena': False, 'mi_contrasena': CLAVE})
    ok(s == 503 and 'ayudante' in r.get('error', ''), f'sin ayudante: 503 con un error claro ({r.get("error")})')

    print('Permisos')
    ok(n.api('POST', '/api/usuarios', {'usuario': 'lucia', 'contrasena': 'otra-clave-123', 'rol': 'miembro', 'mi_contrasena': CLAVE})[0] == 201, 'crear un miembro')
    m = Nucleo()
    m.api('POST', '/api/sesion', {'usuario': 'lucia', 'contrasena': 'otra-clave-123'})
    ok(all(m.api('GET', r)[0] == 403 for r in ['/api/equipos/0/horario', '/api/nfs', '/api/sistema/ssh']), 'un miembro: 403 en horario, NFS y SSH')
finally:
    n.parar()
    print('\n' + ('TODO BIEN' if not fallos else f'FALLOS: {fallos}'), flush=True)
    sys.exit(1 if fallos else 0)
