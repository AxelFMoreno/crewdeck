# Agente Antigravity (CLI `agy` de Google) para Crewdeck (encargo 63c). Lo construye el propio servidor la primera vez.
# Google solo publica su instalador (sin paquete npm ni versión fija): se instala en /opt/agy, fuera del volumen de
# /home/agente, para que una imagen nueva traiga el CLI nuevo (el instalador solo acepta `--dir`; comprueba el sha512). El agente no puede escribir ahí (no se actualiza solo).
FROM node:22-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates ripgrep openssh-client curl \
      dbus gnome-keyring libsecret-1-0 \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /opt/agy && curl -fsSL --proto '=https' https://antigravity.google/cli/install.sh -o /tmp/instalar-agy.sh \
 && HOME=/opt/agy bash /tmp/instalar-agy.sh --dir /opt/agy/bin && rm -rf /tmp/instalar-agy.sh /opt/agy/.cache \
 && ln -s /opt/agy/bin/agy /usr/local/bin/agy && chmod -R a+rX /opt/agy && agy --version \
 && useradd -m -u 1500 -s /bin/bash agente \
 && mkdir -p /home/agente/trabajo /home/agente/.gemini/antigravity-cli && chown -R agente:agente /home/agente
# agy guarda la cuenta en el llavero del sistema (Secret Service). En el contenedor no hay escritorio: cada orden va en
# una sesión de D-Bus con un gnome-keyring abierto con una clave al azar propia de este contenedor (archivo 600).
RUN printf '%s\n' '#!/bin/sh' \
  'L="$HOME/.crewdeck-llavero"' \
  '[ -s "$L" ] || (umask 077; head -c 32 /dev/urandom | od -An -tx1 | tr -d " \n" > "$L")' \
  'exec dbus-run-session -- sh -c '"'"'gnome-keyring-daemon --unlock --components=secrets < "$1" >/dev/null 2>&1; shift; exec agy "$@"'"'"' sh "$L" "$@"' \
  > /usr/local/bin/agy-llavero && chmod 755 /usr/local/bin/agy-llavero
USER agente
WORKDIR /home/agente/trabajo
CMD ["sleep", "infinity"]
