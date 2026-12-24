# Prueba del traspaso de un teléfono a una computadora (Crewdeck Lite, L4) con dos núcleos de verdad en carpetas
# temporales de esta máquina: uno en modo teléfono (`CREWDECK_MODO=android`) y otro como la computadora nueva.
#   python3 -I pruebas/traspaso-local.py <binario crewdeck x86_64>
# No toca nada fuera de sus carpetas temporales (se borran al terminar) ni usa la red de casa: todo va por 127.0.0.1.
import http.cookiejar, json, os, secrets, shutil, stat, subprocess, sys, tempfile, time, urllib.error, urllib.request

BIN = sys.argv[1]
fallos = 0
def ok(c, t):
    global fallos
    fallos += 0 if c else 1
    print(('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
    return c

class Nucleo:
    def __init__(self, nombre, puerto, android):
        self.u = f'http://127.0.0.1:{puerto}'
        self.datos = tempfile.mkdtemp(prefix=f'crewdeck-{nombre}-')
        self.op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
        env = {'PATH': os.environ['PATH'], 'HOME': self.datos, 'CREWDECK_DATOS': self.datos, 'CREWDECK_PUERTO': str(puerto)}
        if android: env['CREWDECK_MODO'] = 'android'
        self.log = open(os.path.join(self.datos, 'nucleo.log'), 'w+')
        self.p = subprocess.Popen([BIN, 'servir'], stdout=self.log, stderr=subprocess.STDOUT, env=env)
        for _ in range(80):
            if os.path.exists(os.path.join(self.datos, 'primer-arranque')) and self.api('GET', '/api/estado')[0] == 200: break
            time.sleep(.25)
    def api(self, m, r, d=None, cab=None, crudo=None):
        h = {'content-type': 'application/octet-stream' if crudo is not None else 'application/json', 'origin': self.u, **(cab or {})}
        q = urllib.request.Request(self.u + r, method=m, data=crudo if crudo is not None else (json.dumps(d).encode() if d is not None else None), headers=h)
        try:
            with self.op.open(q, timeout=120) as x: s, t = x.status, x.read()
        except urllib.error.HTTPError as e: s, t = e.code, e.read()
        except OSError as e: return 0, str(e)
        try: return s, json.loads(t or b'null')
        except ValueError: return s, t.decode(errors='replace')
    def codigo(self): return open(os.path.join(self.datos, 'primer-arranque')).read().strip()
    def cerrar(self):
        self.p.terminate()
        try: self.p.wait(10)
        except subprocess.TimeoutExpired: self.p.kill()
        shutil.rmtree(self.datos, ignore_errors=True)

CLAVE, PAQUETE = 'Ana-' + secrets.token_hex(6), 'Paquete-' + secrets.token_hex(6)
tel = Nucleo('telefono', 18190, True)
pc = Nucleo('pc', 18290, False)  # el siguiente puerto de cada uno es su intermediario de «Mis apps»
try:
    # ---------- El teléfono, con algo de datos ----------
    s, _ = tel.api('POST', '/api/primer-arranque', {'codigo': tel.codigo(), 'usuario': 'ana', 'contrasena': CLAVE})
    ok(s == 200, f'el teléfono tiene su cuenta ({s})')
    for i in range(3): tel.api('POST', '/api/notas', {'titulo': f'Nota {i}', 'cuerpo': f'Texto de la nota {i}', 'etiquetas': ['casa']})
    s, a = tel.api('POST', '/api/accesos', {'nombre': 'Jellyfin', 'tipo': 'local', 'url': 'http://192.168.0.50:8096/'})
    ok(s in (200, 201), f'notas y un acceso en «Mis apps» ({s} {a})')
    antes = {k: tel.api('GET', r)[1] for k, r in [('notas', '/api/notas'), ('accesos', '/api/accesos')]}

    # ---------- La computadora espera ----------
    s, r = pc.api('POST', '/api/traspaso/esperar', {'codigo': 'MALO0000'})
    ok(s == 403, f'esperar con un código de primer arranque equivocado: {s}')
    s, r = tel.api('POST', '/api/traspaso/esperar', {'codigo': tel.codigo() if os.path.exists(os.path.join(tel.datos, 'primer-arranque')) else 'X'})
    ok(s == 409, f'un teléfono no recibe traspasos: {s}')
    s, t = pc.api('POST', '/api/traspaso/esperar', {'codigo': pc.codigo()})
    ok(s == 200 and len(t.get('codigo', '')) == 8 and t.get('caduca_en') == 1800, f'la computadora da un código de traspaso: {s} {t}')
    s, v = pc.api('GET', '/api/traspaso')
    ok(s == 403, f'sin el código de primer arranque no se ve el estado: {s}')
    cab = {'x-crewdeck-codigo': pc.codigo()}
    s, v = pc.api('GET', '/api/traspaso', cab=cab)
    ok(v.get('estado') == 'esperando', f'esperando: {v}')
    s, r = pc.api('POST', '/api/traspaso/recibir', crudo=b'CREWDECK-PAQUETE-1\nbasura', cab={'x-crewdeck-traspaso': 'ZZZZZZZZ'})
    ok(s == 403, f'recibir sin el código de traspaso: {s} {r}')

    # ---------- El teléfono envía ----------
    base = {'direccion': pc.u + '/', 'contrasena': PAQUETE, 'chats': True, 'mi_contrasena': CLAVE}
    s, r = tel.api('POST', '/api/traspaso/enviar', {**base, 'mi_contrasena': '', 'codigo_traspaso': t['codigo']})
    ok(s == 403 and r.get('pide'), f'sin volver a escribir la contraseña no se envían los secretos: {s} {r}')
    s, r = tel.api('POST', '/api/traspaso/enviar', {**base, 'codigo_traspaso': t['codigo'][:4]})
    ok(s == 400, f'un código corto no sale del teléfono: {s}')
    s, r = tel.api('POST', '/api/traspaso/enviar', {**base, 'direccion': 'http://127.0.0.1:9', 'codigo_traspaso': t['codigo']})
    ok(s == 502 and 'No llego' in r.get('error', ''), f'una dirección que no contesta: {s} {r}')
    s, r = tel.api('POST', '/api/traspaso/enviar', {**base, 'contrasena': 'corta', 'codigo_traspaso': t['codigo']})
    ok(s == 400, f'una contraseña corta: {s}')
    t0 = time.time()
    s, r = tel.api('POST', '/api/traspaso/enviar', {**base, 'codigo_traspaso': t['codigo'].lower()[:4] + '-' + t['codigo'][4:]})
    ok(s == 200 and r.get('servidor') == pc.u and r['resumen']['cuentas']['notas'] == 3 and r['resumen']['cuentas']['accesos'] == 1,
       f'enviado en {time.time() - t0:.1f} s: {s} {r.get("tam")} bytes, cuentas {r.get("resumen", {}).get("cuentas")}')
    f = os.path.join(tel.datos, 'traspaso')
    dato = json.load(open(f)) if os.path.exists(f) else {}
    ok(dato.get('servidor') == pc.u and len(dato.get('codigo', '')) == 8 and stat.S_IMODE(os.stat(f).st_mode) == 0o600, f'deja datos/traspaso (600) para la app: {sorted(dato)}')
    ok(not [x for x in os.listdir(os.path.join(tel.datos)) if x.endswith('.crewdeck')] and not any(n.endswith('.crewdeck') for _, _, l in os.walk(tel.datos) for n in l),
       'en el teléfono no queda el paquete')
    s, r = tel.api('POST', '/api/traspaso/enviar', {**base, 'codigo_traspaso': t['codigo']})
    ok(s == 502 and 'ya se usó' in r.get('error', ''), f'el mismo código no vale dos veces: {s} {r}')

    # ---------- La computadora restaura ----------
    s, v = pc.api('GET', '/api/traspaso', cab=cab)
    ok(v.get('estado') == 'recibido' and len(v.get('id', '')) == 32, f'recibido: {v}')
    s, r = pc.api('POST', '/api/respaldo/restaurar', {'id': v['id'], 'contrasena': 'otra-contrasena', 'codigo': pc.codigo()})
    ok(s == 403, f'con otra contraseña no abre: {s}')
    s, r = pc.api('POST', '/api/respaldo/restaurar', {'id': v['id'], 'contrasena': PAQUETE, 'codigo': pc.codigo()})
    ok(s == 200 and r.get('usuarios') == ['ana'] and r['resumen']['cuentas']['notas'] == 3, f'restaurado: {s} {r.get("usuarios")} {r.get("resumen", {}).get("cuentas")}')
    for _ in range(120):
        if pc.api('GET', '/api/respaldo/restauracion')[1].get('estado') != 'restaurando': break
        time.sleep(.5)
    s, _ = pc.api('POST', '/api/sesion', {'usuario': 'ana', 'contrasena': CLAVE})
    ok(s == 200, f'en la computadora se entra con la cuenta del teléfono: {s}')
    despues = {k: pc.api('GET', r)[1] for k, r in [('notas', '/api/notas'), ('accesos', '/api/accesos')]}
    for k in antes:
        ok(json.dumps(antes[k], sort_keys=True) == json.dumps(despues[k], sort_keys=True), f'{k}: iguales en los dos')
    s, e = pc.api('GET', '/api/equipos')
    ok(s == 200 and not [x for x in e.get('equipos', []) if x.get('este_telefono')], '«Este teléfono» no viaja a la computadora')

    # ---------- El teléfono se vincula a la computadora ----------
    s, r = pc.api('POST', '/api/equipo-agente/vincular', {'codigo': dato.get('codigo', ''), 'nombre': 'Teléfono de Ana', 'version': 'android-0.5.0'})
    ok(s == 200 and len(r.get('token', '')) == 64, f'el teléfono se vincula con el código del traspaso: {s} {r.get("nombre")}')
    s, e = pc.api('GET', '/api/equipos')
    ok(any(x.get('via') == 'agente' and not x.get('este_telefono') for x in e.get('equipos', [])), 'y sale en Equipos de la computadora')

    # ---------- Ya configurada: nada más entra ----------
    s, r = pc.api('POST', '/api/traspaso/esperar', {'codigo': 'X'})
    ok(s == 409, f'esperar con cuentas: {s}')
    s, r = pc.api('POST', '/api/traspaso/recibir', crudo=b'CREWDECK-PAQUETE-1\n', cab={'x-crewdeck-traspaso': t['codigo']})
    ok(s == 409, f'recibir con cuentas: {s}')
    s, r = pc.api('POST', '/api/traspaso/enviar', {**base, 'direccion': tel.u, 'codigo': 'ABCDEFGH'})
    ok(s == 409, f'una computadora no envía traspasos: {s}')
    s, r = tel.api('POST', '/api/traspaso/enviar', {**base, 'codigo': 'ABCDEFGH'})
    ok(s == 409 and 'ya está configurada' in r.get('error', ''), f'a una computadora ya configurada no se envía: {s} {r}')
finally:
    for n in (tel, pc):
        if fallos:
            n.log.seek(0); print(f'--- registro de {n.u}\n' + n.log.read()[-1500:])
        n.cerrar()
print(f"\n{'TODO BIEN' if not fallos else f'{fallos} MAL'}")
sys.exit(1 if fallos else 0)
