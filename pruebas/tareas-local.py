# Prueba de las tareas programadas (encargo 51) con un núcleo de verdad en una carpeta temporal de esta máquina.
#   python3 -I pruebas/tareas-local.py <binario crewdeck x86_64>
# Docker es de mentira: un `docker` en el PATH del núcleo que, para `docker exec web sh -c <orden>`, corre la orden aquí
# (dentro de la carpeta temporal). Así se prueban las órdenes, la salida, los códigos, el corte por tiempo, «saltada»,
# los avisos, el horario y el reinicio sin tocar contenedores reales. Tarda unos 3 minutos (espera al reloj).
# Al cortar por tiempo comprueba además que el `sleep` de la orden no se queda vivo.
import http.cookiejar, json, math, os, secrets, shutil, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN, PUERTO = sys.argv[1], 18390
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(time.strftime('%H:%M:%S'), ('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

DATOS = tempfile.mkdtemp(prefix='crewdeck-tareas-')
FALSO = os.path.join(DATOS, 'bin')
os.makedirs(FALSO)
with open(os.path.join(FALSO, 'docker'), 'w') as f:
    f.write('#!/bin/sh\n# docker de mentira: solo «exec web …», que corre aquí\n'
            '[ "$1" = exec ] || { echo "docker de mentira: solo exec" >&2; exit 1; }\n'
            '[ "$2" = web ] || { echo "Error response from daemon: No such container: $2" >&2; exit 1; }\n'
            '# sin exec: como el docker de verdad, cortar al cliente no mata lo que corre «dentro»\n'
            'shift 2; cd "$(dirname "$0")" || exit 1\n"$@"\nexit $?\n')  # el exit final evita que dash lo convierta en exec
os.chmod(os.path.join(FALSO, 'docker'), 0o755)

class Nucleo:
    def __init__(self):
        self.u = f'http://127.0.0.1:{PUERTO}'
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        self.log = open(os.path.join(DATOS, 'nucleo.log'), 'a+')
        self.p = None
    def arrancar(self):
        env = {'PATH': FALSO + ':' + os.environ['PATH'], 'HOME': DATOS, 'CREWDECK_DATOS': DATOS, 'CREWDECK_PUERTO': str(PUERTO)}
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

def vez(n, hid, hasta_fin=True, seg=90):
    """Espera a que esa vez termine y la devuelve con su salida."""
    fin = time.time() + seg
    while True:
        s, h = n.api('GET', f'/api/tareas/historial/{hid}')
        if s != 200 or not hasta_fin or h.get('estado') != 'en_curso' or time.time() > fin: return h
        time.sleep(.5)
def historial(n, tid): return n.api('GET', f'/api/tareas/historial?tarea={tid}')[1].get('historial', [])
def aviso_abierto(n, tid):
    return any(a['tipo'] == f'tarea:{tid}:fallo' for a in n.api('GET', '/api/monitoreo/avisos?abiertos=true')[1].get('avisos', []))

CLAVE = 'Prueba-' + secrets.token_hex(6)
n = Nucleo()
n.arrancar()
try:
    codigo = open(os.path.join(DATOS, 'primer-arranque')).read().strip()
    s, _ = n.api('POST', '/api/primer-arranque', {'codigo': codigo, 'usuario': 'admin', 'contrasena': CLAVE})
    ok(s == 200, f'cuenta de administrador ({s})')
    s, _ = n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})

    # ---------- Vista previa del horario ----------
    s, r = n.api('POST', '/api/tareas/cron', {'cron': '30  8 * *   1-5'})
    ok(s == 200 and r['cuando'] == 'De lunes a viernes a las 08:30' and r['cron'] == '30 8 * * 1-5' and len(r['proximas']) == 3, f'vista previa: {r}')
    lt = [time.localtime(x) for x in r['proximas']]
    ok(all(x.tm_hour == 8 and x.tm_min == 30 and x.tm_wday < 5 for x in lt), 'las próximas son de lunes a viernes a las 08:30, hora de esta máquina')
    for malo, que in [('* * * * *', '12 veces'), ('0 0 31 2 *', 'no toca nunca'), ('0 25 * * *', 'hora'), ('0 3 * *', '5 campos')]:
        s, r = n.api('POST', '/api/tareas/cron', {'cron': malo})
        ok(s == 400 and que in r.get('error', ''), f'«{malo}»: {s} {r.get("error")}')

    # ---------- Crear: contraseña y validación ----------
    base = {'nombre': 'Saludo', 'tipo': 'contenedor', 'cron': '0 3 * * *', 'contenedor': 'web', 'orden': 'echo hola; echo "password=secreto123"'}
    s, r = n.api('POST', '/api/tareas', base)
    ok(s == 428, f'una orden sin contraseña: {s} {r.get("error")}')
    s, r = n.api('POST', '/api/tareas', {**base, 'contrasena': 'mala-' + secrets.token_hex(3)})
    ok(s == 403, f'con una contraseña equivocada: {s}')
    for cambio, que in [({'contenedor': 'a;b'}, 'contenedor'), ({'tipo': 'equipo', 'equipo': 99}, 'no existe'), ({'orden': ' '}, 'orden'), ({'limite_min': 0}, 'límite'), ({'tipo': 'agente', 'sala': 5, 'mensaje': 'x'}, 'sala')]:
        s, r = n.api('POST', '/api/tareas', {**base, **cambio, 'contrasena': CLAVE})
        ok(s == 400 and que in r.get('error', ''), f'{cambio}: {s} {r.get("error")}')
    s, t1 = n.api('POST', '/api/tareas', {**base, 'contrasena': CLAVE})
    ok(s == 201 and t1['cuando'] == 'Cada día a las 03:00' and t1['equipo'] is None and len(t1['proximas']) == 3, f'creada: {s}')
    s, r = n.api('POST', '/api/tareas', {**base, 'nombre': 'saludo', 'contrasena': CLAVE})
    ok(s == 409, f'el nombre no se repite: {s}')

    # ---------- Ejecutar ahora ----------
    s, r = n.api('POST', f'/api/tareas/{t1["id"]}/ahora')
    h = vez(n, r.get('historial'))
    ok(s == 200 and h['estado'] == 'bien' and h['codigo'] == 0 and h['por'] == 'admin' and 'hola' in h['salida'], f'bien: {h.get("estado")} {h.get("salida")!r}')
    ok('secreto123' not in h['salida'], 'las claves de la salida se tapan')

    # ---------- Una que falla: aviso, y se cierra al recuperarse ----------
    s, t2 = n.api('POST', '/api/tareas', {**base, 'nombre': 'Falla', 'orden': 'echo algo salió mal >&2; exit 3', 'contrasena': CLAVE})
    h = vez(n, n.api('POST', f'/api/tareas/{t2["id"]}/ahora')[1]['historial'])
    ok(h['estado'] == 'fallo' and h['codigo'] == 3 and 'algo salió mal' in h['salida'], f'falla con su código y su error: {h["estado"]} {h["codigo"]}')
    ok(aviso_abierto(n, t2['id']), 'abre un aviso')
    bit = json.dumps(n.api('GET', '/api/bitacora')[1], ensure_ascii=False)
    ok('La tarea «Falla» falló (código 3): algo salió mal' in bit and 'creó la tarea programada «Saludo»' in bit, 'y queda en la bitácora')
    s, r = n.api('PUT', f'/api/tareas/{t2["id"]}', {**base, 'nombre': 'Falla', 'orden': 'true'})
    ok(s == 428, f'cambiar la orden pide la contraseña: {s}')
    s, r = n.api('PUT', f'/api/tareas/{t2["id"]}', {**base, 'nombre': 'Falla', 'orden': 'true', 'contrasena': CLAVE})
    vez(n, n.api('POST', f'/api/tareas/{t2["id"]}/ahora')[1]['historial'])
    ok(s == 200 and not aviso_abierto(n, t2['id']), 'al salir bien, el aviso se cierra')
    s, r = n.api('PUT', f'/api/tareas/{t2["id"]}', {**base, 'nombre': 'Falla', 'orden': 'true', 'cron': '5 4 * * *'})
    ok(s == 200 and r['cuando'] == 'Cada día a las 04:05', f'cambiar solo el horario no la pide: {s}')
    s, r = n.api('PUT', f'/api/tareas/{t2["id"]}', {**base, 'nombre': 'Falla', 'contenedor': 'otro', 'orden': 'true'})
    ok(s == 428, f'cambiar el contenedor sí: {s}')
    s, tn = n.api('POST', '/api/tareas', {**base, 'nombre': 'Sin contenedor', 'contenedor': 'nohay', 'contrasena': CLAVE})
    h = vez(n, n.api('POST', f'/api/tareas/{tn["id"]}/ahora')[1]['historial'])
    ok(h['estado'] == 'fallo' and 'No such container' in h['salida'], f'un contenedor que no existe: {h["salida"]!r}')

    # ---------- El horario, «saltada» y el corte por tiempo ----------
    ahora = time.time()
    objetivo = math.floor(ahora / 60) * 60 + 60
    if objetivo - ahora < 25: objetivo += 60
    m = time.localtime(objetivo).tm_min
    s, tp = n.api('POST', '/api/tareas', {**base, 'nombre': 'Programada', 'cron': f'{m} * * * *', 'orden': 'echo programada', 'contrasena': CLAVE})
    s2, tl = n.api('POST', '/api/tareas', {**base, 'nombre': 'Larga', 'cron': f'{m} * * * *', 'orden': 'sleep 300', 'limite_min': 2, 'contrasena': CLAVE})
    ok(s == 201 and s2 == 201 and time.localtime(tp['proximas'][0]).tm_min == m, f'dos tareas para el minuto {m} (cada hora)')
    t_larga = time.time()
    hl = n.api('POST', f'/api/tareas/{tl["id"]}/ahora')[1]['historial']
    s, r = n.api('POST', f'/api/tareas/{tl["id"]}/ahora')
    ok(s == 409, f'mientras corre, no se lanza otra vez: {s}')
    s, r = n.api('POST', f'/api/tareas/{tl["id"]}/activa', {'activa': True})
    print(f'          … esperando al minuto {m} ({round(objetivo - time.time())} s)', flush=True)
    time.sleep(max(0, objetivo - time.time()) + 6)
    hp = historial(n, tp['id'])
    ok(len(hp) == 1 and hp[0]['por'] == 'horario', f'la programada corrió sola a su hora: {hp}')
    ok(hp and vez(n, hp[0]['id'])['estado'] == 'bien', 'y salió bien')
    hs = [x for x in historial(n, tl['id']) if x['estado'] == 'saltada']
    ok(len(hs) == 1 and hs[0]['por'] == 'horario', f'la larga, que seguía corriendo, quedó saltada: {[x["estado"] for x in historial(n, tl["id"])]}')
    time.sleep(max(0, t_larga + 123 - time.time()))
    h = vez(n, hl, seg=15)
    ok(h['estado'] == 'fallo' and 'tardó más de 2 min' in h['salida'] and 120 <= h['fin'] - h['inicio'] <= 124, f'a los 2 min se corta: {h["estado"]} {h["salida"]!r} ({h["fin"] - h["inicio"]} s)')
    time.sleep(4)
    vivo = subprocess.run(['pgrep', '-f', '-x', 'sleep 300'], capture_output=True).returncode == 0
    ok(not vivo, 'y la orden no se queda viva «dentro» (timeout la mata)')
    ok(aviso_abierto(n, tl['id']), 'con su aviso')
    s, _ = n.api('POST', f'/api/tareas/{tl["id"]}/activa', {'activa': False})
    lista = {x['id']: x for x in n.api('GET', '/api/tareas')[1]['tareas']}
    ok(not aviso_abierto(n, tl['id']) and lista[tl['id']]['proximas'] == [] and not lista[tl['id']]['activa'], 'apagarla cierra su aviso y ya no tiene próxima vez')
    ok(lista[tp['id']]['ultima']['estado'] == 'bien' and lista[tl['id']]['ultima']['estado'] == 'fallo', 'la lista dice cómo fue la última (sin contar las saltadas)')

    # ---------- Reinicio a media tarea ----------
    s, td = n.api('POST', '/api/tareas', {**base, 'nombre': 'Dormir', 'orden': 'sleep 30', 'contrasena': CLAVE})
    hd = n.api('POST', f'/api/tareas/{td["id"]}/ahora')[1]['historial']
    time.sleep(1)
    n.parar(); n.arrancar(); n.api('POST', '/api/sesion', {'usuario': 'admin', 'contrasena': CLAVE})
    h = vez(n, hd, hasta_fin=False)
    ok(h['estado'] == 'fallo' and 'Crewdeck se reinició' in h['salida'], f'si Crewdeck se reinicia a media tarea, esa vez queda como fallo: {h["estado"]} {h["salida"]!r}')
    ok(len(n.api('GET', '/api/tareas')[1]['tareas']) == 6, 'y las tareas siguen ahí')

    # ---------- Quitar ----------
    s, _ = n.api('DELETE', f'/api/tareas/{t1["id"]}')
    s2, _ = n.api('GET', f'/api/tareas/historial/{n.api("GET", "/api/tareas/historial?limite=500")[1]["historial"][-1]["id"]}')
    ok(s == 200 and historial(n, t1['id']) == [] and s2 == 200, 'quitar una tarea borra su historial (y solo el suyo)')
    ok('quitó la tarea programada «Saludo»' in json.dumps(n.api('GET', '/api/bitacora')[1], ensure_ascii=False), 'y lo anota')
finally:
    n.parar()
    if fallos:
        n.log.seek(0); print('--- registro del núcleo\n' + n.log.read()[-2000:])
    shutil.rmtree(DATOS, ignore_errors=True)
print(f"\n{'TODO BIEN' if not fallos else f'HAY {fallos} FALLOS'}")
sys.exit(1 if fallos else 0)
