# Agente de prueba: no usa ninguna cuenta; repite lo que se le pregunta. Sirve para probar Crewdeck sin gastar.
FROM debian:bookworm-slim
# curl: para probar las peticiones a Crewdeck por su socket (fase 3).
RUN apt-get update && apt-get install -y --no-install-recommends curl && rm -rf /var/lib/apt/lists/*
RUN useradd -m -u 1500 -s /bin/bash agente && mkdir -p /home/agente/trabajo && chown agente:agente /home/agente/trabajo
USER agente
WORKDIR /home/agente/trabajo
CMD ["sleep", "infinity"]
