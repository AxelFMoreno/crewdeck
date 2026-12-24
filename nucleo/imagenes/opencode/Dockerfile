# Agente OpenCode para Crewdeck (encargo 63b). Lo construye el propio servidor la primera vez que se crea uno.
# Versión fijada: subirla aquí y VERSION_IMAGEN en agentes.rs.
FROM node:22-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates ripgrep openssh-client curl \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g opencode-ai@1.19.6 && npm cache clean --force \
 && useradd -m -u 1500 -s /bin/bash agente \
 && mkdir -p /home/agente/trabajo /home/agente/.config/opencode && chown -R agente:agente /home/agente
# Sin buscar actualizaciones ni compartir conversaciones.
ENV OPENCODE_DISABLE_AUTOUPDATE=1 OPENCODE_DISABLE_SHARE=1
USER agente
WORKDIR /home/agente/trabajo
CMD ["sleep", "infinity"]
