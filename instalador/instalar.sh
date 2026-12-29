#!/bin/bash
# Instalador de Crewdeck para Ubuntu (24.04+) y Debian (12+).
#   curl -fsSL <url>/instalar.sh | sudo bash
#   sudo bash instalar.sh [--puerto 8080] [--binario ./crewdeck] [--url URL-BASE] [--sha256 SUMA] [--sin-docker] [--blindado]
#   --blindado: modo blindado desde el principio (se niega a root y sudo abrir los archivos de Crewdeck y se avisa de cada intento)
#   sudo bash instalar.sh --equipo   (equipo administrado: solo el agente; se vincula desde otro Crewdeck)
set -euo pipefail
PUERTO=8080; BINARIO=""; SIN_DOCKER=0; EQUIPO=0; BLINDADO=0
# Suma fijada de antemano (de la página de la versión, no del mismo servidor que el binario): manda sobre la descargada.
SHA_FIJA=${CREWDECK_SHA256:-}
URL_BASE=${CREWDECK_URL:-https://github.com/AxelFMoreno/crewdeck/releases/latest/download}
while [[ $# -gt 0 ]]; do
  case $1 in
    --puerto) PUERTO=$2; shift ;;
    --binario) BINARIO=$2; shift ;;
    --url) URL_BASE=$2; shift ;;
    --sha256) SHA_FIJA=$2; shift ;;
    --sin-docker) SIN_DOCKER=1 ;;
    --equipo) EQUIPO=1 ;;
    --blindado) BLINDADO=1 ;;
    -h|--help) sed -n 2,6p "$0" 2>/dev/null || echo "Uso: sudo bash instalar.sh [--puerto 8080] [--binario ./crewdeck] [--url URL-BASE] [--sha256 SUMA] [--sin-docker] [--equipo]"; exit 0 ;;
    *) echo "Opción desconocida: $1"; exit 2 ;;
  esac; shift
done

