#!/bin/bash
# Desinstala Crewdeck. Pregunta antes de borrar los datos. Nunca toca los discos de datos.
set -euo pipefail
[[ $EUID -eq 0 ]] || { echo "Usa: sudo bash desinstalar.sh"; exit 1; }
systemctl disable --now crewdeck crewdeck-ayudante 2>/dev/null || true
# Las reglas del cortafuegos que puso el instalador (con el comentario «crewdeck»).
if command -v ufw >/dev/null; then
  while n=$(ufw status numbered 2>/dev/null | grep -m1 '# crewdeck$' | sed -E 's/^\[ *([0-9]+)\].*/\1/'); [[ -n $n ]]; do ufw --force delete "$n" >/dev/null || break; done
fi
rm -f /etc/systemd/system/docker.service.d/crewdeck-anclas.conf /etc/systemd/system/crewdeck.service /etc/systemd/system/crewdeck-ayudante.service /usr/local/bin/crewdeck /usr/local/bin/crewdeck.anterior
# Anclas del portero: se desmontan y solo se borran las que quedan vacías (nunca rm -rf: llevan los datos dentro).
if [[ -d /var/lib/anclas-crewdeck ]]; then
  for a in /var/lib/anclas-crewdeck/*; do [[ -e $a ]] && umount -l "$a" 2>/dev/null || true; done
  find /var/lib/anclas-crewdeck -mindepth 1 -maxdepth 1 -empty -delete 2>/dev/null || true
  rmdir /var/lib/anclas-crewdeck 2>/dev/null || true
fi
# Carpetas compartidas por SMB: se deja de compartir (los usuarios SMB del grupo crewdeck-smb se quedan; ver README).
if [[ -f /etc/samba/crewdeck.conf ]]; then
  sed -i '/^# Carpetas compartidas desde Crewdeck$/d; \#^include = /etc/samba/crewdeck.conf$#d' /etc/samba/smb.conf
  rm -f /etc/samba/crewdeck.conf
  systemctl is-active -q smbd && smbcontrol smbd reload-config 2>/dev/null || true
fi
systemctl daemon-reload
HAY_BOVEDA=""; [[ -f /var/lib/crewdeck-boveda/boveda.img ]] && HAY_BOVEDA=1
# Bóveda de secretos (modo blindado o TPM): al parar el ayudante el guardia ya no protege; se desmonta y se cierra.
if grep -q " /var/lib/crewdeck/secretos " /proc/mounts; then umount /var/lib/crewdeck/secretos 2>/dev/null || umount -l /var/lib/crewdeck/secretos || true; fi
[[ -e /dev/mapper/crewdeck-boveda ]] && cryptsetup close crewdeck-boveda 2>/dev/null || true
read -r -p "¿Borrar también los datos de Crewdeck (/var/lib/crewdeck y /etc/crewdeck)? [s/N] " r < /dev/tty || r=n
if [[ ${r,,} == s* ]]; then rm -rf /var/lib/crewdeck /etc/crewdeck /var/lib/crewdeck-boveda /var/lib/crewdeck-guardia /run/crewdeck-guardia; userdel crewdeck 2>/dev/null || true; echo "Datos borrados."; else echo "Datos conservados en /var/lib/crewdeck${HAY_BOVEDA:+ (los secretos, en /var/lib/crewdeck-boveda)}."; fi
echo "Crewdeck desinstalado."
