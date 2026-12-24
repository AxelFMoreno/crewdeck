# Uso: python3 -I pruebas/telegram-falso.py <ip> <puerto>; en Crewdeck: Environment=CREWDECK_TELEGRAM_API=http://<ip>:<puerto>.
# POST /_meter {update} mete un mensaje o botón; GET /_enviados devuelve (y vacía) lo que mandó Crewdeck.
# API de Telegram simulada para probar Crewdeck (solo pruebas). Token válido: el de abajo.
import json, sys, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
TOKEN = "123456789:AAFh3kZx_abcdefghijklmnopqrstuvwxyz12"
cola, enviados, lock, n = [], [], threading.Lock(), [0]
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def responder(self, obj, code=200):
        b = json.dumps(obj).encode(); self.send_response(code); self.send_header("content-type", "application/json"); self.send_header("content-length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def cuerpo(self):
        l = int(self.headers.get("content-length") or 0); return json.loads(self.rfile.read(l) or b"{}")
    def do_GET(self):
        if self.path == "/_enviados":
            with lock: v = list(enviados); enviados.clear()
            return self.responder(v)
        self.responder({"ok": False}, 404)
    def do_POST(self):
        c = self.cuerpo()
        if self.path == "/_meter":
            with lock: n[0] += 1; c["update_id"] = n[0]; cola.append(c)
            return self.responder({"ok": True})
        if not self.path.startswith("/bot" + TOKEN + "/"):
            return self.responder({"ok": False, "description": "Unauthorized"}, 401)
        m = self.path.rsplit("/", 1)[1]
        if m == "getMe": return self.responder({"ok": True, "result": {"username": "crewdeck_prueba_bot", "first_name": "Prueba"}})
        if m == "getUpdates":
            fin = time.time() + 5
            while time.time() < fin:
                with lock:
                    cola[:] = [u for u in cola if u["update_id"] >= c.get("offset", 0)]  # como Telegram: lo confirmado se descarta
                    v = list(cola)
                if v: return self.responder({"ok": True, "result": v})
                time.sleep(0.2)
            return self.responder({"ok": True, "result": []})
        with lock: enviados.append({"metodo": m, **c})
        self.responder({"ok": True, "result": {"message_id": 100 + len(enviados)} if m == "sendMessage" else True})
ThreadingHTTPServer((sys.argv[1], int(sys.argv[2])), H).serve_forever()