paso() { printf '\n\033[1;33m==> %s\033[0m\n' "$*"; }
bien() { printf '    \033[32m✓\033[0m %s\n' "$*"; }
falla() { printf '\n\033[1;31mNo se pudo instalar: %s\033[0m\n%s\n' "$1" "${2:-}"; exit 1; }
[[ $PUERTO =~ ^[0-9]{1,5}$ ]] && (( PUERTO >= 1 && PUERTO <= 65535 )) || falla "el puerto «$PUERTO» no es válido" "Usa un número entre 1 y 65535."
[[ -z $SHA_FIJA || $SHA_FIJA =~ ^[0-9a-fA-F]{64}$ ]] || falla "la suma --sha256 no es válida" "Son 64 caracteres hexadecimales (sha256)."
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
# La de instalador/llave-actualizaciones.pub (la que va dentro del binario para las actualizaciones).
LLAVE_PUBLICA=RWThFk+U82FxWvfJ1/Ioleuxs7rqL88APTdVbLzvosc6B3BZ3qZpjc0d
bajar_binario() {
  if [[ -n $BINARIO ]]; then
    cp "$BINARIO" "$TMP/crewdeck"
    if [[ -n $SHA_FIJA ]]; then
      (cd "$TMP" && echo "${SHA_FIJA,,}  crewdeck" | sha256sum -c --quiet) || falla "el binario no coincide con la suma --sha256"
    fi
  else
    # Por HTTPS no se acepta que una redirección baje a http. Por http, la suma que viene del mismo servidor solo
    # detecta descargas dañadas, no alteradas: hace falta la suma fijada (--sha256 o CREWDECK_SHA256).
    local proto=()
    [[ $URL_BASE == https://* ]] && proto=(--proto =https --proto-redir =https)
    curl -fsSL "${proto[@]}" "$URL_BASE/crewdeck-$OBJ" -o "$TMP/crewdeck" || falla "no se pudo descargar Crewdeck" "$URL_BASE/crewdeck-$OBJ"
    local suma firmada=""
    if [[ -n $SHA_FIJA ]]; then
      suma=${SHA_FIJA,,}
    elif command -v minisign >/dev/null 2>&1; then
      # Revisión externa, punto 10: con minisign, la suma sale del version.json firmado con la llave de Crewdeck (la misma
      # que comprueba el panel al actualizar): una descarga alterada en el servidor no pasa.
      curl -fsSL "${proto[@]}" "$URL_BASE/version.json" -o "$TMP/version.json" || falla "no se pudo descargar version.json"
      curl -fsSL "${proto[@]}" "$URL_BASE/version.json.minisig" -o "$TMP/version.json.minisig" || falla "la versión publicada no trae firma (version.json.minisig)"
      minisign -Vqm "$TMP/version.json" -P "$LLAVE_PUBLICA" || falla "la firma de la versión no es válida" "Alguien pudo cambiar la descarga: no instales esto."
      suma=$(grep -o "\"$OBJ\": *\"[0-9a-f]\{64\}\"" "$TMP/version.json" | grep -o '[0-9a-f]\{64\}' | head -1)
      firmada=" (firma de Crewdeck comprobada)"
    else
      printf '    \033[1;33m!\033[0m Sin minisign no se comprueba la firma de la versión (solo la suma del mismo servidor). Para comprobarla: sudo apt install minisign\n'
      [[ $URL_BASE == https://* ]] || printf '    \033[1;33m!\033[0m Descarga sin cifrar (%s): sin --sha256 no se puede saber si alguien la cambió por el camino.\n' "$URL_BASE"
      curl -fsSL "${proto[@]}" "$URL_BASE/crewdeck-$OBJ.sha256" -o "$TMP/crewdeck.sha256" || falla "no se pudo descargar la suma de verificación"
      suma=$(cut -d' ' -f1 "$TMP/crewdeck.sha256")
    fi
    [[ $suma =~ ^[0-9a-f]{64}$ ]] || falla "la suma de verificación no es válida"
    (cd "$TMP" && echo "$suma  crewdeck" | sha256sum -c --quiet) || falla "la descarga está dañada o fue alterada"
    bien "Descarga verificada${SHA_FIJA:+ (con la suma fijada)}$firmada"
  fi
  chmod 755 "$TMP/crewdeck"; "$TMP/crewdeck" version >/dev/null || falla "el binario no funciona en este equipo"
}

paso "Comprobando el sistema"
[[ $EUID -eq 0 ]] || falla "hay que ejecutarlo como administrador" "Usa: sudo bash instalar.sh"
[[ -r /etc/os-release ]] || falla "no se reconoce el sistema"
. /etc/os-release
case "$ID" in
  ubuntu) [[ ${VERSION_ID%%.*} -ge 24 ]] || falla "Ubuntu $VERSION_ID es muy antiguo" "Crewdeck necesita Ubuntu 24.04 o más nuevo." ;;
  debian) [[ ${VERSION_ID%%.*} -ge 12 ]] || falla "Debian $VERSION_ID es muy antiguo" "Crewdeck necesita Debian 12 o más nuevo." ;;
  *) falla "sistema no compatible ($PRETTY_NAME)" "Por ahora Crewdeck funciona en Ubuntu y Debian." ;;
esac
case "$(uname -m)" in
  x86_64) OBJ=x86_64-unknown-linux-gnu ;;
  aarch64) OBJ=aarch64-unknown-linux-gnu ;;
  *) falla "arquitectura no compatible ($(uname -m))" ;;
esac
bien "$PRETTY_NAME · $(uname -m)"
LIBRE=$(df -Pm /var | awk 'NR==2{print $4}'); [[ $LIBRE -ge 1024 ]] || falla "poco espacio en /var (${LIBRE} MB)" "Hace falta al menos 1 GB libre."
bien "Espacio libre: $((LIBRE/1024)) GB"

# ---------- Equipo administrado: solo el agente de equipo ----------
if [[ $EQUIPO -eq 1 ]]; then
  paso "Instalando el agente de equipo"
  if ! command -v curl >/dev/null; then apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq ca-certificates curl >/dev/null; fi
  command -v systemctl >/dev/null || falla "hace falta systemd"
  bajar_binario
  install -m 755 "$TMP/crewdeck" /usr/local/bin/crewdeck-equipo
  cat > /etc/systemd/system/crewdeck-equipo.service <<'FIN'
[Unit]
Description=Crewdeck: agente de equipo (medidas y órdenes para Crewdeck)
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/crewdeck-equipo equipo
Restart=always
RestartSec=10

