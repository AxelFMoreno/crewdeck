# Agente Claude Code para Crewdeck. Lo construye el propio servidor la primera vez que se crea una instancia.
FROM node:22-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends git ca-certificates ripgrep openssh-client \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g @anthropic-ai/claude-code@2.1.358 && npm cache clean --force \
 && useradd -m -u 1500 -s /bin/bash agente \
 && mkdir -p /home/agente/trabajo && chown agente:agente /home/agente/trabajo
USER agente
WORKDIR /home/agente/trabajo
ENV DISABLE_AUTOUPDATER=1
CMD ["sleep", "infinity"]
