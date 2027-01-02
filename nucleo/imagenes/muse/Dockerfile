# Agente Muse Code (CLI `muse` de Meta) para Crewdeck. Lo construye el propio servidor la primera vez que se crea uno.
# Meta solo publica su instalador (sin paquete npm ni versión fija; comprueba el sha256 del lanzador y del binario): se
# instala en /opt/muse, fuera del volumen de /home/agente, para que una imagen nueva traiga el CLI nuevo. El agente no
# puede escribir ahí y MUSE_NO_AUTO_UPDATE=1 le quita la puesta al día de cada hora (el binario pesa ~560 MB).
FROM node:22-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates ripgrep openssh-client curl \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /opt/muse/bin && curl -fsSL --proto '=https' https://dev.meta.ai/install.sh -o /tmp/instalar-muse.sh \
 && HOME=/opt/muse MUSE_INSTALL_DIR=/opt/muse/bin MUSE_NO_MODIFY_PATH=1 bash /tmp/instalar-muse.sh \
 && rm -rf /tmp/instalar-muse.sh /opt/muse/.cache /opt/muse/bin/.muse-update-checked-at \
 && ln -s /opt/muse/bin/muse /usr/local/bin/muse && chmod -R a+rX /opt/muse \
 && MUSE_NO_AUTO_UPDATE=1 muse --version \
 && useradd -m -u 1500 -s /bin/bash agente \
 && mkdir -p /home/agente/trabajo /home/agente/.config/muse /home/agente/.claude && chown -R agente:agente /home/agente
# Sin ponerse al día solo, sin modo contribuidor (Meta entrenaría con el trabajo del agente) y la clave fuera de las
# órdenes de shell que lance el propio agente.
ENV MUSE_NO_AUTO_UPDATE=1 MUSE_CONTRIBUTOR_MODE=0 MUSE_SHELL_DROP_META_API_KEY=1
USER agente
WORKDIR /home/agente/trabajo
CMD ["sleep", "infinity"]
