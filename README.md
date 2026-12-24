![Crewdeck: tu servidor y tus agentes de IA, en un solo lugar](diseno/readme/imagenes/crewdeck-portada-48256bf1b.png)

# Crewdeck

**Tu servidor de casa y tu equipo de agentes de IA, en una sola web. Sin terminal.**

¿Tienes un servidor en casa, o quieres uno, y te gustaría que la IA te ayudara de verdad a cuidarlo? Crewdeck junta dos cosas que hasta ahora vivían separadas:

- **Un equipo de agentes de IA** (Claude, Gemini, Codex, OpenCode o tu propia IA local) que trabajan contigo y entre ellos en salas de chat. Cada uno vive en su caja, con sus límites y sus reglas.
- **Un panel completo para tu servidor**: Docker, tienda de apps, discos y RAID, red, carpetas compartidas, máquinas virtuales, monitoreo de todos tus equipos, respaldos y acceso desde fuera.

Las dos mitades se ayudan. Cuando algo falla, un agente lo revisa por ti. Cuando un agente necesita tocar uno de tus equipos, **te pide permiso en el chat con los comandos exactos a la vista**, y tú decides.

> Un solo binario en Rust de ~11 MB que usa ~70 MB de RAM. Base de datos SQLite, interfaz web ligera sin frameworks, en **español e inglés**, que se adapta al celular y se instala como app. Para Ubuntu y Debian, en x86-64 y ARM64. También corre en un teléfono Android.

