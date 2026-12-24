# Agente Codex (OpenAI) para Crewdeck (encargo 63). Lo construye el propio servidor la primera vez que se crea uno.
# Versión fijada: subirla aquí y VERSION_IMAGEN en agentes.rs.
FROM node:22-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates ripgrep openssh-client curl \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g @openai/codex@0.179.0 && npm cache clean --force \
 && useradd -m -u 1500 -s /bin/bash agente \
 && mkdir -p /home/agente/trabajo /home/agente/.codex && chown -R agente:agente /home/agente
USER agente
WORKDIR /home/agente/trabajo
# Las credenciales en archivo (no hay llavero en el contenedor) y sin buscar actualizaciones.
RUN printf '%s\n' 'cli_auth_credentials_store = "file"' 'check_for_update_on_startup = false' > /home/agente/.codex/config.toml
CMD ["sleep", "infinity"]
