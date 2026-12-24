#!/usr/bin/env bash
# Wifi simulado en una VM de pruebas (no tiene tarjeta wifi): dos radios virtuales (mac80211_hwsim).
#   wlan0 = el wifi «del equipo» (lo maneja Crewdeck)
#   wlan1 = un punto de acceso «CasaPrueba» (WPA2, clave «clave-wifi-prueba», DHCP 10.77.0.50-99), en su propio
#           espacio de red «ap» para que las respuestas salgan «por el aire» como con un router de verdad.
# Uso (dentro de la VM):  bash wifi-simulado.sh poner | quitar
# No sobrevive a un reinicio de la VM.
set -euo pipefail
case "${1:-}" in
poner)
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq iw wpasupplicant hostapd dnsmasq-base >/dev/null
  sudo systemctl disable --now hostapd 2>/dev/null || true
  lsmod | grep -q mac80211_hwsim || sudo modprobe mac80211_hwsim radios=2
  sleep 1
  printf 'interface=wlan1\ndriver=nl80211\nssid=CasaPrueba\nhw_mode=g\nchannel=6\nwpa=2\nwpa_key_mgmt=WPA-PSK\nrsn_pairwise=CCMP\nwpa_passphrase=clave-wifi-prueba\n' | sudo tee /etc/hostapd/prueba.conf >/dev/null
  if [[ -e /sys/class/net/wlan1 ]]; then
    PHY=$(basename "$(readlink -f /sys/class/net/wlan1/phy80211)")
    sudo ip netns add ap 2>/dev/null || true
    sudo iw phy "$PHY" set netns name ap
  fi
  sudo ip netns exec ap ip link set lo up
  sudo ip netns exec ap ip addr replace 10.77.0.1/24 dev wlan1
  sudo ip netns exec ap hostapd -B -P /run/hostapd-prueba.pid /etc/hostapd/prueba.conf >/dev/null
  sudo ip netns exec ap dnsmasq --interface=wlan1 --bind-interfaces --port=0 --dhcp-range=10.77.0.50,10.77.0.99,1h --dhcp-option=3,10.77.0.1 --pid-file=/run/dnsmasq-prueba.pid
  echo "Listo: busca «CasaPrueba» desde wlan0 (clave: clave-wifi-prueba)."
  ;;
quitar)
  for f in /run/hostapd-prueba.pid /run/dnsmasq-prueba.pid; do [[ -f $f ]] && sudo kill "$(sudo cat $f)" 2>/dev/null || true; sudo rm -f "$f"; done
  sudo ip netns del ap 2>/dev/null || true
  sleep 1
  sudo rmmod mac80211_hwsim 2>/dev/null || true
  echo "Wifi simulado quitado."
  ;;
*) echo "Uso: $0 poner | quitar"; exit 1 ;;
esac
