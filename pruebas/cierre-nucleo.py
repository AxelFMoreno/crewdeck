# Crewdeck se detiene enseguida aunque haya un panel abierto y un equipo esperando órdenes.
#   python3 -I pruebas/cierre-nucleo.py <binario crewdeck>
# Núcleo de usar y tirar en 127.0.0.1:18082, con sus datos en una carpeta temporal.
import http.cookiejar, json, os, secrets, shutil, subprocess, sys, tempfile, threading, time, urllib.request

BIN = sys.argv[1]; U = 'http://127.0.0.1:18082'; datos = tempfile.mkdtemp(prefix='crewdeck-cierre-')
op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar())); fallos = 0
def ok(c, t):
    global fallos
    fallos += not c; print(('  bien' if c else '  MAL ') + ' · ' + t, flush=True)
def pedir(m, r, d=None, **h):
    q = urllib.request.Request(U + r, method=m, data=None if d is None else json.dumps(d).encode(), headers={'content-type': 'application/json', 'origin': U, **h})
    return op.open(q, timeout=120)
p = subprocess.Popen([BIN, 'servir'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env={'PATH': os.environ['PATH'], 'HOME': datos, 'CREWDECK_DATOS': datos, 'CREWDECK_PUERTO': '18082'})
try:
    archivo = os.path.join(datos, 'primer-arranque')
    for _ in range(60):
        if os.path.exists(archivo): break
        time.sleep(.5)
    pedir('POST', '/api/primer-arranque', {'codigo': open(archivo).read(), 'usuario': 'prueba', 'contrasena': secrets.token_hex(8)}).read()
    c = json.load(pedir('POST', '/api/equipos/agente/codigo', {'nombre': 'prueba'}))['codigo']
    t = json.load(pedir('POST', '/api/equipo-agente/vincular', {'codigo': c, 'nombre': 'prueba', 'version': 'prueba'}))['token']
    fin = {}
    def abierta(nombre, *a, **h):
        try: r = pedir(*a, **h); fin[nombre] = (r.status, r.read()[-60:])
        except Exception as e: fin[nombre] = (0, repr(e))
    hilos = [threading.Thread(target=abierta, args=('avisos', 'GET', '/api/avisos/eventos'), daemon=True),
             threading.Thread(target=abierta, args=('órdenes', 'GET', '/api/equipo-agente/ordenes'), kwargs={'authorization': 'Bearer ' + t}, daemon=True)]
    for h in hilos: h.start()
    time.sleep(3); ok(not fin, f'las dos conexiones siguen abiertas: {fin}')
    t0 = time.time(); p.terminate()
    try: p.wait(20)
    except subprocess.TimeoutExpired: pass
    ok(p.returncode == 0 and time.time() - t0 < 5, f'se detiene en {time.time() - t0:.1f} s (salida {p.returncode})')
    for h in hilos: h.join(5)
    ok(fin.get('órdenes', (0,))[0] == 200 and b'"ordenes":[]' in fin['órdenes'][1], f"el equipo recibe una lista vacía: {fin.get('órdenes')}")
    ok(fin.get('avisos', (0,))[0] == 200, 'los avisos terminan sin error')
finally:
    if p.poll() is None: p.kill(); p.wait()
    shutil.rmtree(datos)
print(f'{fallos} fallos' if fallos else 'TODO BIEN'); sys.exit(1 if fallos else 0)
