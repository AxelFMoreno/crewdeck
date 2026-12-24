# Crewdeck (encargo 69): servidor DLNA (ReadyMedia, antes MiniDLNA) para que televisores y bocinas de la casa vean
# las carpetas elegidas. Solo lectura: las carpetas entran con «readonly» y la configuración la escribe el núcleo.
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends minidlna \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /var/cache/minidlna /etc/crewdeck \
 && chown 1600:1600 /var/cache/minidlna \
 && minidlnad -V
USER 1600:1600
# -S: en primer plano (como lo arranca systemd), sin demonio; -P: el pid en /tmp (el resto es de solo lectura).
ENTRYPOINT ["/usr/sbin/minidlnad", "-S", "-f", "/etc/crewdeck/minidlna.conf", "-P", "/tmp/minidlna.pid"]
