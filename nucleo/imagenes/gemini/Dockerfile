# Agente Gemini CLI para Crewdeck (encargo 63). Lo construye el propio servidor la primera vez que se crea uno.
# Versión fijada: subirla aquí y VERSION_IMAGEN en agentes.rs.
FROM node:22-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates ripgrep openssh-client curl \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g @google/gemini-cli@0.74.1 && npm cache clean --force \
 && useradd -m -u 1500 -s /bin/bash agente \
 && mkdir -p /home/agente/trabajo /home/agente/.gemini && chown -R agente:agente /home/agente
USER agente
WORKDIR /home/agente/trabajo
# Sin buscar actualizaciones ni mandar estadísticas; la carpeta de trabajo es de confianza (el límite es el contenedor).
RUN printf '%s\n' '{"general":{"disableAutoUpdate":true,"disableUpdateNag":true},"privacy":{"usageStatisticsEnabled":false},"security":{"folderTrust":{"enabled":false}}}' > /home/agente/.gemini/settings.json
CMD ["sleep", "infinity"]
