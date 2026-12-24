#!/usr/bin/env python3
"""Cliente SMB mínimo para las pruebas reales de S4c (lo usa compartir-vm.cjs).

Necesita smbprotocol (pip install --target <dir> smbprotocol; PYTHONPATH=<dir>).
Uso: smb-cliente.py <equipo> <carpeta> <usuario> <contraseña> <orden> [archivo] [texto]
Órdenes: listar, escribir <archivo> <texto>, leer <archivo>, borrar <archivo>, entrar.
Imprime una línea JSON: {"ok": true, ...} o {"ok": false, "error": "..."}.
"""
import json
import sys

import smbclient


def main():
    equipo, carpeta, usuario, clave, orden = sys.argv[1:6]
    resto = sys.argv[6:]
    base = f"\\\\{equipo}\\{carpeta}"
    try:
        if usuario:
            smbclient.register_session(equipo, username=usuario, password=clave, auth_protocol="ntlm", connection_timeout=10)
        else:
            smbclient.register_session(equipo, username="", password="", auth_protocol="ntlm", connection_timeout=10, require_signing=False)
        if orden == "entrar":
            smbclient.listdir(base)
            r = {}
        elif orden == "listar":
            r = {"nombres": sorted(smbclient.listdir(base))}
        elif orden == "escribir":
            with smbclient.open_file(f"{base}\\{resto[0]}", mode="w") as f:
                f.write(resto[1])
            r = {}
        elif orden == "leer":
            with smbclient.open_file(f"{base}\\{resto[0]}", mode="r") as f:
                r = {"texto": f.read()}
        elif orden == "borrar":
            smbclient.remove(f"{base}\\{resto[0]}")
            r = {}
        else:
            raise ValueError("orden desconocida: " + orden)
        print(json.dumps({"ok": True, **r}, ensure_ascii=False))
    except Exception as e:  # noqa: BLE001 — la prueba solo quiere saber si falló y por qué
        print(json.dumps({"ok": False, "error": f"{type(e).__name__}: {str(e)[:160]}"}, ensure_ascii=False))
    finally:
        try:
            smbclient.reset_connection_cache()
        except Exception:  # noqa: BLE001
            pass


if __name__ == "__main__":
    main()