[Install]
WantedBy=multi-user.target
FIN
  systemctl daemon-reload
  systemctl enable crewdeck-equipo >/dev/null 2>&1
  systemctl restart crewdeck-equipo
  bien "$(/usr/local/bin/crewdeck-equipo version) como servicio crewdeck-equipo"
  if [[ -f /etc/crewdeck-equipo/config.json ]]; then
    printf '\n\033[1;32mAgente actualizado.\033[0m Este equipo ya estaba vinculado.\n\n'; exit 0
  fi
  for _ in $(seq 1 20); do [[ -f /etc/crewdeck-equipo/emparejar.codigo ]] && break; sleep 0.5; done
  CODIGO=$(cat /etc/crewdeck-equipo/emparejar.codigo 2>/dev/null || true)
  [[ -n $CODIGO ]] || falla "el agente no arrancó" "Revisa: sudo journalctl -u crewdeck-equipo -n 30"
  printf '\n\033[1;32mEste equipo está listo para que lo administre tu Crewdeck.\033[0m\n\n'
  printf '  En tu Crewdeck: Equipos > Agregar > Encontrados en tu red > «%s»\n' "$(hostname)"
  printf '  Código para vincularlo: \033[1m%s\033[0m  (se puede volver a ver con: sudo crewdeck-equipo equipo codigo)\n\n' "$CODIGO"
  printf '  Para quitarlo: sudo crewdeck-equipo equipo desinstalar\n\n'
  exit 0
fi

if ss -ltn "( sport = :$PUERTO )" | grep -q LISTEN && ! systemctl is-active -q crewdeck 2>/dev/null; then
  falla "el puerto $PUERTO está ocupado" "Elige otro con --puerto 9090."
fi
bien "Puerto $PUERTO disponible"