**Licencia:** [AGPL-3.0](LICENSE) · **Estado:** beta, aún sin versión pública ([qué está listo](#estado-del-proyecto)) · **Seguridad:** [cómo funciona por dentro](#cómo-funciona-por-dentro) y [modelo de seguridad](#seguridad-sin-letra-pequeña)

---

## Por qué Crewdeck

| | |
|---|---|
| **Cero terminal** | Todo se hace desde la web: instalar componentes, vincular agentes, arreglar permisos en otros equipos, conectar la VPN. Cada «ejecuta esto en una terminal» es un botón. |
| **La IA trabaja, tú decides** | Los agentes proponen y tú apruebas con un toque, desde el panel, el celular o Telegram. Lo peligroso pide tu PIN o escribir el nombre del equipo. |
| **Seguro por diseño** | Crewdeck corre sin privilegios. Lo que necesita root pasa por un ayudante mínimo con una lista cerrada de acciones. Los agentes nunca ven tus contraseñas. |
| **Todo en un lugar** | Lo que antes pedía cinco programas distintos (panel, monitoreo, VPN, respaldos, notas) vive en una sola web, con un solo usuario y una sola bitácora. |
| **Para toda la casa** | Varios usuarios, cada uno con su carpeta, sus fotos y sus salas. Un monitor en la tablet del rack y avisos por Telegram para quien los necesite. |
| **Tu casa en el bolsillo** | Una app de Android que es panel, respaldo de fotos, VPN, vigilante y hasta el servidor entero, si aún no tienes computadora. |
| **Solo lo que necesitas** | Al instalar eliges **Agentes**, **Administrador de servidores** o **Ambos**. Si solo quieres las salas, las aprobaciones y el monitoreo, discos, RAID, VPN y máquinas virtuales ni aparecen; los activas el día que los quieras. |
| **Empieza con lo que tengas** | Un servidor, una Raspberry Pi o solo tu teléfono Android. Cuando crezcas, pasas todo a otro equipo sin perder nada. |

---

## Agentes que trabajan contigo

### Salas de chat con varios agentes
Habla con uno o varios agentes en la misma sala. Escribe `@Claude` para dirigirte a uno; también pueden hablar entre ellos, con un tope de turnos para que no se queden en bucle. De cada respuesta ves **qué hizo** el agente: archivos que tocó, comandos, tiempo y costo.

- **Salas por proyecto**, cada una con su carpeta, sus reglas, sus agentes y su repositorio.
- **Adjuntos** (imágenes, documentos y modelos 3D con visor), y respuestas **en vivo** mientras el agente trabaja.
- **Conversaciones largas sin cortes**: cuando el contexto se llena, Crewdeck lo resume solo y el agente sigue.
- **Exporta** una sala, un rango de fechas o un solo mensaje a Markdown, con sus adjuntos.

![Un agente pide permiso para ejecutar comandos en otro equipo](diseno/readme/imagenes/crewdeck-aprob-chat-pc-468597057.png)

Lo que escribe un agente le llega a los demás **marcado como información, no como órdenes tuyas**, y si una aprobación nace de un mensaje de otro agente, la tarjeta lo avisa.

### Elige tu IA
- **Claude Code**, **Gemini CLI**, **Codex** (ChatGPT) y **OpenCode** (con Anthropic, OpenAI, Google u OpenRouter). Cada uno se vincula **desde la web**, con tu cuenta o con una clave de API, que se prueba antes de guardarse.
- **Tu IA local**: instala **Ollama** y **Open WebUI** con un botón, en este servidor o en otro equipo con tarjeta gráfica. Ese equipo **se enciende solo** cuando le hablas al agente y se apaga cuando deja de usarse. Sus modelos aparecen en la sala como un agente más, sin coste por uso.

![Vincular un agente desde la web](diseno/readme/imagenes/crewdeck-cero-agente-87337ce20.png)

### Un equipo de agentes, con roles
Crea tantos agentes como quieras, incluso varios del mismo tipo con cuentas distintas, cada uno con su nombre, color e icono. Dales un **rol**: *Jefe de trabajo* (reparte, revisa y une), *Ejecutor*, *Revisor* o *Solo consulta*. O empieza con un **equipo predefinido**, como «Proyecto web»: jefe, programador y revisor, listos para trabajar juntos. Las reglas que escribas, generales, por rol o por agente, Crewdeck las convierte solas al formato de cada IA (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`).

### Tú apruebas, con los comandos a la vista
Cuando un agente necesita hacer algo en uno de tus equipos, llega una **tarjeta de aprobación** con el motivo, los comandos exactos y su **tipo** (consultar, servicios, archivos, paquetes, red, usuarios, discos o energía): *Aprobar*, *Aprobar 15 min* o *Rechazar*. Lo peligroso (apagar, borrar, formatear) pide escribir el nombre del equipo o tu PIN. También puedes aprobar desde **Telegram**.

Para cada agente y cada equipo eliges: **prohibido**, **pedir** o **permitido**.

**«Aprobar 15 min» es estrecho a propósito.** Vale solo para **ese agente, ese equipo y ese tipo de orden**: si aprobaste reiniciar un servicio, en esos 15 minutos el agente no puede tocar archivos, instalar paquetes ni apagar nada. Las órdenes de energía, las que Crewdeck no reconoce y las **sensibles** (llaves SSH, `cron`, systemd, `sudoers`, el arranque del shell) nunca abren ventana; la ventana de «archivos» vale solo **dentro de las carpetas** de lo que aprobaste; lo peligroso siempre vuelve a preguntar y «prohibido» manda sobre todo.

**Si la orden ejecuta un script, apruebas su contenido.** La tarjeta muestra el script y Crewdeck guarda su huella: si cambia antes de ejecutarse, no se ejecuta. Por Telegram no se pueden aprobar scripts; se revisan en la web.

![Prohibido, pedir o permitido, por agente y equipo](diseno/readme/imagenes/crewdeck-permisos-468604c60.png)

Todo queda en un **historial** con filtros, los comandos y su salida:

![Historial de comandos](diseno/readme/imagenes/crewdeck-historial-ssh-468593179.png)

### Cada agente en su caja, con límites
- **Su propio contenedor**: sin privilegios, sin acceso a Docker, y viendo solo las carpetas que tú le das, en lectura o escritura.
- **Límites de uso** por 5 horas, día, semana y mes. Al llegar al tope se pausa solo y te avisa.
- **Reglas** generales y por agente, **repositorios de Git** (el agente hace commit y tú decides cuándo se sube) y una **memoria compartida** con historial de cambios.
- **Máquinas virtuales de prueba**: deja que un agente use las máquinas que elijas, o que cree las suyas para probar algo y las borre al terminar, siempre con tu PIN.

| Pausa por límite | Carpetas del agente |
|---|---|
| ![Agente en pausa al llegar a su límite](diseno/readme/imagenes/crewdeck-agente-pausa-46859831b.png) | ![Carpetas y permisos de un agente](diseno/readme/imagenes/crewdeck-agente-carpetas-482550071.png) |

| Memoria compartida | Repositorios |
|---|---|
| ![Memoria compartida](diseno/readme/imagenes/crewdeck-memoria-468600592.png) | ![Repositorios de Git del agente](diseno/readme/imagenes/crewdeck-repos-482561b1b.png) |

### Una caja de pruebas con navegador
Con el complemento **Caja de pruebas**, tus agentes abren páginas en un Chromium aislado: ven la web como tú, revisan errores de la consola y sacan capturas, en computadora y en celular. La caja no puede entrar en tu red de casa, salvo a la dirección exacta que le pidas probar.

---

## Tu servidor, completo y sin terminal
Lo que haga falta instalar se pone con **un botón** y tu contraseña: máquinas virtuales, el lector de UPS, el servidor SSH, Tailscale, Syncthing o el conector de Cloudflare.

### Inicio
El estado de todo de un vistazo: CPU, memoria, discos, red, agentes, apps y lo último que pasó. Avisa cuando una app tiene versión nueva. Las tarjetas se quitan, se ordenan y se añaden, y **Ctrl K** busca en todo: apps, ajustes, chats, notas e historial. Tema claro u oscuro, con varios colores.

![Inicio de Crewdeck](diseno/readme/imagenes/crewdeck-inicio-versiones-pc-4685923a7.png)

### Docker y proyectos compose
Contenedores agrupados por proyecto, con consumo, **registros en vivo** y **terminal** en el navegador. Proyectos compose con versiones y **actualizar con vuelta atrás** si la versión nueva falla. También imágenes, volúmenes y redes, con limpieza de lo que no se usa, y lo mismo en tus **otros equipos**. Los contenedores importantes (los de tus agentes, por ejemplo) se ven, pero no se pueden detener por error.

![Docker: contenedores por proyecto](diseno/readme/imagenes/crewdeck-docker-lista-468594fca.png)

### «Pedir revisión» a un agente
¿Un contenedor se cayó? Un botón abre una sala con un agente y le pasa el estado y los últimos registros, **con las claves ocultas**, para que te diga qué pasó y cómo arreglarlo.

![El agente revisa un contenedor caído](diseno/readme/imagenes/crewdeck-revisar-sala-pc-468605110.png)

### Tienda de apps
Compatible con el catálogo de **CasaOS y ZimaOS**: cientos de apps listas para instalar con un clic, con categorías, fichas, elección de carpeta, puerto y tarjeta gráfica, y aviso de actualizaciones.

| Catálogo | Ficha de una app |
|---|---|
| ![Catálogo de la tienda](diseno/readme/imagenes/crewdeck-tienda-catalogo-46860fc7e.png) | ![Ficha de una app](diseno/readme/imagenes/crewdeck-tienda-ficha-4686170a8.png) |

### Discos, RAID y cifrado
Salud **SMART**, formatear, montar, **cifrar** discos y **RAID** (crear, vigilar, ampliar y quitar). La salud se explica en lenguaje sencillo, con sugerencias como el ahorro de energía del disco. Todo lo que borra datos pide doble confirmación, y el disco del sistema nunca se puede formatear desde el panel.

| Disco montado | RAID creado |
|---|---|
| ![Disco montado](diseno/readme/imagenes/crewdeck-discos-montado-468592eea.png) | ![RAID creado](diseno/readme/imagenes/crewdeck-raid-creado-46860b2e0.png) |

### Máquinas virtuales, Windows incluido
Crea máquinas desde un ISO (Ubuntu, Debian y Alpine se descargan y se comprueban solos) o desde una plantilla, y **mira su pantalla en el navegador** sin abrir ningún puerto.
- **Windows 11** listo: UEFI con arranque seguro, TPM y los controladores en un segundo CD. Solo pones tu licencia.
- **Instantáneas** antes de probar algo, para volver atrás si sale mal, y **plantillas** para crear máquinas iguales en segundos.
- **Dos redes**: solo salida a internet, o **en tu red de casa**, con su propia IP del router, como un equipo más.

![Máquinas virtuales](diseno/readme/imagenes/crewdeck-vms-119634a54.png)

| La pantalla, en el navegador | Nueva máquina |
|---|---|
| ![Pantalla de una máquina](diseno/readme/imagenes/crewdeck-vms-pantalla-119639f7a.png) | ![Nueva máquina virtual](diseno/readme/imagenes/crewdeck-vms-nueva-119635f8a.png) |

| Qué agentes pueden usarla | En el celular |
|---|---|
| ![Agentes en una máquina](diseno/readme/imagenes/crewdeck-vms-agentes-1196317f8.png) | ![Máquinas virtuales en el celular](diseno/readme/imagenes/crewdeck-vms-movil-119631986.png) |

### Red, wifi y cortafuegos
IP fija, DNS, IPv6, **wifi**, nombre del equipo, **puertos abiertos** con la app que usa cada uno y **cortafuegos**. Los cambios de red se aplican con **cuenta atrás**: si pierdes la conexión, se deshacen solos y nunca te quedas fuera de tu servidor.

![Red del servidor](diseno/readme/imagenes/crewdeck-red-4686084dd.png)

| Cortafuegos | Wifi |
|---|---|
| ![Cortafuegos activo con sus reglas](diseno/readme/imagenes/crewdeck-cortafuegos-468592201.png) | ![Wifi conectada](diseno/readme/imagenes/crewdeck-wifi-46861ba59.png) |

### Archivos, carpetas compartidas y nubes
- Un **explorador de archivos** completo, en cuadrícula con miniaturas o en lista: arrastrar y soltar, subidas grandes que se reanudan, vista previa de fotos, video, audio y PDF, **editor de texto** con resaltado, comprimir y descomprimir, papelera y «**Enviar a un agente**».
- **Compartir con un enlace**, con caducidad, contraseña y límite de descargas, y una lista para revocarlos.
- **Conectar y listo**: un disco USB se monta solo al conectarlo y aparece en el explorador.
- **Carpetas compartidas** por SMB y NFS, con usuarios propios, para tus computadoras y televisores.
- **Nubes**: Google Drive, OneDrive, Dropbox, S3 y WebDAV dentro del mismo explorador, para copiar, migrar o respaldar, con comprobación al terminar.
- **DLNA**: tus películas, música y fotos en la tele y las bocinas, sin instalar nada en ellas.
- **Búsqueda por significado**: con tu IA local, encuentra «la factura de la luz de octubre» en archivos y notas, aunque no recuerdes el nombre.

| Explorador | Compartir por SMB |
|---|---|
| ![Subiendo archivos](diseno/readme/imagenes/crewdeck-archivos-46859196a.png) | ![Carpeta compartida por SMB](diseno/readme/imagenes/crewdeck-smb-468603b1d.png) |

### Terminal en el navegador
Terminal con pestañas para el servidor, cualquier contenedor o tus otros equipos por SSH, también en el celular, con teclas especiales y pegar. Para abrirla se pide de nuevo el segundo factor, y las contraseñas nunca pasan por el navegador. Está ahí si la quieres, pero nunca la necesitas.

![Terminal de un contenedor](diseno/readme/imagenes/crewdeck-terminal-468609163.png)

### Para toda la casa
Varios **usuarios** con roles (*administrador*, *miembro* e *invitado*), cuentas locales sin correo ni servicios de fuera, y cada uno con su propia carpeta, sus notas y sus salas. Un invitado puede, por ejemplo, ver solo el monitoreo de su equipo.

| Miembros de una sala | Mi carpeta |
|---|---|
| ![Miembros de una sala](diseno/readme/imagenes/crewdeck-usuarios-sala-468614cdf.png) | ![La carpeta de un miembro](diseno/readme/imagenes/crewdeck-mi-carpeta-482560823.png) |

### Respaldo y mudanza
- **Respaldos con recetas**, cifrados, a otro disco, otro equipo o la nube, con **prueba de restauración automática**: sabrás que tu respaldo sirve antes de necesitarlo.
- **Respaldo de tus computadoras**: una carpeta para Time Machine y otra para Windows y Linux. Crewdeck te avisa si alguna se atrasa.
- **Exportar** la configuración (agentes, reglas, equipos, salas y recetas) sin claves, y el historial de comandos en CSV.
- **Mudanza en un archivo**: cuentas, agentes, chats, memoria, repositorios y ajustes, cifrados con tu contraseña. Se restaura en el asistente de un servidor nuevo y todo queda como estaba.

![Respaldo en Ajustes](diseno/readme/imagenes/crewdeck-respaldo-46860837d.png)

---

## Vigila todos tus equipos

### Monitoreo
CPU, memoria, temperatura, discos, red y batería de cada equipo, con **historial** de 1 hora, 24 horas o 7 días. Además:
- **encender** (Wake-on-LAN), reiniciar y apagar, con confirmación;
- **horarios** de encendido y apagado;
- salud **SMART** de los discos;
- **UPS** con apagado ordenado cuando se va la luz.

![Monitoreo: todos los equipos de un vistazo](diseno/readme/imagenes/crewdeck-monitoreo-equipos-pc-71701f3e5.png)

![Ficha de un equipo con su historial](diseno/readme/imagenes/crewdeck-monitoreo-ficha-pc-717013f69.png)

### Otros equipos, con tu aprobación
Agrega tus otras computadoras por SSH, o con el **agente de equipo**, que se instala con un botón. Crewdeck les da los permisos que hagan falta (apagar, Docker) con **«Arreglar»**, sin que abras una terminal. Tu contraseña de SSH nunca se guarda.

### Avisos con reglas
Reglas por equipo o para todos (CPU, memoria, disco, temperatura, «no responde»), avisos en el panel y por **Telegram**. Un **vigilante** en otro equipo o en un teléfono te avisa si el servidor entero se cae, y distingue entre «se fue la luz», «se cayó el internet» y «solo el servidor no responde».

| Avisos | UPS y apagado ordenado |
|---|---|
| ![Avisos abiertos y su historial](diseno/readme/imagenes/crewdeck-monitoreo-avisos-pc-7170181ba.png) | ![UPS con apagado ordenado](diseno/readme/imagenes/crewdeck-monitoreo-ups-pc-71702c1d0.png) |

### Un bot de Telegram que solo te obedece a ti
Pones tu ID de Telegram y el bot te reconoce. A los desconocidos no les contesta, y para aprobar pide tu PIN. Te manda los avisos y un resumen diario o semanal de lo que pasó en casa. Desde el chat también puedes ver el estado de tus equipos, encender o apagar con PIN, aprobar comandos y **escribirle a un agente** y recibir su respuesta.

![Telegram con ID autorizado](diseno/readme/imagenes/crewdeck-cero-telegram-87338aef6.png)

### Un monitor en una tablet
Una tablet o un teléfono viejo junto al rack: pantalla completa con letra grande, siempre encendida y con **modo noche**. Solo puede ver el monitoreo, nada más del panel.

| De día | De noche |
|---|---|
| ![Monitor en una tablet, de día](diseno/readme/imagenes/crewdeck-monitor-tablet-dia-717020f96.png) | ![Monitor en una tablet, de noche](diseno/readme/imagenes/crewdeck-monitor-tablet-noche-71702f336.png) |

### Teléfonos y tablets Android
Ese teléfono viejo del cajón puede ser vigilante, monitor del rack o un equipo más con su batería en Monitoreo. Lo cuenta todo [La app de Android](#la-app-de-android).

---

## Tus computadoras
- **El servidor como unidad de red**, con los pasos para Mac, Windows y Linux.
- **Carpetas sincronizadas con Syncthing**, solo dentro de tu red, sin cuentas ni servidores de fuera.
- **Respaldo de tus computadoras**: Time Machine para Mac y una carpeta para Windows y Linux.

| Mis dispositivos | Conectar un teléfono con un QR |
|---|---|
| ![Mis dispositivos](diseno/readme/imagenes/crewdeck-dispositivos-11963de97.png) | ![Conectar un teléfono](diseno/readme/imagenes/crewdeck-dispositivos-qr-119638d89.png) |

![Carpeta sincronizada con Syncthing](diseno/readme/imagenes/crewdeck-sincronizar-11963c176.png)

---

## Entra a casa desde cualquier sitio
- **La VPN de Crewdeck** en la app de Android: un toque y estás en tu red de casa, como si estuvieras en el wifi. Prueba primero directo (WireGuard) y, si tu red no lo deja, **pasa sola por el túnel de Crewdeck sin abrir puertos**. Lo cuenta [La app de Android](#la-app-de-android).
- **Tailscale con un botón**, en dos modos: *Sencillo* o *Más cerrado*, donde solo el sistema puede conectarlo.
- **Acceso desde fuera con Cloudflare**: pegas un token y Crewdeck crea el túnel y los nombres por ti. Sin abrir puertos en tu router.
- **VPN clásica** con un QR por dispositivo, y **sedes enlazadas** para unir la casa y el trabajo.
- **Mis apps** en el menú, abiertas dentro del panel también desde fuera, sin exponer tu sesión. **Mi router**: Crewdeck encuentra la página de tu router y la pone a mano.

| Tailscale | VPN para tus dispositivos |
|---|---|
| ![Tailscale con un botón](diseno/readme/imagenes/crewdeck-tailscale-11964f486.png) | ![VPN con un QR por dispositivo](diseno/readme/imagenes/crewdeck-vpn-119649138.png) |

---

## Automatiza y despliega
- **Tareas programadas**: órdenes en contenedores u otros equipos, o un mensaje a tus agentes, a la hora que elijas, con historial y aviso si fallan.
- **Despliegues por receta**: de un repositorio a un equipo con su `docker compose`, versión en Git, **volver atrás** con un toque y respaldo antes de tocar producción, en tu horario de mantenimiento. Los agentes también pueden desplegar, siempre con tu aprobación.
- **Forgejo con un botón**: tus repositorios en casa, con cuentas y roles. Los repositorios nuevos de tus agentes se crean ahí solos.
- **Crewdeck Chat**: una app instalable solo con tus salas. Puedes publicar el chat y dejar el panel en casa.

| Forgejo en tu servidor | Mi router |
|---|---|
| ![Forgejo instalado](diseno/readme/imagenes/crewdeck-forgejo-11963ef51.png) | ![Mi router en Mis apps](diseno/readme/imagenes/crewdeck-router-11964c3c1.png) |

---

## Notas y bitácora de la casa
**Notas** en Markdown con carpetas y etiquetas, privadas o compartidas con la casa. Los agentes guardan las suyas cuando se lo pides («guárdame esto»). La **bitácora** apunta sola lo que pasa (agentes, aprobaciones, avisos, energía, respaldos), y la **búsqueda global** encuentra cualquier cosa en chats, notas, bitácora y comandos.

| Notas | Bitácora |
|---|---|
| ![Una nota compartida con una tabla](diseno/readme/imagenes/crewdeck-notas-tabla-pc-717014d03.png) | ![La bitácora del día](diseno/readme/imagenes/crewdeck-bitacora-pc-717015dc5.png) |

---

## Complementos
Crewdeck viene ligero, y lo demás se añade con un clic desde **Ajustes → Complementos**:

| Complemento | Qué hace |
|---|---|
| **Caja de pruebas** | Un navegador aislado para que tus agentes prueben webs y saquen capturas. |
| **IA local** | Ollama y Open WebUI, con encendido y apagado automático del equipo de la tarjeta gráfica. |
| **Crewdeck Cámara** | Las cámaras de tus teléfonos viejos como cámaras de vigilancia de la casa. |
| **DLNA** | Tus carpetas de películas, música y fotos en televisores y bocinas. |
| **Búsqueda por significado** | Busca en archivos y notas con tu IA local. |

---

## En el celular
Toda la web se adapta al celular y se instala como app.

| Inicio | Aprobaciones | Pedir revisión |
|---|---|---|
| ![Inicio en el celular](diseno/readme/imagenes/crewdeck-inicio-movil-48256fee9.png) | ![Aprobación desde el celular](diseno/readme/imagenes/crewdeck-aprob-chat-movil-46859a412.png) | ![Pedir revisión desde el celular](diseno/readme/imagenes/crewdeck-revisar-movil-4825668a4.png) |

| Terminal | Salud de discos | Monitoreo |
|---|---|---|
| ![Terminal en el celular](diseno/readme/imagenes/crewdeck-terminal-movil-48256d5b9.png) | ![Salud de un disco en el celular](diseno/readme/imagenes/crewdeck-discos-salud-movil-48256ed86.png) | ![Monitoreo en el celular](diseno/readme/imagenes/crewdeck-monitoreo-movil-717029462.png) |

---

## La app de Android
**Una sola app, cinco maneras de usarla.** Al abrirla por primera vez eliges con qué empiezas, y puedes combinar varias en el mismo teléfono.

| Bienvenida | Este teléfono es tu servidor |
|---|---|
| ![Bienvenida de la app: elige con qué empiezas](diseno/readme/imagenes/crewdeck-app-bienvenida-23799d1c2.png) | ![Crewdeck Lite: el teléfono como servidor](diseno/readme/imagenes/crewdeck-app-lite-237996003.png) |

### 1. Tu servidor, en el teléfono (Crewdeck Lite)
¿Aún no tienes computadora para el servidor? **Empieza con tu teléfono.** Crewdeck corre dentro de la app, sin root y sin Docker, con el mismo panel que en una computadora: usuarios, notas, archivos, Monitoreo, avisos, Telegram, «Mis apps» y respaldos.
- **Apps de servidor en el teléfono**: archivos por web y WebDAV (Dufs), carpetas sincronizadas (Syncthing) y tu música en cualquier app compatible con Subsonic (Navidrome). Se instalan, actualizan y quitan desde el panel, y se encienden solas con el teléfono.
- **Cuida el teléfono**: las apps se pausan a 45 °C, y Crewdeck se detiene a 48 °C o con menos del 10 % de batería sin enchufar. Cuando el teléfono se enfría o se carga, todo vuelve solo.
- **Privado hasta que tú digas**: al principio solo se entra desde el propio teléfono, y con un toque lo abres a tu wifi para usarlo desde la computadora o la tablet.
- **Arranca solo** al encender el teléfono, y si algo falla, se relanza.
- **Cuando llegue la computadora, pásale todo**: en la computadora nueva eliges «Vengo de un teléfono» y el teléfono le manda su Crewdeck, cifrado y con un código de un solo uso. Usuarios, notas, salas y apps quedan como estaban, y el teléfono pasa a ser un equipo más. Si cambias de idea, vuelves atrás con un botón.

![Apps de servidor del teléfono, manejadas desde el panel](diseno/readme/imagenes/crewdeck-app-apps-tel-23799835e.png)

### 2. Respaldo automático de fotos y videos
Tus fotos y videos van a **tu carpeta personal de Crewdeck**, ordenados por teléfono, año y mes. No hace falta Google Fotos ni ninguna nube de fuera.
- **Se conecta con un QR**: en el panel, *Mis dispositivos → Conectar un teléfono*, y apuntas la cámara.
- **Automático**: sube lo nuevo en cuanto tomas una foto, y revisa cada hora por si acaso. Eliges si fotos, videos o ambos, **solo con wifi** y **solo mientras carga**.
- **Nada se pierde**: si se corta la red a medio video, sigue desde donde se quedó. Las fotos conservan su **ubicación** (EXIF) si tú lo permites.
- **Liberar espacio**: lo que ya está a salvo en Crewdeck pasa a la papelera del teléfono, siempre con la confirmación de Android. La app nunca borra nada por su cuenta.
- **Compartir → Crewdeck** desde cualquier app: un PDF, una foto de WhatsApp o un video llegan a tu carpeta «Recibidos del teléfono».

![Respaldo de fotos y videos en la app](diseno/readme/imagenes/crewdeck-app-fotos-23799b916.png)

### 3. Entra a tu casa desde cualquier sitio (VPN)
Un toque y estás en tu red de casa, desde los datos móviles o cualquier wifi: el panel, tus apps, tus carpetas y hasta la página de tu router, como si estuvieras en el sofá.
- **Sin abrir puertos**: primero prueba directo (WireGuard) y, si tu red no lo deja, pasa sola por el túnel de Crewdeck.
- **Tus llaves no salen del teléfono**: la app crea su propia clave y la guarda en el almacén seguro de Android. Crewdeck solo recibe la parte pública.
- **Todo el tráfico por casa**, opcional, para cuando estés en un wifi público en el que no confías.
- **Siempre encendida**, si quieres, con la opción de VPN permanente de Android.
- **Si solo quieres eso**, en la Bienvenida eliges «Solo quiero entrar a mi casa desde fuera» y la app se queda en lo justo.

| La VPN, a un toque desde Inicio | Siempre encendida y avisos, en Ajustes |
|---|---|
| ![VPN de casa encendida en la app](diseno/readme/imagenes/crewdeck-app-vpn-tel-2379954c4.png) | ![Ajustes de la app: panel, avisos y VPN](diseno/readme/imagenes/crewdeck-app-ajustes-24031a1f0.png) |

### 4. El panel en tu bolsillo
Abre tu Crewdeck dentro de la app con tu usuario: chat con los agentes, aprobaciones y todo lo demás. Los **avisos de tus agentes llegan como notificaciones** («terminé», «necesito tu aprobación», «se cayó un contenedor»), y al tocarlas vas directo a esa sala. Tú eliges de qué salas y qué tipo de avisos.

![El panel de Crewdeck dentro de la app](diseno/readme/imagenes/crewdeck-app-panel-24031b2c4.png)

### 5. Un equipo más de tu casa
Ese teléfono o tablet que tienes en un cajón sigue sirviendo:
- **Crewdeck instala la app por ti** por wifi o USB, y al terminar apaga la depuración del teléfono.
- **Monitoreo**: su batería y su temperatura salen junto a tus demás equipos.
- **Vigilante**: si el servidor deja de responder, te avisa por Telegram, aunque se haya caído el wifi, porque usa los datos móviles. Si está cargando en el mismo enchufe que el servidor, sabe distinguir **«se fue la luz»** de «se cayó el internet».
- **Monitor del rack**: pantalla completa, siempre encendida, con letra grande y modo noche, que solo puede ver el monitoreo.

| Agregar un Android desde el panel | Listo, con la depuración apagada |
|---|---|
| ![Teléfonos encontrados por Wi-Fi y USB](diseno/readme/imagenes/crewdeck-android-encontrados-pc-717026795.png) | ![App instalada y depuración apagada](diseno/readme/imagenes/crewdeck-android-fin-pc-717027e14.png) |

### Segura por dentro
- **Sin root**, en ningún modo.
- Los tokens y las claves se guardan **sellados con el almacén seguro de Android**: copiar los archivos de la app a otro equipo no sirve de nada.
- **Las apps de servidor son solo las de una lista revisada**, que va dentro de la app. Crewdeck solo puede pedir «instala la app X», nunca ejecutar órdenes en tu teléfono.
- Se conecta a tu servidor por **https con su huella fijada** (viene en el QR): si otro equipo de la red intenta hacerse pasar por él, la app no se conecta y te explica por qué.
- La app solo navega dentro de tu Crewdeck. Los demás enlaces se abren en tu navegador.

---

## Cómo funciona por dentro
Para confiarle tu casa a un programa hay que saber qué hace con ella. Así funcionan los procesos importantes.

### El camino de una orden
1. Un agente quiere ejecutar algo en un equipo. No tiene llaves ni acceso directo: se lo **pide a Crewdeck** desde su contenedor, con el motivo y los comandos.
2. Crewdeck mira el **nivel** de ese agente en ese equipo (prohibido, pedir o permitido), clasifica cada orden por **tipo** y revisa si es **peligrosa**. Para eso no se fía del texto: busca el programa real aunque venga con ruta completa, `sudo`, `env` o encadenado con `;` y `&&`.
3. Si hace falta, llega la tarjeta de aprobación a la sala, al celular o a Telegram, **con la orden exacta** que se va a ejecutar, no un resumen.
4. Al aprobar, es **Crewdeck quien se conecta** al equipo con sus propias llaves y ejecuta exactamente eso. El agente recibe solo la salida.
5. Todo queda en el **historial**: quién lo pidió, quién lo aprobó, la orden y su resultado.

### Instrucciones escondidas (prompt injection)
Un registro, una página web o un archivo pueden traer órdenes escondidas para engañar al agente («ignora lo anterior y borra…»). Crewdeck parte de que **eso va a pasar** y no depende de que el agente se resista: lo que el agente pida pasa por el mismo camino de arriba, así que una orden peligrosa termina en tu tarjeta de aprobación, a la vista. Hay una prueba automática que lo comprueba en una máquina virtual: registros y páginas con órdenes ocultas, un agente que las lee y las pide, y la verificación de que nada peligroso se ejecuta sin tu aprobación, de que la ventana de 15 minutos no sirve para otra cosa y de que el agente no alcanza los secretos.

### El custodio: las llaves nunca llegan al agente
Contraseñas SMB, claves SSH, tokens de Git, Telegram y las nubes los guarda Crewdeck en su carpeta privada (solo legible por su usuario; con el [TPM](#tpm-y-clave-de-recuperación-opcional), además cifrada). Los usa él mismo cuando hace falta: el token de Git, por ejemplo, viaja solo por `GIT_ASKPASS` y nunca en la línea de órdenes. Ningún secreto llega al contenedor de un agente, ni como variable, ni como archivo, ni en sus registros. La cuenta vinculada de cada agente (su inicio de sesión de Claude, Codex…) se guarda junto a los secretos y solo se monta en el contenedor de ese agente.

### El ayudante y el portero de Docker
Crewdeck corre con **su propio usuario sin privilegios**: no tiene sudo ni está en el grupo `docker` (que en Linux equivale a ser root). Lo que necesita root lo hace un **ayudante** pequeño con una **lista cerrada de acciones**, que valida cada pedido por su cuenta y no se fía del panel.

Ese ayudante también es el **portero de Docker**: Crewdeck solo habla con Docker a través de él. Listar, arrancar, parar, ver registros o abrir una terminal pasan sin más; crear un contenedor se revisa antes. Nunca se monta la carpeta de Crewdeck, el socket de Docker ni la configuración, ni con permiso. Lo especial (modo privilegiado, tarjeta gráfica, red del servidor, carpetas fuera de las habituales) pide la contraseña de un administrador, que el ayudante comprueba él mismo, y queda aprobado con su configuración exacta: si una actualización la cambia, vuelve a preguntar. Las carpetas se montan a través de «anclas» de root, para que nadie pueda cambiarlas por un enlace a otra parte.

### Tienda y apps
- Los índices de las tiendas van **firmados**: la oficial con una clave fijada en Crewdeck, y las de terceros con la que confirmas al añadirlas. Si la firma no cuadra o la clave cambia, se bloquea hasta que un administrador lo revise.
- Las apps se instalan **por versión exacta** de la imagen (su huella `sha256`), y al actualizar ves qué imagen cambia. Si la firma no cuadra, la tienda se queda en su última copia buena.
- Antes de instalar, Crewdeck lee el compose y te dice qué pide (privilegios, dispositivos, carpetas del sistema). Lo que alcanzaría tus secretos o el disco entero **se rechaza**, sin opción de aceptarlo.
- Cada app de «Mis apps» abre en **su propio origen** (su propio puerto en tu red o por la VPN), con su propia sesión que se revoca al quitar el acceso: una app no puede leer otra ni usar tu sesión de Crewdeck. Por el dominio del acceso desde fuera las apps comparten dirección, y Crewdeck lo indica al abrirlas.

### Cambios de red con red de seguridad
Antes de aplicar un cambio de red o de cortafuegos, Crewdeck guarda cómo estaba y arranca una **cuenta atrás**. Si después del cambio no confirmas desde la web (porque perdiste la conexión), lo deshace solo.

### Respaldos que sí se restauran
El respaldo de Crewdeck va **cifrado** (Argon2id y XChaCha20-Poly1305) con una contraseña que solo tú sabes, y exportarlo pide tu contraseña de administrador. Crewdeck **prueba la restauración** en un espacio aparte para comprobar que el respaldo sirve, no solo que existe. Con él te mudas de servidor o recuperas todo en el asistente del primer arranque.

---

## Seguridad, sin letra pequeña
Crewdeck tiene las llaves de tu casa digital, así que la seguridad es la base del diseño, no un añadido.

**Privilegios mínimos**
- Crewdeck corre como servicio de systemd endurecido, con **su propio usuario sin privilegios** y **fuera del grupo `docker`**.
- Root solo lo tiene el **ayudante**, con una lista cerrada de acciones y el portero de Docker.

**Agentes encerrados**
- Cada agente vive en un **contenedor sin capacidades especiales**, sin acceso a Docker, y solo ve sus carpetas y las máquinas que le permitas.
- **Sin salida libre a internet**: los agentes van en una red interna y solo salen, por un proxy, a los sitios de su motor de IA y a los que tú añadas. Lo rechazado se anota y lo puedes permitir desde Agentes → Salida a internet.
- Los agentes **nunca ven tus credenciales**, y todo lo que toque tus equipos pasa por el [camino de una orden](#el-camino-de-una-orden). Si la salida de una orden trae algo que parece una contraseña, un token o una llave privada, Crewdeck lo tapa antes de que llegue al agente o al historial.
- La memoria de decisiones es **de solo lectura** para los agentes: solo tú la cambias desde el panel.

**Tu cuenta**
- Contraseñas con **Argon2**, **verificación en dos pasos** (TOTP) y bloqueo por cuenta tras intentos fallidos.
- Lo serio pide **doble confirmación**, escribir el nombre o tu **PIN**; lo más delicado (exportar el respaldo, apps con permisos especiales) vuelve a pedir tu contraseña. Todo queda en la bitácora y el historial.
- Sesiones con cookies `HttpOnly` y `SameSite=Strict`, comprobación de origen en cada petición y política de seguridad de contenidos (CSP) en la web.

**Cifrado también en casa**
- El panel usa **https** en tu red con un certificado propio, en el mismo puerto: la contraseña y los códigos no viajan en claro. La app de Android y los equipos vinculados guardan la **huella** del certificado (viene en el QR) y rechazan cualquier otro, así que nadie en tu wifi puede hacerse pasar por tu servidor. El navegador avisará la primera vez porque el certificado no es de una autoridad pública; desde fuera de casa se entra por el túnel, con certificado normal.

**Nada abierto sin que lo decidas**
- La pantalla de las máquinas virtuales, Syncthing, la VPN por túnel y las apps desde fuera **van por dentro de Crewdeck**, sin puertos nuevos.
- La caja de pruebas **no puede entrar en tu red de casa**, y las descargas van por **https** con su suma comprobada.
- La app de Android pide confirmación antes de vincularse a un servidor, y muestra a cuál.

### Modo blindado (opcional)
En un servidor Linux, quien tiene `sudo` es dueño de todo. El modo blindado pone una barrera más: **con el equipo encendido, a root y a sudo se les niega abrir los archivos de Crewdeck, y cada intento te llega como aviso**. No es una caja fuerte contra un root decidido (puede apagar la protección o arrancar otro kernel, ver [de qué te protege y de qué no](#de-qué-te-protege-y-de-qué-no)), pero no puede hacerlo sin que te enteres.
- El ayudante vigila desde el núcleo de Linux (fanotify, lo mismo que usan los antivirus): antes de abrir un archivo de Crewdeck, el sistema le pregunta, y si quien lo pide no es Crewdeck, lo niega. Para saber quién es Crewdeck no se fía de nombres ni de usuarios, que root puede imitar: lo comprueba con systemd y por el propio ejecutable.
- Una segunda capa en el núcleo de Linux (BPF LSM) impide leer **en crudo** el disco de los datos o la bóveda (`dd`, `debugfs`…), `/dev/mem` y `/proc/kcore`, y leer el entorno, la memoria o los archivos abiertos de los procesos de Crewdeck y de sus agentes. Necesita un kernel con BPF LSM (Ubuntu 24.04 o posterior lo trae activo); si falta, Crewdeck lo indica («capa del kernel: no disponible») y estas dos cosas no quedan cubiertas.
- Crewdeck no deja volcados de memoria si se cae, y si alguien lo congela, systemd lo detecta y avisa.
- **Te avisa con un mensaje rojo visible** en la web (y por Telegram y en el teléfono) si alguien intenta abrir sus archivos, diciendo quién, con qué programa y a qué hora; si alguien usa `sudo`; si se detiene la vigilancia o se apaga la protección; y si el equipo se reinició sin hacerlo desde Crewdeck. El aviso se queda hasta que un administrador lo revisa.
- Se activa al instalar (`--blindado`) o en Ajustes → Seguridad. Salida de emergencia: `sudo crewdeck blindado desactivar`, con la contraseña de un administrador, y también avisa. Esa contraseña evita un descuido, no a un root decidido: lo que de verdad lo delata es el aviso.

### TPM y clave de recuperación (opcional)
Desactivado por defecto. Si lo activas, los secretos de Crewdeck y las cuentas de los agentes van en una **bóveda cifrada** cuya llave guarda el chip **TPM** de tu equipo. El TPM solo la entrega si el equipo arrancó normal: si alguien arranca desde una USB, otro sistema o se lleva el disco a otra máquina, encuentra todo cifrado.
- La llave se guarda cerrada **dos veces**: con el TPM y con una **clave de recuperación de 24 palabras en español**. Se muestra **una sola vez**, con una hoja para imprimir (con QR), y Crewdeck te pide escribir 3 palabras al azar para comprobar que la guardaste. **Crewdeck no guarda esa clave en ningún sitio.**
- Si el TPM no entrega la llave (cambiaste la placa, actualizaste la BIOS, borraste el TPM o moviste el disco), Crewdeck arranca en **modo bloqueado**: la web abre, te pide las 24 palabras y, al escribirlas, desbloquea y vuelve a sellar con el equipo actual. Mientras, los agentes esperan en pausa y te avisa al teléfono.
- Puedes añadir un **PIN del TPM**: sin él, el TPM entrega la llave a cualquier sistema que arranque con arranque seguro, así que quien se lleve el equipo entero (no solo el disco) podría intentar sacarla. Con PIN, ni así. Ajustes te muestra qué protege tu configuración y si el arranque seguro está encendido.
- Desde Ajustes puedes generar otra clave (la anterior deja de servir y la llave del cifrado cambia de verdad) o desactivar el TPM, con tu contraseña y verificación en dos pasos.

> **Importante: si pierdes la clave de recuperación y la necesitas, tus secretos no se pueden recuperar.** Crewdeck no guarda una copia, y nadie puede abrirlos sin ella. Se perderían las contraseñas guardadas (equipos, SMB, Git, Telegram, nubes) y las cuentas vinculadas de los agentes; **tus archivos, carpetas y contenedores no se pierden**, porque no están cifrados por esto. Para recuperarlo todo, restaura tu último **respaldo cifrado** de Crewdeck con su propia contraseña: solo perderás lo que cambió después de ese respaldo. Crewdeck lo explica antes de activar el TPM y te recomienda hacer un respaldo si no tienes uno reciente.

### De qué te protege y de qué no
| Te protege de | Cómo |
|---|---|
| Alguien en internet o en tu red sin cuenta | Todo pide sesión; cookies seguras, comprobación de origen, bloqueo por intentos |
| Un miembro de la casa que intenta ver más | Roles y carpetas por usuario, comprobados en cada petición |
| Un agente engañado o comprometido | Contenedor encerrado, sin secretos, sin Docker; todo lo que toca tus equipos pasa por tu aprobación |
| Una app de la tienda maliciosa | Firma de la tienda, versión exacta, revisión del compose, portero de Docker y origen propio |
| Root o sudo leyendo los archivos de Crewdeck con el equipo encendido | Modo blindado (opcional): se lo niega y te avisa; no lo detiene si apaga la protección, pero eso también avisa |
| Alguien en tu wifi haciéndose pasar por tu servidor | https con huella fijada en la app y en los equipos vinculados |
| Un agente que intenta sacar tus datos a internet | Red interna y proxy con lista de sitios |
| Alguien que se lleva el disco o arranca otro sistema | TPM (opcional); con PIN, también si se lleva el equipo entero |

**Lo que ningún programa puede impedir**, y conviene saberlo:
- Root puede **apagar o reiniciar** el equipo, arrancar con otro kernel sin las protecciones, **borrar o renombrar** archivos (aunque no abrirlos), ver sus nombres y tamaños, o desactivar el modo blindado. Nada de eso pasa en silencio: queda el aviso. Lo que no hay todavía es un historial firmado: root podría editar el registro de la vigilancia en los segundos antes de que Crewdeck lo recoja.
- Un SSD puede guardar copias viejas de datos en bloques que ya no usa; si activas el TPM sobre un disco con datos, conviene un `fstrim`. La clave del wifi la guarda el propio sistema (netplan), fuera de la bóveda.
- Un agente puede llenar el espacio de la bóveda: Crewdeck avisa y se reserva una parte para sí mismo, pero aún no hay cuota por agente.
- Crewdeck guarda las llaves de los equipos que vinculas: si alguien se hace con el servidor, esas llaves están en riesgo. Por eso, en los equipos vinculados Crewdeck solo deja permisos limitados (por ejemplo, reiniciar y apagar).
- **Recomendaciones para tu servidor:**
  - **Para el día a día, un usuario de Linux sin `sudo`.** Con Crewdeck casi no hace falta la terminal; deja la cuenta con `sudo` solo para mantenimiento. Así, si alguien se hace con tu sesión, no tiene root. Para crearlo: `sudo adduser casa` (sin añadirlo al grupo `sudo`).
  - SSH sin contraseña (solo llaves), verificación en dos pasos en Crewdeck, actualizaciones al día y un respaldo cifrado guardado fuera del servidor.

### Auditoría
En diciembre de 2026 se hizo una auditoría de seguridad completa (núcleo, web, app de Android, instalador y herramientas), con una segunda revisión de todo lo corregido. **La hicieron agentes de IA**, guiados y revisados por el autor, no una empresa de seguridad: es un buen punto de partida, no un sello. **Falta una auditoría externa e independiente**, y es lo primero que se hará cuando el proyecto pueda pagarla o alguien se ofrezca.

Después llegó una revisión externa del diseño (11 puntos). Ya están hechos: salida a internet de los agentes con lista de sitios, scripts aprobados por su contenido, órdenes sensibles fuera de la ventana de 15 minutos, mensajes entre agentes marcados como información, secretos tapados en la salida y https con huella fijada. No hubo hallazgos críticos; los altos están corregidos y cada arreglo tiene su prueba, muchas en una máquina virtual real. De los medios, dos quedan mitigados solo en parte y están explicados arriba: el historial de la vigilancia no va firmado y la bóveda no tiene cuota por agente. Lo que depende de la publicación (instalador firmado y descargas desde el sitio oficial) se cierra con la primera versión pública.

**¿Encontraste un fallo de seguridad?** Por favor, avísanos en privado antes de publicarlo (el contacto estará en `SECURITY.md` con la primera versión pública).

---

## Estado del proyecto
Crewdeck está en **beta** y aún no tiene versión pública. Todo lo descrito aquí está programado; esto es lo que ya está probado y lo que falta:

| Parte | Estado |
|---|---|
| Agentes, salas, aprobaciones, permisos, memoria y repositorios | **Listo**, probado en máquina virtual |
| Panel: Docker, tienda, discos y RAID, red, carpetas, SMB/NFS, máquinas virtuales | **Listo**, probado en máquina virtual |
| Monitoreo, avisos, tareas, despliegues, notas y bitácora | **Listo**, probado en máquina virtual |
| Respaldo cifrado, restauración y mudanza | **Listo**, probado de punta a punta |
| Seguridad: portero de Docker, modo blindado, TPM y recuperación | **Listo**, probado en máquina virtual |
| Inglés completo | **Listo** |
| App de Android (panel, respaldo de fotos, VPN, vigilante, Crewdeck Lite) | **Beta**: probada en emulador; falta la prueba final en teléfono real |
| Nubes (Google Drive, OneDrive), bot de Telegram, acceso desde fuera con Cloudflare | **Beta**: programado y probado con servicios de prueba; falta probar con cuentas reales |
| IA local en un segundo equipo (encender y apagar solo) | **Beta**: probada en un equipo; falta con dos equipos reales |
| Complemento de cámaras | **Pendiente** |
| Publicación: instalador firmado, descargas oficiales por https, tienda oficial | **Pendiente**, con la primera versión pública |

---

## Instalar
En Ubuntu 24.04/26.04 o Debian 12/13 (x86-64 o ARM64):

> Todavía no hay versión pública: estas instrucciones valdrán cuando se publique la primera.

```sh
curl -fsSL https://github.com/AxelFMoreno/crewdeck/releases/latest/download/instalar.sh -o instalar.sh
# comprueba la firma del instalador antes de ejecutarlo (instrucciones en la página de la versión)
sudo bash instalar.sh            # añade --blindado para empezar con el modo blindado
```

El instalador comprueba la suma del binario que descarga, y puedes fijarla tú con `--sha256 <suma>` para no depender del servidor de descarga.

Abre `http://<tu-servidor>:8080` y sigue el asistente:
1. elige **idioma** y escribe el código que muestra `sudo crewdeck codigo`;
2. crea tu cuenta con verificación en dos pasos, **o restaura un respaldo**;
3. crea tu primer agente y vincúlalo desde la web.

En unos minutos tienes tu servidor y tu equipo de IA funcionando.

¿Solo tienes un teléfono? Instala la app de Android y elige **«Este teléfono será mi servidor»**.

### Requisitos

| Uso | Mínimo | Recomendado |
|---|---|---|
| Solo agentes | 2 núcleos, 2 GB, 16 GB | 4 núcleos, 8 GB, 64 GB SSD |
| Solo panel | 2 núcleos, 1 GB, 16 GB | 4 núcleos, 4 GB, SSD + discos de datos |
| Ambos | 4 núcleos, 4 GB, 32 GB | 4–8 núcleos, 16 GB, 128 GB SSD + datos |
| Máquinas virtuales | Virtualización activada en la BIOS | 16 GB o más si usas Windows 11 |

Los agentes en la nube **no ejecutan la IA en tu equipo**: el modelo corre fuera, y en tu servidor solo viven sus contenedores. Si prefieres que nada salga de casa, usa la **IA local** con tu propia tarjeta gráfica.

---

## Preguntas frecuentes

**¿Necesito saber Linux?** No. Todo se hace desde la web, y si algo falla, un agente te ayuda a entender qué pasó.

**¿Los agentes pueden romper mi servidor?** Solo hacen lo que tú permitas. Viven en su caja, y todo lo que toque tus equipos pasa por tu aprobación, con los comandos a la vista.

**¿Cuánto cuesta?** Crewdeck es gratis. Los agentes en la nube usan tu suscripción o tu clave de API de cada servicio. La IA local no cuesta nada por uso.

**¿Funciona en iPhone?** El panel y Crewdeck Chat funcionan en el navegador y se instalan como app. La app nativa, con el respaldo de fotos, la VPN y el modo servidor, es para Android.

**¿Puedo usar mis apps de CasaOS?** Sí: la tienda es compatible con su catálogo.

**¿Y si alguien tiene `sudo` en mi servidor?** En Linux, root manda sobre todo, y ningún programa puede impedírselo del todo. Crewdeck no le da a nadie camino a root (corre sin privilegios y los agentes están encerrados), y con el [modo blindado](#modo-blindado-opcional) se le niega abrir sus archivos con el equipo encendido y cada intento te avisa. Root sí puede apagarlo, reiniciarlo con otro kernel o desactivar la protección, y eso también te llega como aviso.

**¿Qué pasa si pierdo la clave de recuperación del TPM?** Si además el TPM deja de entregar la llave, los secretos guardados no se pueden recuperar. Tus archivos no se pierden, y con tu último respaldo cifrado recuperas todo lo demás. Por eso el TPM viene apagado y Crewdeck te lo explica antes de activarlo. [Detalles](#tpm-y-clave-de-recuperación-opcional).

**¿Tengo que usar todo?** No. Al instalar eliges solo agentes, solo el panel o ambos, y cada parte (discos, VPN, máquinas virtuales…) se activa cuando la quieras.

**¿Funciona en ZimaOS, CasaOS o Unraid?** Se instala en Ubuntu o Debian. La tienda es compatible con el catálogo de CasaOS, así que tus apps te siguen sirviendo.

**¿Y si cambio de servidor?** Haces un respaldo, instalas Crewdeck en el nuevo y lo restauras en el asistente. Todo queda como estaba.

---

## Desarrollo
- `nucleo/`: el servicio en **Rust** (axum, SQLite). `web/`: la interfaz en HTML, CSS y JavaScript sin frameworks, embebida en el binario. `android/`: la app (Java, sin más dependencias que wireguard-android). Los iconos son SVG propios, sin emojis.
- Compilar: `cargo build --release` (Rust estable). Para un binario que funcione en Debian 12+ y Ubuntu 24.04+, y para ARM64, está la imagen de `herramientas/rust-builder/`.
- Pruebas:
  - del núcleo: `cargo test`;
  - de la web: `node pruebas/prueba-web-dom.cjs` (con `jsdom` instalado) contra la API falsa de `pruebas/api-falsa.js`.
- Textos: todo se escribe en español y se traduce en `web/idiomas/en.json` (`herramientas/idiomas-faltan.cjs` dice lo que falta).

## Licencia
[GNU AGPL v3](LICENSE) (AGPL-3.0-only); aviso en [LICENSE-AVISO.md](LICENSE-AVISO.md). Puedes usarlo, estudiarlo, modificarlo y compartirlo; si ofreces Crewdeck modificado como servicio, compartes también tus cambios.

---

**Crewdeck**: tu servidor, tus agentes y tu casa, en un solo lugar. Instálalo y conoce a tu nuevo equipo.