paso "Instalando lo necesario"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
PAQ=(ca-certificates curl git smartmontools openssh-client sshpass nut-client restic wireguard-tools iptables rsync)
# Teléfonos y tablets Android por ADB (USB o depuración inalámbrica).
apt-cache show adb >/dev/null 2>&1 && PAQ+=(adb)
# Formatear discos desde el panel: exFAT para USB que también se usen en Windows o Mac.
for p in exfatprogs xfsprogs mdadm; do apt-cache show "$p" >/dev/null 2>&1 && PAQ+=("$p"); done
# Wifi (si el equipo tiene): buscar redes (iw) y conectarse con netplan (wpasupplicant).
if ls -d /sys/class/net/*/wireless >/dev/null 2>&1; then for p in iw wpasupplicant; do dpkg -s "$p" >/dev/null 2>&1 || PAQ+=("$p"); done; fi
if [[ $SIN_DOCKER -eq 0 ]] && ! command -v docker >/dev/null; then PAQ+=(docker.io); apt-cache show docker-buildx >/dev/null 2>&1 && PAQ+=(docker-buildx); fi
# docker compose: docker-compose-v2 en Ubuntu, docker-compose (v2) en Debian.
if [[ $SIN_DOCKER -eq 0 ]] && ! docker compose version >/dev/null 2>&1; then
  for p in docker-compose-v2 docker-compose; do apt-cache show "$p" >/dev/null 2>&1 && { PAQ+=("$p"); break; }; done
fi
# Compartir carpetas por SMB: Samba se instala, pero queda apagado hasta que se comparta la primera carpeta.
SAMBA_NUEVO=0
if ! dpkg -s samba >/dev/null 2>&1; then PAQ+=(samba); SAMBA_NUEVO=1; fi
# wsdd2: que el servidor aparezca en «Red» de Windows. Va atado a smbd y se enciende con él.
WSDD_NUEVO=0
if ! dpkg -s wsdd2 >/dev/null 2>&1 && apt-cache show wsdd2 >/dev/null 2>&1; then PAQ+=(wsdd2); WSDD_NUEVO=1; fi
apt-get install -y -qq "${PAQ[@]}" >/dev/null
if [[ $SAMBA_NUEVO -eq 1 ]]; then systemctl disable --now smbd nmbd >/dev/null 2>&1 || true; fi
# wsdd2 arrancaría smbd al iniciar el equipo (BindsTo): apagado mientras smbd no esté activado.
# (Al instalarse arranca y tira de smbd: si smbd no estaba activado, se apagan los dos.)
if [[ $WSDD_NUEVO -eq 1 ]] && ! systemctl is-enabled -q smbd 2>/dev/null; then
  systemctl disable --now wsdd2 >/dev/null 2>&1 || true
  systemctl stop smbd nmbd >/dev/null 2>&1 || true
fi
getent group crewdeck-smb >/dev/null || groupadd --system crewdeck-smb
command -v docker >/dev/null && systemctl enable --now docker >/dev/null 2>&1 || true
bien "Paquetes: ${PAQ[*]}"

paso "Instalando Crewdeck"
bajar_binario
if [[ -x /usr/local/bin/crewdeck ]]; then cp /usr/local/bin/crewdeck /usr/local/bin/crewdeck.anterior; fi
install -m 755 "$TMP/crewdeck" /usr/local/bin/crewdeck
id crewdeck >/dev/null 2>&1 || useradd --system --home /var/lib/crewdeck --shell /usr/sbin/nologin crewdeck
# Fuera del grupo docker (equivale a root): el núcleo usa Docker por el portero del ayudante (socket filtrado).
if id -nG crewdeck 2>/dev/null | tr ' ' '\n' | grep -qx docker; then gpasswd -d crewdeck docker >/dev/null 2>&1 || true; fi
# adb por USB: las reglas de udev del paquete dan el acceso al grupo plugdev.
getent group plugdev >/dev/null && usermod -aG plugdev crewdeck
install -d -m 700 -o crewdeck -g crewdeck /var/lib/crewdeck
install -d -m 755 /etc/crewdeck
[[ -f /etc/crewdeck/crewdeck.env ]] || printf 'CREWDECK_PUERTO=%s\nCREWDECK_DATOS=/var/lib/crewdeck\n' "$PUERTO" > /etc/crewdeck/crewdeck.env
# Las unidades salen del binario ya comprobado (antes se bajaban por http sin suma y su ExecStart corre como root; y con
# «curl | sudo bash» se cogía un crewdeck.service de la carpeta desde la que se lanzaba). Segunda auditoría 2026-12.
for u in crewdeck crewdeck-ayudante; do
  /usr/local/bin/crewdeck unidad "$u.service" > "$TMP/$u.service" && [[ -s $TMP/$u.service ]] || falla "el binario no trae la unidad $u.service"
  install -m 644 "$TMP/$u.service" /etc/systemd/system/$u.service
done
install -d -m 755 /mnt/crewdeck
# Anclas del portero: antes de que Docker arranque contenedores (al encender o al reiniciarse Docker), las carpetas que
# el núcleo podría cambiar por un enlace vuelven a quedar sujetas sin seguir enlaces. El «-» hace que nunca lo frene.
install -d -m 755 /etc/systemd/system/docker.service.d
printf '[Service]\nExecStartPre=-/usr/local/bin/crewdeck portero-anclas\n' > /etc/systemd/system/docker.service.d/crewdeck-anclas.conf
systemctl daemon-reload
systemctl enable crewdeck-ayudante crewdeck >/dev/null 2>&1
systemctl restart crewdeck-ayudante
systemctl restart crewdeck
bien "$(/usr/local/bin/crewdeck version) como servicio crewdeck"

# Revisión externa (baja): solo desde las redes privadas, no desde cualquier sitio (el acceso de fuera va por el túnel).
if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  for red in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16; do ufw allow from "$red" to any port "$PUERTO" proto tcp comment crewdeck >/dev/null; done
  bien "Cortafuegos: puerto $PUERTO abierto solo para la red de casa"
fi

paso "Arrancando"
for _ in $(seq 1 30); do curl -sf "http://127.0.0.1:$PUERTO/api/salud" >/dev/null && break; sleep 1; done
curl -sf "http://127.0.0.1:$PUERTO/api/salud" >/dev/null || falla "el servicio no respondió" "Revisa: sudo journalctl -u crewdeck -n 50 y sudo crewdeck diagnostico"
if [[ $BLINDADO -eq 1 ]]; then
  paso "Modo blindado"
  # Aún no hay ningún administrador: el ayudante lo activa solo en cuanto se cree el primero (marca).
  install -m 600 /dev/null /etc/crewdeck/blindado-pendiente
  bien "Se activará solo en cuanto crees el primer administrador (se negará a root y sudo abrir los archivos de Crewdeck y cada intento quedará avisado)"
  printf '    Salida de emergencia (si te quedas fuera): sudo crewdeck blindado desactivar\n'
fi
IP=$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="src") print $(i+1)}'); IP=${IP:-$(hostname -I | awk '{print $1}')}
CODIGO=$(cat /var/lib/crewdeck/primer-arranque 2>/dev/null | tr -d '\n' || true)
printf '\n\033[1;32mCrewdeck está listo.\033[0m\n\n'
printf '  Abre \033[1mhttps://%s:%s\033[0m para continuar.\n' "$IP" "$PUERTO"
HUELLA=$(curl -sf "http://127.0.0.1:$PUERTO/api/estado" 2>/dev/null | grep -o 'sha256//[A-Za-z0-9+/=]*' || true)
printf '  El certificado es propio de este servidor: el navegador avisará la primera vez; acéptalo.\n'
[[ -n $HUELLA ]] && printf '  Su huella (para comprobarlo): %s\n' "$HUELLA"
[[ -n $CODIGO ]] && printf '  Código de primer arranque: \033[1m%s\033[0m  (se puede volver a ver con: sudo crewdeck codigo)\n' "$CODIGO"
printf '\n  Si algo falla: sudo crewdeck diagnostico\n\n'
