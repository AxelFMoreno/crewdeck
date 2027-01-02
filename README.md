![Crewdeck: your server and your AI agents, in one place](diseno/readme/imagenes/crewdeck-portada-48256bf1b.png)

# Crewdeck (Beta)

**English** · [Español](#español)

**Your home server and your team of AI agents, in one web app. No terminal.**

Do you have a server at home, or want one, and wish AI could really help you look after it? Crewdeck brings together two things that used to live apart:

- **A team of AI agents** (Claude, Gemini, Codex, OpenCode or your own local AI) that work with you and with each other in chat rooms. Each one lives in its own box, with its own limits and rules.
- **A complete panel for your server**: Docker, an app store, disks and RAID, network, shared folders, virtual machines, monitoring of all your devices, backups and remote access.

The two halves help each other. When something breaks, an agent looks into it for you. When an agent needs to touch one of your machines, **it asks for permission in the chat, with the exact commands in plain sight**, and you decide.

> A single ~11 MB Rust binary that uses ~70 MB of RAM. SQLite database, a lightweight web interface with no frameworks, in **English and Spanish**, that adapts to your phone and installs as an app. For Ubuntu and Debian, on x86-64 and ARM64. It also runs on an Android phone.

> **Beta.** Crewdeck 1.0 is complete and in daily use, but it is still young: keep a backup and report anything odd.

**License:** [AGPL-3.0](LICENSE) · **Security:** [how it works inside](#how-it-works-inside) and [security model](#security-no-fine-print)

---

## Why Crewdeck

| | |
|---|---|
| **Zero terminal** | Everything is done from the web: installing components, linking agents, fixing permissions on other machines, connecting the VPN. Every "run this in a terminal" is a button. |
| **AI works, you decide** | Agents propose and you approve with one tap, from the panel, your phone or Telegram. Anything dangerous asks for your PIN or for the machine's name. |
| **Secure by design** | Crewdeck runs without privileges. Whatever needs root goes through a minimal helper with a closed list of actions. Agents never see your passwords. |
| **All in one place** | What used to take five different programs (panel, monitoring, VPN, backups, notes) lives in one web app, with one user and one log. |
| **For the whole household** | Several users, each with their own folder, photos and rooms. A monitor on the rack tablet and Telegram alerts for whoever needs them. |
| **Your home in your pocket** | An Android app that is a panel, photo backup, VPN, watchdog and even the whole server, if you don't have a computer yet. |
| **Only what you need** | When installing you choose **Agents**, **Server admin** or **Both**. If you only want rooms, approvals and monitoring, disks, RAID, VPN and virtual machines don't even show up; you turn them on the day you want them. |
| **Start with what you have** | A server, a Raspberry Pi or just your Android phone. When you grow, you move everything to another machine without losing anything. |

---

## Agents that work with you

### Chat rooms with several agents
Talk to one or several agents in the same room. Type `@Claude` to address one; they can also talk to each other, with a turn limit so they don't loop. For every reply you see **what the agent did**: files it touched, commands, time and cost.

- **Rooms per project**, each with its folder, rules, agents and repository.
- **Attachments** (images, documents and 3D models with a viewer), and **live** replies while the agent works.
- **Everything opens inside the room**: photos in a gallery with zoom, **GLB and STL models in 3D** right in the message, and a **document viewer** for PDF, Markdown, CSV (as a table), JSON, XML, code and HTML (shown isolated, nothing runs). No new tabs, no other apps.
- **The agent's to-do list, live**: while an agent works you see its plan with a progress bar and what it is doing right now (Claude, Gemini and Codex).
- **Long conversations without cuts, with steady usage**: when the conversation reaches its **context size**, it summarizes itself and the agent carries on. 150,000 tokens by default (100,000 or 200,000 to choose), so every step doesn't reread the whole history and token usage stays steady.
- **Context size per agent or per room**: each agent has its own, and a room can set one for all its agents or a different one for each. The usage panel shows how full the conversation is. Codex works the same way, and for your local AI it is the model's memory (8k, 16k or 32k).
- **Export** a room, a date range or a single message to Markdown, with its attachments.

![An agent asks for permission to run commands on another machine](diseno/readme/imagenes/crewdeck-aprob-chat-pc-468597057.png)

What one agent writes reaches the others **marked as information, not as your orders**, and if an approval comes from another agent's message, the card says so.

### Choose your AI
- **Claude Code**, **Gemini CLI**, **Codex** (ChatGPT), **Antigravity**, **Muse Code** (Meta) and **OpenCode** (with Anthropic, OpenAI, Google, OpenRouter, DeepSeek or Meta Muse). Each one is linked **from the web**, with your account or with an API key, which is tested before it is saved.
  Note: since June 2026 Google only supports **Gemini CLI** for business Gemini Code Assist and paid API keys; with a personal Google account, the free tier or Google AI Pro / Ultra, use **Antigravity**.
- **Claude Code with other models**: **DeepSeek Claude Code** (your DeepSeek key, through DeepSeek's Anthropic-compatible API) and **Local AI Claude Code** (a model from your own Ollama 0.14+, no key and no per-use cost; Crewdeck gives it the 64k context Claude Code needs).
- **Your local AI**: install **Ollama** and **Open WebUI** with one button, on this server or on another machine with a graphics card. That machine **turns on by itself** when you talk to the agent and switches off when it's no longer in use. Its models show up in the room as one more agent, with no per-use cost.

![Linking an agent from the web](diseno/readme/imagenes/crewdeck-cero-agente-87337ce20.png)

### A team of agents, with roles
Create as many agents as you like, even several of the same kind with different accounts, each with its own name, color and icon. Give them a **role**: *Lead* (assigns, reviews and merges), *Executor*, *Reviewer* or *Read only*. Or start with a **ready-made team**, such as "Web project": lead, programmer and reviewer, ready to work together. The rules you write, general, per role or per agent, are converted by Crewdeck into each AI's format (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`).

### You approve, with the commands in plain sight
When an agent needs to do something on one of your machines, an **approval card** arrives with the reason, the exact commands and their **type** (query, services, files, packages, network, users, disks or power): *Approve*, *Approve 15 min* or *Reject*. Anything dangerous (shutting down, deleting, formatting) asks you to type the machine's name or your PIN. You can also approve from **Telegram**.

For each agent and each machine you choose: **forbidden**, **ask** or **allowed**.

**"Approve 15 min" is narrow on purpose.** It only covers **that agent, that machine and that type of command**: if you approved restarting a service, during those 15 minutes the agent can't touch files, install packages or shut anything down. Power commands, commands Crewdeck doesn't recognize and **sensitive** ones (SSH keys, `cron`, systemd, `sudoers`, shell startup files) never open a window; the "files" window only covers **the folders** of what you approved; anything dangerous always asks again, and "forbidden" overrides everything.

**Long commands, step by step.** A command chained with `&&`, `||`, `;` or `|` is shown split into its steps, each operator explained ("only if the previous step worked", "receives the previous step's output"…), together with the list of programs it runs, on the web and on Telegram.

**If the command runs a script, you approve its contents.** The card shows the script and Crewdeck keeps its fingerprint: if it changes before running, it doesn't run. Scripts can't be approved from Telegram; they are reviewed on the web.

![Forbidden, ask or allowed, per agent and machine](diseno/readme/imagenes/crewdeck-permisos-468604c60.png)

Everything goes into a **history** with filters, the commands and their output:

![Command history](diseno/readme/imagenes/crewdeck-historial-ssh-468593179.png)

### Each agent in its box, with limits
- **Its own container**: no privileges, no Docker access, and seeing only the folders you give it, read-only or read-write.
- **Usage limits** per 5 hours, day, week and month. When it hits the cap it pauses on its own and tells you.
- **Rules**, general and per agent, **Git repositories** (the agent commits and you decide when it's pushed) and a **shared memory** with a change history.
- **Repositories wherever you want them**: only on this server, in your own Forgejo (created as private and connected automatically) or on any Git server such as GitHub, with a token that only Crewdeck sees. The Repositories page also lists **everything in your Forgejo**, with a search box and a "Work here" button that brings a repository into Crewdeck for your agents.
- **Test virtual machines**: let an agent use the machines you choose, or create its own to try something and delete them when it's done, always with your PIN.

| Paused at its limit | The agent's folders |
|---|---|
| ![Agent paused at its limit](diseno/readme/imagenes/crewdeck-agente-pausa-46859831b.png) | ![An agent's folders and permissions](diseno/readme/imagenes/crewdeck-agente-carpetas-482550071.png) |

| Shared memory | Repositories |
|---|---|
| ![Shared memory](diseno/readme/imagenes/crewdeck-memoria-468600592.png) | ![The agent's Git repositories](diseno/readme/imagenes/crewdeck-repos-482561b1b.png) |

### A test box with a browser
With the **Test box** add-on, your agents open pages in an isolated Chromium: they see the web as you do, check console errors and take screenshots, on desktop and mobile. The box can't reach your home network, except for the exact address you ask it to test.

### 3D models, web search and multimedia
Three more add-ons give your agents tools without opening anything up:
- **3D modeling**: the agent writes the model as code, with [3dbuildllm](https://github.com/o-bin/3dbuildllm) for organic shapes, [Sculta](https://github.com/wrong-nebula/sculta) for parts in millimeters, or the CAD tools [OpenSCAD](https://openscad.org), [CadQuery](https://github.com/CadQuery/cadquery) and [build123d](https://github.com/gumyr/build123d) (these two also give a **STEP** file), and gets back a report, a two-view picture and the GLB, STL and 3MF meshes. A **print check** says the size, whether the mesh is closed, the volume and approximate grams, whether it fits a 180 mm bed and whether any wall is too thin. It fixes things until nothing fails, and can post the result in the room.
- **Search engine**: its own [SearXNG](https://github.com/searxng/searxng), so agents search the web and get titles, addresses and summaries without being allowed out to every site.
- **Multimedia**: remove backgrounds, convert and trim video and audio, and get text or images out of PDFs.

Each job runs in a throwaway container **with no network**. Their code doesn't ship with Crewdeck: the images are built on your server from each project's source, at a pinned version.

![Add-ons: the search engine installed and a test search](diseno/readme/imagenes/crewdeck-complementos-buscador-071f10a4a.png)

| A part made with Sculta (keychain, in mm) | An object made with 3dbuildllm |
|---|---|
| ![Keychain modeled with Sculta](diseno/readme/imagenes/crewdeck-modelado-sculta-cdec39c86.png) | ![Sword modeled with 3dbuildllm](diseno/readme/imagenes/crewdeck-modelado-b3d-3f40e55ce.png) |

---

## Your server, complete and without a terminal
Anything that needs installing is added with **one button** and your password: virtual machines, the UPS reader, the SSH server, Tailscale, Syncthing or the Cloudflare connector.

### Home
The state of everything at a glance: CPU, memory, disks, network, agents, apps and the latest events. It tells you when an app has a new version. Cards can be removed, reordered and added, and **Ctrl K** searches everything: apps, settings, chats, notes and history. Light or dark theme, in several colors.

![Crewdeck home](diseno/readme/imagenes/crewdeck-inicio-versiones-pc-4685923a7.png)

### Docker and compose projects
Containers grouped by project, with resource use, **live logs** and a **terminal** in the browser. Compose projects with versions and **update with rollback** if the new version fails. Also images, volumes and networks, with cleanup of what's unused, and the same on your **other machines**. Important containers (your agents', for example) are visible but can't be stopped by mistake. Containers on the host network show the ports they really listen on, with a link to open them.

### Supervised Docker, for apps that run Docker
Some apps start containers of their own: a build server, a CI runner, an emulator manager. Instead of handing them the real Docker socket (which amounts to root on the machine), turn on **Supervised Docker** in the compose project, with your password and the gatekeeper code:
- The project's containers that mount `/var/run/docker.sock` get **their own Docker** instead. It only sees and manages **that project's** containers, volumes and networks; everything else on the server doesn't exist for it.
- It follows the gatekeeper's rules: folders only within the ones the project already mounts (read-only stays read-only), no images used by other apps can be replaced, no links to other containers, and Crewdeck's names are off limits.
- Anything special it asks for (privileged mode, host network, a device) waits in the project page until you approve it with your password and the gatekeeper code.
- "What it did recently" lists every action, including the ones it was refused, and why.

![Docker: containers by project](diseno/readme/imagenes/crewdeck-docker-lista-468594fca.png)

### "Ask for a review" from an agent
A container went down? One button opens a room with an agent and hands it the state and the latest logs, **with secrets hidden**, so it can tell you what happened and how to fix it.

![The agent reviews a crashed container](diseno/readme/imagenes/crewdeck-revisar-sala-pc-468605110.png)

### Agents that use your apps and your Docker
- **Give agents access**: in each container you choose which agents can use the app, port by port, with a note on what it's for. Only those agents get in, through Crewdeck's exit with their own key. The rest still can't see it.
- **crewdeck-docker**: in the agent's card you decide whether it sees nothing, can **see** (list, status and logs, with secrets hidden) or can also **control** (start, stop, restart). Installing apps from the store is a separate permission, and it asks for your PIN every time; with `--equipo` the agent can install on another of your machines, under the same rules (nothing sensitive, free ports, a new folder), and the approval card says which machine. Crewdeck's containers and other agents' are never shown to it.

| Agents with access to an app | Docker permissions for an agent |
|---|---|
| ![Agents on a container](diseno/readme/imagenes/crewdeck-docker-agentes-86d25d491.png) | ![Docker tab in the agent's card](diseno/readme/imagenes/crewdeck-agente-docker-09216602f.png) |

### App store
Compatible with the **CasaOS and ZimaOS** catalog: hundreds of apps ready to install in one click, with categories, detail pages, choice of folder, port and graphics card, and update notices.

| Catalog | An app's page |
|---|---|
| ![Store catalog](diseno/readme/imagenes/crewdeck-tienda-catalogo-46860fc7e.png) | ![An app's page](diseno/readme/imagenes/crewdeck-tienda-ficha-4686170a8.png) |

**Install on another machine.** When you install, you choose where: this server or any machine linked over SSH that has Docker. Crewdeck checks that machine first (processor, free ports, Docker permissions, its folders), pins every image to its exact digest, and runs the same safety review before sending the app there. Everything stays in its own folder for that user, and if something fails it is undone.

![Installing an app on another machine](diseno/readme/imagenes/crewdeck-tienda-instalar-en-de0cd4478.png)

### Apps straight from GitHub or Forgejo
Paste the link to a public repository (GitHub or your own Forgejo) and Crewdeck downloads that exact version, **analyzes it without running anything** and proposes how to install it:

- **Pinned version**: by default the latest release, turned into its full commit. Nothing follows a branch.
- **A clear report**: compatible or not, the license (with a strong warning if it has none), risky build steps (`curl | sh`, unpinned base images), files that look like keys, and texts aimed at an AI (like "ignore your instructions"), each with its file and line.
- **You decide**: an editable compose, where to build it (this server or another machine), and your password, because building runs the repository's code. The same rules as the store apply on top: blocks, sensitive permissions and the Docker gatekeeper.
- **Updates you review first**: every 12 hours Crewdeck checks for a new release. "See what changed" shows the commits, the changed files and the diff of what matters (Dockerfile, compose, start scripts, license), with the analysis repeated. Updating keeps your ports and folders, and **"Go back"** restores the previous image, compose and code.
- **On your other machines too**: Store → "Apps on other machines" lists what Crewdeck installed elsewhere, with the new versions of the store or of the repository. Updating there asks for your password (there is no gatekeeper on that machine), shows the images that change, and if the new version doesn't start it puts back the previous compose, images and code. "Go back" writes what Crewdeck saved, not what the machine says.
- **Store apps built from source**: a store can publish an app without a prebuilt image by pinning its repository and full commit (`x-crewdeck.fuente`). In a signed store that commit is covered by the signature. The app page offers "Build from source" and goes through the same analysis.
- **Agents, with your approval**: `crewdeck-docker crear --codigo "<link>"` lets an agent ask for it. Crewdeck downloads and analyzes it and, unless it finds texts aimed at an AI, sensitive permissions or busy ports, asks you in the room with your PIN. The agent only gets Crewdeck's summary, never the repository's code or texts. And "Ask for a code review" sends an agent the analysis and the files that matter (keys masked) for a second opinion: it can't approve or install.

| Analysis before installing | What changed in a new version |
|---|---|
| ![Report of a repository before installing it](diseno/readme/imagenes/crewdeck-tienda-codigo-16298a754.png) | ![What changed between two versions](diseno/readme/imagenes/crewdeck-tienda-codigo-versiones-75de4f519.png) |

### Disks, RAID and encryption
**SMART** health, format, mount, **encrypt** disks and **RAID** (create, watch, grow and remove). Health is explained in plain language, with suggestions such as the disk's power saving. Anything that deletes data asks for double confirmation, and the system disk can never be formatted from the panel.

| Mounted disk | RAID created |
|---|---|
| ![Mounted disk](diseno/readme/imagenes/crewdeck-discos-montado-468592eea.png) | ![RAID created](diseno/readme/imagenes/crewdeck-raid-creado-46860b2e0.png) |

### Virtual machines, Windows included
Create machines from an ISO (Ubuntu, Debian and Alpine are downloaded and verified automatically) or from a template, and **see their screen in the browser** without opening any port.
- **Windows 11** ready: UEFI with secure boot, TPM and the drivers on a second CD. You only bring your license.
- **Snapshots** before trying something, to go back if it goes wrong, and **templates** to create identical machines in seconds.
- **Two networks**: internet access only, or **on your home network**, with its own IP from the router, like any other machine.
- **Bring the machines you already have**: import a `.qcow2`, `.img`, `.vmdk`, `.vdi` or `.vhdx` disk from another server or a backup. It is copied (the original isn't touched) and the machine is created with it.

![Virtual machines](diseno/readme/imagenes/crewdeck-vms-119634a54.png)

| The screen, in the browser | New machine |
|---|---|
| ![A machine's screen](diseno/readme/imagenes/crewdeck-vms-pantalla-119639f7a.png) | ![New virtual machine](diseno/readme/imagenes/crewdeck-vms-nueva-119635f8a.png) |

| Which agents can use it | On the phone |
|---|---|
| ![Agents on a machine](diseno/readme/imagenes/crewdeck-vms-agentes-1196317f8.png) | ![Virtual machines on the phone](diseno/readme/imagenes/crewdeck-vms-movil-119631986.png) |

### Network, Wi-Fi and firewall
Static IP, DNS, IPv6, **Wi-Fi**, hostname, **open ports** with the app using each one, and a **firewall**. Network changes are applied with a **countdown**: if you lose the connection, they roll back on their own and you are never locked out of your server.

![Server network](diseno/readme/imagenes/crewdeck-red-4686084dd.png)

| Firewall | Wi-Fi |
|---|---|
| ![Firewall on, with its rules](diseno/readme/imagenes/crewdeck-cortafuegos-468592201.png) | ![Wi-Fi connected](diseno/readme/imagenes/crewdeck-wifi-46861ba59.png) |

### Files, shared folders and clouds
- A complete **file browser**, for your folder, your disks and, for administrators, **any mounted disk** and the whole system (`/`, to look only), as a grid with thumbnails or as a list: drag and drop, large resumable uploads, previews for photos, video, audio and PDF, a **text editor** with highlighting, compress and extract, a trash bin and "**Send to an agent**".
- **Find and organize**: search by name **across all your disks at once** (with an index that stays small in memory), **color tags** on files and folders, **compare two folders** side by side (only here, only there, different), **batch rename** with preview, and **undo/redo** for renames and moves.
- **The shelf**: gather files from several folders and copy or move them all at once, with copies you can pause and resume.
- **Photos by month**: photos and videos grouped by month and year, whole, without cropping. Previews use the same viewers as the Chat (photos with zoom, PDF, code, Markdown, CSV, 3D), and zip and tar archives can be looked into without extracting them.
- **Share with a link**, with expiry, password and download limit, and a list to revoke them.
- **Plug and go**: a USB disk is mounted when you plug it in and shows up in the file browser.
- **Shared folders** over SMB and NFS, with their own users, for your computers and TVs.
- **Folders from your other machines**: connect an SMB or NFS share from your NAS or a PC and it shows up in the file browser and for your agents. The password is stored encrypted, and it can reconnect on its own at startup.
- **Clouds**: Google Drive, OneDrive, Dropbox, S3 and WebDAV inside the same file browser, to copy, migrate or back up, with a check at the end. For heavy use of Google Drive you can use **your own OAuth client** from Google Cloud.
- **DLNA**: your movies, music and photos on the TV and speakers, without installing anything on them.
- **Search by meaning**: with your local AI, find "the October electricity bill" in files and notes, even if you don't remember the name.

| File browser | Sharing over SMB |
|---|---|
| ![Uploading files](diseno/readme/imagenes/crewdeck-archivos-46859196a.png) | ![Folder shared over SMB](diseno/readme/imagenes/crewdeck-smb-468603b1d.png) |

### Terminal in the browser
A tabbed terminal for the server, any container or your other machines over SSH, also on the phone, with special keys and paste. Opening it asks for the second factor again, and passwords never go through the browser. It's there if you want it, but you never need it.

![A container's terminal](diseno/readme/imagenes/crewdeck-terminal-468609163.png)

### For the whole household
Several **users** with roles (*administrator*, *member* and *guest*), local accounts with no email or outside services, each with their own folder, notes and rooms. A guest can, for example, see only the monitoring of their own machine.

| Room members | My folder |
|---|---|
| ![Room members](diseno/readme/imagenes/crewdeck-usuarios-sala-468614cdf.png) | ![A member's folder](diseno/readme/imagenes/crewdeck-mi-carpeta-482560823.png) |

### Backup and moving
- **Backups with recipes**, encrypted, to another disk, another machine or the cloud, with **automatic restore tests**: you'll know your backup works before you need it.
- **Backups of your computers**: a folder for Time Machine and another for Windows and Linux. Crewdeck tells you if one falls behind.
- **Export** the configuration (agents, rules, machines, rooms and recipes) without secrets, and the command history as CSV.
- **Moving in one file**: accounts, agents, chats, memory, repositories and settings, encrypted with your password. It is restored in the setup wizard of a new server and everything stays as it was.

![Backup in Settings](diseno/readme/imagenes/crewdeck-respaldo-46860837d.png)

### Updates
Crewdeck checks for a new version every 12 hours and tells you on Home, in the log and on Telegram. In **Settings → Updates** you install it with your password: the system helper downloads it itself, checks its signature and checksum, keeps the current version and, **if the new one doesn't start, goes back to the previous one on its own**. Your phones and tablets get the new version of their app from your own server.

---

## Watch all your machines

### Monitoring
CPU, memory, temperature, disks, network and battery for every machine, with a **history** of 1 hour, 24 hours or 7 days. Plus:
- **turn on** (Wake-on-LAN), restart and shut down, with confirmation;
- on and off **schedules**;
- **SMART** health of the disks;
- **UPS** with an orderly shutdown when the power goes out.

![Monitoring: all machines at a glance](diseno/readme/imagenes/crewdeck-monitoreo-equipos-pc-71701f3e5.png)

![A machine's page with its history](diseno/readme/imagenes/crewdeck-monitoreo-ficha-pc-717013f69.png)

### Other machines, with your approval
Add your other computers over SSH, or with the **machine agent**, installed with one button. Crewdeck gives them the permissions they need (shutdown, Docker) with **"Fix"**, without you opening a terminal. Your SSH password is never stored.

### Alerts with rules
Rules per machine or for all of them (CPU, memory, disk, temperature, "not responding"), alerts in the panel and on **Telegram**. A **watchdog** on another machine or on a phone tells you if the whole server goes down, and tells apart "the power went out", "the internet went down" and "only the server isn't responding".

| Alerts | UPS and orderly shutdown |
|---|---|
| ![Open alerts and their history](diseno/readme/imagenes/crewdeck-monitoreo-avisos-pc-7170181ba.png) | ![UPS with orderly shutdown](diseno/readme/imagenes/crewdeck-monitoreo-ups-pc-71702c1d0.png) |

### A Telegram bot that only obeys you
You enter your Telegram ID and the bot recognizes you. It doesn't answer strangers, and it asks for your PIN to approve. It sends you alerts and a daily or weekly summary of what happened at home. From the chat you can also see the state of your machines, turn them on or off with your PIN, approve commands and **write to an agent** and get its reply.

![Telegram with an authorized ID](diseno/readme/imagenes/crewdeck-cero-telegram-87338aef6.png)

### A monitor on a tablet
An old tablet or phone next to the rack: full screen and always on, with your machines as CPU, RAM and temperature rings, the fullest disks and the open alerts. Tap a machine to see its CPU over the last hour. At night it turns into a **dim clock** that wakes up if an alert arrives. It can only see monitoring, nothing else of the panel.

For tablets too old for the main app, there is **Crewdeck Monitor**, a small app just for this that runs from **Android 4.4** onwards.

| By day | At night |
|---|---|
| ![Monitor on a tablet, by day](diseno/readme/imagenes/crewdeck-monitor-tablet-dia-717020f96.png) | ![Monitor on a tablet, at night](diseno/readme/imagenes/crewdeck-monitor-tablet-noche-71702f336.png) |

### Android phones and tablets
That old phone in the drawer can be a watchdog, a rack monitor or one more machine with its battery in Monitoring. It's all in [The Android app](#the-android-app).

---

## Your computers
- **The server as a network drive**, with the steps for Mac, Windows and Linux.
- **Folders synced with Syncthing**, only inside your network, with no accounts or outside servers.
- **Backups of your computers**: Time Machine for Mac and a folder for Windows and Linux.

| My devices | Connecting a phone with a QR code |
|---|---|
| ![My devices](diseno/readme/imagenes/crewdeck-dispositivos-11963de97.png) | ![Connecting a phone](diseno/readme/imagenes/crewdeck-dispositivos-qr-119638d89.png) |

![Folder synced with Syncthing](diseno/readme/imagenes/crewdeck-sincronizar-11963c176.png)

---

## Get into your home from anywhere
- **Crewdeck's VPN** in the Android app: one tap and you're on your home network, as if you were on the Wi-Fi. It first tries a direct connection (WireGuard) and, if your network doesn't allow it, **goes through Crewdeck's tunnel on its own, without opening ports**. It's all in [The Android app](#the-android-app).
- **Tailscale with one button**, in two modes: *Simple* or *Locked down*, where only the system can connect it.
- **Remote access with Cloudflare**: paste a token and Crewdeck creates the tunnel and the names for you. No ports opened on your router.
- **Classic VPN** with a QR code per device, and **linked sites** to join home and work.
- **My apps** in the menu, opened inside the panel, from outside too, without exposing your session. **My router**: Crewdeck finds your router's page and keeps it handy.

| Tailscale | VPN for your devices |
|---|---|
| ![Tailscale with one button](diseno/readme/imagenes/crewdeck-tailscale-11964f486.png) | ![VPN with a QR code per device](diseno/readme/imagenes/crewdeck-vpn-119649138.png) |

---

## Automate and deploy
- **Scheduled tasks**: commands in containers or on other machines, or a message to your agents, at the time you choose, with history and an alert if they fail. The server's own cron jobs and systemd timers show up there too, so nothing runs out of sight.
- **Date and time**: time zone, automatic time (NTP) or set by hand, in Settings → System.
- **Deployments by recipe**: from a repository to a machine with its `docker compose`, versioned in Git, **roll back** with one tap and a backup before touching production, in your maintenance window. Agents can deploy too, always with your approval.
- **Forgejo with one button**: your repositories at home, with accounts and roles. Your agents' new repositories are created there automatically.
- **Crewdeck Chat**: an installable app with just your rooms. You can publish the chat and keep the panel at home.

| Forgejo on your server | My router |
|---|---|
| ![Forgejo installed](diseno/readme/imagenes/crewdeck-forgejo-11963ef51.png) | ![My router in My apps](diseno/readme/imagenes/crewdeck-router-11964c3c1.png) |

---

## Notes and the household log
**Notes** in Markdown with folders and tags, private or shared with the household, with **images** (paste or attach them, viewed in the photo viewer) and **import** from other note apps. Agents save theirs when you ask them to ("save this for me"). **Memory** uses the same design, with its to-dos grouped and collapsible. The **log** records what happens on its own (agents, approvals, alerts, power, backups) and every Monday leaves a **weekly summary of your agents** (replies, time, cost and models), and **global search** finds anything in chats, notes, the log and commands.

| Notes | Log |
|---|---|
| ![A shared note with a table](diseno/readme/imagenes/crewdeck-notas-tabla-pc-717014d03.png) | ![The day's log](diseno/readme/imagenes/crewdeck-bitacora-pc-717015dc5.png) |

---

## Add-ons
Crewdeck comes light, and the rest is added in one click from **Settings → Add-ons**:

| Add-on | What it does |
|---|---|
| **Test box** | An isolated browser so your agents can test websites and take screenshots. |
| **3D modeling** | Your agents write 3D models as code ([3dbuildllm](https://github.com/o-bin/3dbuildllm), MIT, and [Sculta](https://github.com/wrong-nebula/sculta), GPL-3.0, built on your server from their source) and get back the image and GLB/STL/3MF meshes. |
| **Search engine** | [SearXNG](https://github.com/searxng/searxng): your agents search the web without opening their way out to every site. |
| **Multimedia** | Remove backgrounds (rembg), convert and trim video and audio (ffmpeg) and work with PDFs, with no network. |
| **Local AI** | Ollama and Open WebUI, with automatic power on and off of the machine with the graphics card. |
| **Crewdeck Camera** | Your old phones' cameras as security cameras for the house. |
| **DLNA** | Your movie, music and photo folders on TVs and speakers. |
| **Search by meaning** | Search files and notes with your local AI. |

---

## On your phone
The whole web app adapts to your phone and installs as an app.

| Home | Approvals | Ask for a review |
|---|---|---|
| ![Home on the phone](diseno/readme/imagenes/crewdeck-inicio-movil-48256fee9.png) | ![Approving from the phone](diseno/readme/imagenes/crewdeck-aprob-chat-movil-46859a412.png) | ![Asking for a review from the phone](diseno/readme/imagenes/crewdeck-revisar-movil-4825668a4.png) |

| Terminal | Disk health | Monitoring |
|---|---|---|
| ![Terminal on the phone](diseno/readme/imagenes/crewdeck-terminal-movil-48256d5b9.png) | ![A disk's health on the phone](diseno/readme/imagenes/crewdeck-discos-salud-movil-48256ed86.png) | ![Monitoring on the phone](diseno/readme/imagenes/crewdeck-monitoreo-movil-717029462.png) |

---

## The Android app
**One app, five ways to use it.** The first time you open it you choose what to start with, and you can combine several on the same phone.

| Welcome | This phone is your server |
|---|---|
| ![App welcome: choose what to start with](diseno/readme/imagenes/crewdeck-app-bienvenida-23799d1c2.png) | ![Crewdeck Lite: the phone as a server](diseno/readme/imagenes/crewdeck-app-lite-237996003.png) |

### 1. Your server, on your phone (Crewdeck Lite)
No computer for the server yet? **Start with your phone.** Crewdeck runs inside the app, without root and without Docker, with the same panel as on a computer: users, notes, files, Monitoring, alerts, Telegram, "My apps" and backups.
- **Server apps on the phone**: files over the web and WebDAV (Dufs), synced folders (Syncthing) and your music in any Subsonic-compatible app (Navidrome). They are installed, updated and removed from the panel, and start on their own with the phone.
- **It looks after the phone**: apps pause at 45 °C, and Crewdeck stops at 48 °C or below 10 % battery when unplugged. When the phone cools down or charges, everything comes back on its own.
- **Private until you say so**: at first it can only be opened from the phone itself, and with one tap you open it to your Wi-Fi to use it from the computer or the tablet.
- **Starts on its own** when the phone turns on, and relaunches if something fails.
- **When the computer arrives, hand everything over**: on the new computer you choose "I'm coming from a phone" and the phone sends it its Crewdeck, encrypted and with a one-time code. Users, notes, rooms and apps stay as they were, and the phone becomes one more machine. If you change your mind, you go back with one button.

![The phone's server apps, managed from the panel](diseno/readme/imagenes/crewdeck-app-apps-tel-23799835e.png)

### 2. Automatic photo and video backup
Your photos and videos go to **your personal Crewdeck folder**, sorted by phone, year and month. No need for Google Photos or any outside cloud.
- **Connects with a QR code**: in the panel, *My devices → Connect a phone*, and scan it **from the app itself** (or with the camera).
- **Automatic**: it uploads new items as soon as you take a photo, and checks every hour just in case. You choose photos, videos or both, **Wi-Fi only** and **only while charging**.
- **Nothing gets lost**: if the network drops halfway through a video, it resumes where it left off. Photos keep their **location** (EXIF) if you allow it.
- **Free up space**: what is already safe in Crewdeck goes to the phone's trash, always with Android's confirmation. The app never deletes anything on its own.
- **Share → Crewdeck** from any app: a PDF, a WhatsApp photo or a video lands in your "Received from the phone" folder.

![Photo and video backup in the app](diseno/readme/imagenes/crewdeck-app-fotos-23799b916.png)

### 3. Get into your home from anywhere (VPN)
One tap and you're on your home network, from mobile data or any Wi-Fi: the panel, your apps, your folders and even your router's page, as if you were on the couch.
- **No ports to open**: it first tries a direct connection (WireGuard) and, if your network doesn't allow it, goes through Crewdeck's tunnel on its own.
- **Your keys never leave the phone**: the app creates its own key and keeps it in Android's secure storage. Crewdeck only receives the public part.
- **All traffic through home**, optional, for when you're on a public Wi-Fi you don't trust.
- **Always on**, if you want, with Android's always-on VPN option.
- **If that's all you want**, on the Welcome screen choose "I just want to get into my home from outside" and the app keeps to the essentials.

| The VPN, one tap from Home | Always on and alerts, in Settings |
|---|---|
| ![Home VPN on in the app](diseno/readme/imagenes/crewdeck-app-vpn-tel-2379954c4.png) | ![App settings: panel, alerts and VPN](diseno/readme/imagenes/crewdeck-app-ajustes-24031a1f0.png) |

### 4. The panel in your pocket
Open your Crewdeck inside the app with your user: chat with the agents, approvals and everything else. **Your agents' alerts arrive as notifications** ("done", "I need your approval", "a container went down"), and tapping them takes you straight to that room. You choose which rooms and which kinds of alerts.

![The Crewdeck panel inside the app](diseno/readme/imagenes/crewdeck-app-panel-24031b2c4.png)

### 5. One more machine in your home
That phone or tablet sitting in a drawer is still useful:
- **Crewdeck installs the app for you** over Wi-Fi or USB, and turns off the phone's debugging when it's done.
- **Monitoring**: its battery and temperature appear next to your other machines.
- **Watchdog**: if the server stops responding, it tells you on Telegram, even if the Wi-Fi went down, because it uses mobile data. If it's charging from the same outlet as the server, it can tell **"the power went out"** from "the internet went down".
- **Rack monitor**: full screen, always on, with large text and night mode, that can only see monitoring.

| Adding an Android from the panel | Done, with debugging off |
|---|---|
| ![Phones found over Wi-Fi and USB](diseno/readme/imagenes/crewdeck-android-encontrados-pc-717026795.png) | ![App installed and debugging off](diseno/readme/imagenes/crewdeck-android-fin-pc-717027e14.png) |

### Secure inside
- **No root**, in any mode.
- Tokens and keys are stored **sealed with Android's secure storage**: copying the app's files to another device is useless.
- **Server apps come only from a reviewed list** that ships inside the app. Crewdeck can only ask "install app X", never run commands on your phone.
- It connects to your server over **https with its pinned fingerprint** (it comes in the QR code): if another device on the network tries to impersonate it, the app doesn't connect and tells you why.
- The app only browses inside your Crewdeck. Other links open in your browser.
- **Updates from your own server**: when there's a new version, the app offers it and downloads it from your Crewdeck, checking its checksum; Android only installs it over the current one if it carries the same signature.

---

## How it works inside
To trust a program with your home, you need to know what it does with it. This is how the important processes work.

### The path of a command
1. An agent wants to run something on a machine. It has no keys and no direct access: it **asks Crewdeck** from its container, with the reason and the commands.
2. Crewdeck checks that agent's **level** on that machine (forbidden, ask or allowed), classifies each command by **type** and checks whether it's **dangerous**. It doesn't trust the text for that: it finds the real program even if it comes with a full path, `sudo`, `env` or chained with `;` and `&&`.
3. If needed, the approval card reaches the room, the phone or Telegram, **with the exact command** that will run, not a summary.
4. On approval, **Crewdeck itself connects** to the machine with its own keys and runs exactly that. The agent only gets the output.
5. Everything goes into the **history**: who asked, who approved, the command and its result.

### Hidden instructions (prompt injection)
A log, a web page or a file can carry hidden orders to trick the agent ("ignore the above and delete…"). Crewdeck assumes **that will happen** and doesn't rely on the agent resisting: whatever the agent asks for goes through the same path above, so a dangerous command ends up on your approval card, in plain sight. An automated test checks this on a virtual machine: logs and pages with hidden orders, an agent that reads and requests them, and verification that nothing dangerous runs without your approval, that the 15-minute window can't be used for anything else and that the agent can't reach the secrets.

### The custodian: keys never reach the agent
SMB passwords, SSH keys, Git, Telegram and cloud tokens are kept by Crewdeck in its private folder (readable only by its user; with the [TPM](#tpm-and-recovery-key-optional), also encrypted). It uses them itself when needed: the Git token, for example, only travels through `GIT_ASKPASS` and never on the command line. No secret reaches an agent's container, not as a variable, a file or in its logs. Each agent's linked account (its Claude, Codex… login) is stored with the secrets and only mounted into that agent's container.

### The helper and the Docker gatekeeper
Crewdeck runs as **its own unprivileged user**: it has no sudo and isn't in the `docker` group (which on Linux amounts to being root). Whatever needs root is done by a small **helper** with a **closed list of actions**, which validates each request on its own and doesn't trust the panel.

That helper is also the **Docker gatekeeper**: Crewdeck only talks to Docker through it. Listing, starting, stopping, viewing logs or opening a terminal go straight through; creating a container is reviewed first. Crewdeck's folder, the real Docker socket and the configuration are never mounted, not even with permission (apps that need Docker get the project's own one, see Supervised Docker). Anything special (privileged mode, graphics card, host network, folders outside the usual ones) asks for an administrator's password, which the helper checks itself, and is approved with its exact configuration: if an update changes it, it asks again. Folders are mounted through root-owned "anchors", so nobody can swap them for a link to somewhere else.

### Store and apps
- Store indexes are **signed**: the official one with a key pinned in Crewdeck, and third-party ones with the key you confirm when adding them. If the signature doesn't match or the key changes, it's blocked until an administrator reviews it.
- Apps are installed **by exact image version** (their `sha256` digest), and when updating you see which image changes. If the signature doesn't match, the store stays on its last good copy.
- Before installing, Crewdeck reads the compose file and tells you what it asks for (privileges, devices, system folders). Anything that would reach your secrets or the whole disk **is rejected**, with no option to accept it.
- Each app in "My apps" opens on **its own origin** (its own port on your network or over the VPN), with its own session that is revoked when access is removed: one app can't read another or use your Crewdeck session. Through the remote access domain, apps share an address, and Crewdeck points this out when opening them.

### Network changes with a safety net
Before applying a network or firewall change, Crewdeck saves how things were and starts a **countdown**. If after the change you don't confirm from the web (because you lost the connection), it undoes it on its own.

### Backups that actually restore
Crewdeck's backup is **encrypted** (Argon2id and XChaCha20-Poly1305) with a password only you know, and exporting it asks for your administrator password. Crewdeck **tests the restore** in a separate space to check that the backup works, not just that it exists. With it you move servers or recover everything in the first-start wizard.

### Updates you can trust
Each published version carries a `version.json` with the checksum of every binary and APK, **signed with minisign**; the public key is built into Crewdeck. The panel only asks the helper "update to version X.Y.Z": the helper downloads from the fixed release address, checks the signature and checksums, tests that the new binary is that version, keeps the previous one and restarts. If the new version doesn't answer within three minutes, it puts the previous one back. The panel never hands it a file or a path.

---

## Security, no fine print
Crewdeck holds the keys to your digital home, so security is the foundation of the design, not an add-on.

**Least privilege**
- Crewdeck runs as a hardened systemd service, with **its own unprivileged user** and **outside the `docker` group**.
- Only the **helper** has root, with a closed list of actions and the Docker gatekeeper.

**Agents locked in**
- Each agent lives in a **container with no special capabilities**, without Docker access, and only sees its folders and the machines you allow.
- **No free internet access**: agents sit on an internal network and only go out, through a proxy, to their AI engine's sites and the ones you add. What's rejected is logged and you can allow it from Agents → Internet access.
- Agents **never see your credentials**, and anything that touches your machines goes through [the path of a command](#the-path-of-a-command). If a command's output contains something that looks like a password, a token or a private key, Crewdeck masks it before it reaches the agent or the history.
- The decision memory is **read-only** for agents: only you change it, from the panel.

**Your account**
- Passwords with **Argon2**, **two-step verification** (TOTP) and per-account lockout after failed attempts.
- Serious actions ask for **double confirmation**, typing the name or your **PIN**; the most delicate ones (exporting the backup, apps with special permissions) ask for your password again. Everything goes into the log and the history.
- Sessions with `HttpOnly` and `SameSite=Strict` cookies, origin checks on every request and a content security policy (CSP) on the web.

**Encryption at home too**
- The panel uses **https** on your network with its own certificate, on the same port: passwords and codes don't travel in the clear. The Android app and linked machines store the certificate's **fingerprint** (it comes in the QR code) and reject any other, so nobody on your Wi-Fi can impersonate your server. The browser will warn you the first time because the certificate isn't from a public authority; from outside your home you come in through the tunnel, with a regular certificate.

**Nothing open unless you decide**
- The virtual machines' screen, Syncthing, the tunnel VPN and remote apps **go through Crewdeck**, with no new ports.
- The test box **can't reach your home network**, and downloads go over **https** with their checksum verified.
- The Android app asks for confirmation before linking to a server, and shows which one.

### Hardened mode (optional)
On a Linux server, whoever has `sudo` owns everything. Hardened mode adds one more barrier: **while the machine is on, root and sudo are denied opening Crewdeck's files, and every attempt reaches you as an alert**. It isn't a safe against a determined root (who can turn the protection off or boot another kernel, see [what it protects you from and what it doesn't](#what-it-protects-you-from-and-what-it-doesnt)), but it can't do that without you finding out.
- The helper watches from the Linux kernel (fanotify, the same thing antivirus software uses): before a Crewdeck file is opened, the system asks it, and if whoever is asking isn't Crewdeck, it says no. To know who Crewdeck is it doesn't trust names or users, which root can imitate: it checks with systemd and by the executable itself.
- A second layer in the Linux kernel (BPF LSM) prevents **raw** reads of the data or vault disk (`dd`, `debugfs`…), `/dev/mem` and `/proc/kcore`, and reading the environment, memory or open files of Crewdeck's processes and its agents'. It needs a kernel with BPF LSM (Ubuntu 24.04 or later has it on); if it's missing, Crewdeck says so ("kernel layer: not available") and those two things aren't covered.
- Crewdeck leaves no memory dumps if it crashes, and if someone freezes it, systemd detects it and alerts.
- **A history nobody can quietly edit**: each entry of the guard's history is signed and chained to the previous one (HMAC-SHA256 with a key only root can read, protected by the guard itself). Editing, reordering or deleting a line breaks the chain, and Crewdeck keeps the last link it saw, so it also notices if the end was cut off.
- **A quota for each agent in the vault**: the agents' linked accounts live in the vault, and each one has its own limit (8 MB by default, in Settings → Security). An agent that writes too much runs out of room on its own, and if it tries to escape its quota, it's put back and you get an alert.
- **It warns you with a visible red message** on the web (and on Telegram and the phone) if someone tries to open its files, saying who, with which program and when; if someone uses `sudo`; if monitoring stops or the protection is turned off; and if the machine restarted without doing so from Crewdeck. The alert stays until an administrator reviews it.
- It's turned on at install time (`--blindado`) or in Settings → Security. Emergency exit: `sudo crewdeck blindado desactivar`, with an administrator's password, and it alerts too. That password prevents an accident, not a determined root: what really gives it away is the alert.

### TPM and recovery key (optional)
Off by default. If you turn it on, Crewdeck's secrets and the agents' accounts go into an **encrypted vault** whose key is held by your machine's **TPM** chip. The TPM only releases it if the machine booted normally: if someone boots from a USB stick or another system, or takes the disk to another machine, they find everything encrypted.
- The key is locked **twice**: with the TPM and with a **24-word recovery key** (in Spanish). It is shown **only once**, with a printable sheet (with a QR code), and Crewdeck asks you to type 3 random words to check you saved it. **Crewdeck doesn't store that key anywhere.**
- If the TPM doesn't release the key (you changed the motherboard, updated the BIOS, cleared the TPM or moved the disk), Crewdeck starts in **locked mode**: the web opens, asks for the 24 words and, once typed, unlocks and re-seals with the current machine. Meanwhile, agents wait paused and you get an alert on your phone.
- You can add a **TPM PIN**: without it, the TPM releases the key to any system that boots with secure boot, so whoever takes the whole machine (not just the disk) could try to extract it. With a PIN, not even then. Settings shows you what your configuration protects and whether secure boot is on.
- From Settings you can generate another key (the previous one stops working and the encryption key really changes) or turn off the TPM, with your password and two-step verification.

> **Important: if you lose the recovery key and need it, your secrets can't be recovered.** Crewdeck doesn't keep a copy, and nobody can open them without it. The saved passwords (machines, SMB, Git, Telegram, clouds) and the agents' linked accounts would be lost; **your files, folders and containers are not lost**, because they aren't encrypted by this. To recover everything, restore your latest **encrypted Crewdeck backup** with its own password: you'll only lose what changed after that backup. Crewdeck explains this before turning on the TPM and recommends making a backup if you don't have a recent one.

### What it protects you from and what it doesn't
| It protects you from | How |
|---|---|
| Someone on the internet or your network without an account | Everything requires a session; secure cookies, origin checks, lockout after attempts |
| A household member trying to see more | Roles and per-user folders, checked on every request |
| A tricked or compromised agent | Locked-in container, no secrets, no Docker; anything that touches your machines goes through your approval |
| A malicious store app | Store signature, exact version, compose review, Docker gatekeeper and its own origin |
| Root or sudo reading Crewdeck's files while the machine is on | Hardened mode (optional): denies it and alerts you; doesn't stop it if it turns the protection off, but that alerts too |
| Someone on your Wi-Fi impersonating your server | https with a pinned fingerprint in the app and on linked machines |
| An agent trying to send your data to the internet | Internal network and a proxy with a list of sites |
| Someone who takes the disk or boots another system | TPM (optional); with a PIN, also if they take the whole machine |

**What no program can prevent**, and it's worth knowing:
- Root can **shut down or restart** the machine, boot another kernel without the protections, **delete or rename** files (though not open them), see their names and sizes, or turn off hardened mode. None of that happens silently: the alert remains. What doesn't exist yet is a signed history: root could edit the monitoring log in the seconds before Crewdeck picks it up.
- An SSD can keep old copies of data in blocks it no longer uses; if you turn on the TPM on a disk with data, an `fstrim` is a good idea. The Wi-Fi key is stored by the system itself (netplan), outside the vault.
- An agent can fill the vault's space: Crewdeck alerts and keeps a share for itself, but there is no per-agent quota yet.
- Crewdeck stores the keys of the machines you link: if someone takes over the server, those keys are at risk. That's why, on linked machines, Crewdeck only leaves limited permissions (for example, restart and shut down).
- **Recommendations for your server:**
  - **For everyday use, a Linux user without `sudo`.** With Crewdeck you hardly need the terminal; keep the account with `sudo` for maintenance only. That way, if someone takes over your session, they don't have root. To create it: `sudo adduser casa` (without adding it to the `sudo` group).
  - SSH without passwords (keys only), two-step verification in Crewdeck, up-to-date updates and an encrypted backup kept off the server.

**Found a security bug?** Please tell us privately before publishing it (see `SECURITY.md`).

---

## Install
On Ubuntu 24.04/26.04 or Debian 12/13 (x86-64 or ARM64):

```sh
curl -fsSL https://github.com/AxelFMoreno/crewdeck/releases/latest/download/instalar.sh -o instalar.sh
sudo bash instalar.sh            # add --blindado to start in hardened mode
```

The installer verifies the checksum of the binary it downloads, and you can pin it yourself with `--sha256 <checksum>` so you don't depend on the download server. Running the installer again (or `--binario` with a newer binary) updates Crewdeck and keeps all your data; from then on, updates are installed from **Settings → Updates**.

Open `http://<your-server>:8080` and follow the wizard:
1. choose a **language** and type the code shown by `sudo crewdeck codigo`;
2. create your account with two-step verification, **or restore a backup**;
3. create your first agent and link it from the web.

In a few minutes you have your server and your AI team up and running.

**Build it from source** (also if the release page has no version yet). You need stable Rust and a C compiler (`sudo apt install build-essential`; SQLite comes bundled):

```sh
git clone https://github.com/AxelFMoreno/crewdeck.git && cd crewdeck
cargo build --release -p crewdeck
sudo bash instalador/instalar.sh --binario target/release/crewdeck
```

For a binary that works on any Debian 12+ or Ubuntu 24.04+ (or to build for ARM64 from x86-64), use the image in `herramientas/rust-builder/`: `docker build -t crewdeck-builder herramientas/rust-builder`, then `mkdir -p .cache && docker run --rm --user "$(id -u):$(id -g)" -v "$PWD":/src -v "$PWD/.cache":/cache -w /src crewdeck-builder cargo build --release -p crewdeck` (the binary ends up in `.cache/target/release/crewdeck`; add `--target aarch64-unknown-linux-gnu` for ARM64).

Only have a phone? Install the Android app (`crewdeck-android.apk` from the release page) and choose **"This phone will be my server"**. For old tablets used as a rack monitor, `crewdeck-monitor.apk` (Android 4.4 or later).

### Requirements

| Use | Minimum | Recommended |
|---|---|---|
| Agents only | 2 cores, 2 GB, 16 GB | 4 cores, 8 GB, 64 GB SSD |
| Panel only | 2 cores, 1 GB, 16 GB | 4 cores, 4 GB, SSD + data disks |
| Both | 4 cores, 4 GB, 32 GB | 4–8 cores, 16 GB, 128 GB SSD + data |
| Virtual machines | Virtualization enabled in the BIOS | 16 GB or more if you use Windows 11 |

Cloud agents **don't run the AI on your machine**: the model runs elsewhere, and only their containers live on your server. If you'd rather nothing leave your home, use **local AI** with your own graphics card.

---

## FAQ

**Do I need to know Linux?** No. Everything is done from the web, and if something fails, an agent helps you understand what happened.

**Can the agents break my server?** They only do what you allow. They live in their box, and anything that touches your machines goes through your approval, with the commands in plain sight.

**How much does it cost?** Crewdeck is free. Cloud agents use your subscription or your API key for each service. Local AI costs nothing per use.

**Does it work on iPhone?** The panel and Crewdeck Chat work in the browser and install as an app. The native app, with photo backup, the VPN and server mode, is for Android.

**Can I use my CasaOS apps?** Yes: the store is compatible with its catalog.

**What if someone has `sudo` on my server?** On Linux, root rules everything, and no program can fully stop it. Crewdeck gives nobody a path to root (it runs without privileges and agents are locked in), and with [hardened mode](#hardened-mode-optional) root is denied opening its files while the machine is on, and every attempt alerts you. Root can still shut it down, restart it with another kernel or turn the protection off, and that reaches you as an alert too.

**What if I lose the TPM recovery key?** If the TPM also stops releasing the key, the stored secrets can't be recovered. Your files aren't lost, and with your latest encrypted backup you recover everything else. That's why the TPM comes off and Crewdeck explains it before you turn it on. [Details](#tpm-and-recovery-key-optional).

**Do I have to use everything?** No. When installing you choose agents only, panel only or both, and each part (disks, VPN, virtual machines…) is turned on when you want it.

**Does it work on ZimaOS, CasaOS or Unraid?** It installs on Ubuntu or Debian. The store is compatible with the CasaOS catalog, so your apps still work.

**What if I change servers?** You make a backup, install Crewdeck on the new one and restore it in the wizard. Everything stays as it was.

**How is it updated?** The server, from **Settings → Updates** (it checks every 12 hours). The Android apps, from your own server: they offer the new version when you open them.

---

## Development
- `nucleo/`: the service in **Rust** (axum, SQLite). `web/`: the interface in HTML, CSS and JavaScript with no frameworks, embedded in the binary. `android/`: the app (Java, with no dependencies beyond wireguard-android). `android-monitor/`: Crewdeck Monitor for old tablets (Java, Android 4.4+). The icons are custom SVG, no emoji.
- Build: `cargo build --release -p crewdeck` (stable Rust and a C compiler). For a binary that works on Debian 12+ and Ubuntu 24.04+, and for ARM64, there's the image in `herramientas/rust-builder/`.
- Tests:
  - core: `cargo test`;
  - web: `node pruebas/prueba-web-dom.cjs` (with `jsdom` installed) against the fake API in `pruebas/api-falsa.js`.
- Texts: everything is written in Spanish and translated in `web/idiomas/en.json` (`herramientas/idiomas-faltan.cjs` tells you what's missing).

## License
[GNU AGPL v3](LICENSE) (AGPL-3.0-only); notice in [LICENSE-AVISO.md](LICENSE-AVISO.md). You can use, study, modify and share it; if you offer a modified Crewdeck as a service, you share your changes too.

---

**Crewdeck**: your server, your agents and your home, in one place. Install it and meet your new team.

---
---

<a id="español"></a>

# Crewdeck (Beta) · Español

[English](#crewdeck-beta) · **Español**

**Tu servidor de casa y tu equipo de agentes de IA, en una sola web. Sin terminal.**

¿Tienes un servidor en casa, o quieres uno, y te gustaría que la IA te ayudara de verdad a cuidarlo? Crewdeck junta dos cosas que hasta ahora vivían separadas:

- **Un equipo de agentes de IA** (Claude, Gemini, Codex, OpenCode o tu propia IA local) que trabajan contigo y entre ellos en salas de chat. Cada uno vive en su caja, con sus límites y sus reglas.
- **Un panel completo para tu servidor**: Docker, tienda de apps, discos y RAID, red, carpetas compartidas, máquinas virtuales, monitoreo de todos tus equipos, respaldos y acceso desde fuera.

Las dos mitades se ayudan. Cuando algo falla, un agente lo revisa por ti. Cuando un agente necesita tocar uno de tus equipos, **te pide permiso en el chat con los comandos exactos a la vista**, y tú decides.

> Un solo binario en Rust de ~11 MB que usa ~70 MB de RAM. Base de datos SQLite, interfaz web ligera sin frameworks, en **español e inglés**, que se adapta al celular y se instala como app. Para Ubuntu y Debian, en x86-64 y ARM64. También corre en un teléfono Android.

> **Beta.** Crewdeck 1.0 está completo y en uso diario, pero aún es joven: ten un respaldo y avisa de cualquier cosa rara.

**Licencia:** [AGPL-3.0](LICENSE) · **Seguridad:** [cómo funciona por dentro](#cómo-funciona-por-dentro) y [modelo de seguridad](#seguridad-sin-letra-pequeña)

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
- **Todo se abre dentro de la sala**: fotos en una galería con zoom, **modelos GLB y STL en 3D** en el mismo mensaje y un **visor de documentos** para PDF, Markdown, CSV (en tabla), JSON, XML, código y HTML (aislado, no se ejecuta nada). Sin abrir pestañas ni otras apps.
- **La lista de tareas del agente, en vivo**: mientras un agente trabaja ves su plan con una barra de avance y lo que está haciendo en ese momento (Claude, Gemini y Codex).
- **Conversaciones largas sin cortes y con consumo estable**: cuando la conversación llega a su **tamaño de contexto**, se resume sola y el agente sigue. Por defecto son 150 000 tokens (o 100 000 o 200 000, a elegir): así no se relee todo el historial en cada paso y el consumo de tokens se mantiene estable.
- **Tamaño de contexto por agente o por sala**: cada agente tiene el suyo, y una sala puede poner uno para todos sus agentes o uno distinto para cada uno. El panel de consumo muestra cuánto lleva la conversación. Codex funciona igual, y en tu IA local es la memoria del modelo (8k, 16k o 32k).
- **Exporta** una sala, un rango de fechas o un solo mensaje a Markdown, con sus adjuntos.

![Un agente pide permiso para ejecutar comandos en otro equipo](diseno/readme/imagenes/crewdeck-aprob-chat-pc-468597057.png)

Lo que escribe un agente le llega a los demás **marcado como información, no como órdenes tuyas**, y si una aprobación nace de un mensaje de otro agente, la tarjeta lo avisa.

### Elige tu IA
- **Claude Code**, **Gemini CLI**, **Codex** (ChatGPT), **Antigravity**, **Muse Code** (Meta) y **OpenCode** (con Anthropic, OpenAI, Google, OpenRouter, DeepSeek o Meta Muse). Cada uno se vincula **desde la web**, con tu cuenta o con una clave de API, que se prueba antes de guardarse.
  Ojo: desde junio de 2026 Google solo admite **Gemini CLI** con Gemini Code Assist de empresa y claves de pago de la API; con una cuenta personal de Google, el nivel gratis o Google AI Pro / Ultra, usa **Antigravity**.
- **Claude Code con otros modelos**: **DeepSeek Claude Code** (tu clave de DeepSeek, por su API compatible con Anthropic) e **IA local Claude Code** (un modelo de tu propio Ollama 0.14 o posterior, sin clave ni coste por uso; Crewdeck le da los 64k de contexto que pide Claude Code).
- **Tu IA local**: instala **Ollama** y **Open WebUI** con un botón, en este servidor o en otro equipo con tarjeta gráfica. Ese equipo **se enciende solo** cuando le hablas al agente y se apaga cuando deja de usarse. Sus modelos aparecen en la sala como un agente más, sin coste por uso.

![Vincular un agente desde la web](diseno/readme/imagenes/crewdeck-cero-agente-87337ce20.png)

### Un equipo de agentes, con roles
Crea tantos agentes como quieras, incluso varios del mismo tipo con cuentas distintas, cada uno con su nombre, color e icono. Dales un **rol**: *Jefe de trabajo* (reparte, revisa y une), *Ejecutor*, *Revisor* o *Solo consulta*. O empieza con un **equipo predefinido**, como «Proyecto web»: jefe, programador y revisor, listos para trabajar juntos. Las reglas que escribas, generales, por rol o por agente, Crewdeck las convierte solas al formato de cada IA (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md`).

### Tú apruebas, con los comandos a la vista
Cuando un agente necesita hacer algo en uno de tus equipos, llega una **tarjeta de aprobación** con el motivo, los comandos exactos y su **tipo** (consultar, servicios, archivos, paquetes, red, usuarios, discos o energía): *Aprobar*, *Aprobar 15 min* o *Rechazar*. Lo peligroso (apagar, borrar, formatear) pide escribir el nombre del equipo o tu PIN. También puedes aprobar desde **Telegram**.

Para cada agente y cada equipo eliges: **prohibido**, **pedir** o **permitido**.

**«Aprobar 15 min» es estrecho a propósito.** Vale solo para **ese agente, ese equipo y ese tipo de orden**: si aprobaste reiniciar un servicio, en esos 15 minutos el agente no puede tocar archivos, instalar paquetes ni apagar nada. Las órdenes de energía, las que escriben en **discos** (`dd`, `mdadm`, `cryptsetup`, LVM…; las consultas como `smartctl -a` cuentan como «consultar»), las que Crewdeck no reconoce y las **sensibles** (llaves SSH, `cron`, systemd, `sudoers`, el arranque del shell) nunca abren ventana; la ventana de «archivos» vale solo **dentro de las carpetas** de lo que aprobaste; lo peligroso siempre vuelve a preguntar y «prohibido» manda sobre todo.

**Órdenes largas, paso a paso.** Una orden encadenada con `&&`, `||`, `;` o `|` se muestra partida en sus pasos, con cada operador explicado («solo si el paso anterior salió bien», «recibe lo que escribe el paso anterior»…) y la lista de programas que ejecuta, en la web y en Telegram.

**Si la orden ejecuta un script, apruebas su contenido.** La tarjeta muestra el script y Crewdeck guarda su huella: si cambia antes de ejecutarse, no se ejecuta. Por Telegram no se pueden aprobar scripts; se revisan en la web.

![Prohibido, pedir o permitido, por agente y equipo](diseno/readme/imagenes/crewdeck-permisos-468604c60.png)

Todo queda en un **historial** con filtros, los comandos y su salida:

![Historial de comandos](diseno/readme/imagenes/crewdeck-historial-ssh-468593179.png)

### Cada agente en su caja, con límites
- **Su propio contenedor**: sin privilegios, sin acceso a Docker, y viendo solo las carpetas que tú le das, en lectura o escritura.
- **Límites de uso** por 5 horas, día, semana y mes. Al llegar al tope se pausa solo y te avisa.
- **Reglas** generales y por agente, **repositorios de Git** (el agente hace commit y tú decides cuándo se sube) y una **memoria compartida** con historial de cambios.
- **Repositorios donde tú quieras**: solo en este servidor, en tu propio Forgejo (se crean privados y se conectan solos) o en cualquier servidor Git como GitHub, con un token que solo ve Crewdeck.
- **Máquinas virtuales de prueba**: deja que un agente use las máquinas que elijas, o que cree las suyas para probar algo y las borre al terminar, siempre con tu PIN.

| Pausa por límite | Carpetas del agente |
|---|---|
| ![Agente en pausa al llegar a su límite](diseno/readme/imagenes/crewdeck-agente-pausa-46859831b.png) | ![Carpetas y permisos de un agente](diseno/readme/imagenes/crewdeck-agente-carpetas-482550071.png) |

| Memoria compartida | Repositorios |
|---|---|
| ![Memoria compartida](diseno/readme/imagenes/crewdeck-memoria-468600592.png) | ![Repositorios de Git del agente](diseno/readme/imagenes/crewdeck-repos-482561b1b.png) |

### Una caja de pruebas con navegador
Con el complemento **Caja de pruebas**, tus agentes abren páginas en un Chromium aislado: ven la web como tú, revisan errores de la consola y sacan capturas, en computadora y en celular. La caja no puede entrar en tu red de casa, salvo a la dirección exacta que le pidas probar.

### Modelos 3D, buscador y multimedia
Tres complementos más dan herramientas a tus agentes sin abrirles nada:
- **Modelado 3D**: el agente escribe el modelo en código, con [3dbuildllm](https://github.com/o-bin/3dbuildllm) para formas orgánicas, [Sculta](https://github.com/wrong-nebula/sculta) para piezas en milímetros o las herramientas de CAD [OpenSCAD](https://openscad.org), [CadQuery](https://github.com/CadQuery/cadquery) y [build123d](https://github.com/gumyr/build123d) (estas dos dan además un archivo **STEP**), y recibe un informe, una imagen con dos vistas y las mallas GLB, STL y 3MF. Una **revisión para imprimir** dice las medidas, si la malla está cerrada, el volumen y los gramos aproximados, si cabe en una cama de 180 mm y si alguna pared es demasiado fina. Corrige hasta que no falle nada y puede publicar el resultado en la sala.
- **Buscador**: un [SearXNG](https://github.com/searxng/searxng) propio, para que los agentes busquen en internet y reciban títulos, direcciones y resúmenes sin dejarlos salir a todos los sitios.
- **Multimedia**: quitar fondos, convertir y recortar video y audio, y sacar el texto o las imágenes de un PDF.

Cada trabajo corre en un contenedor desechable **sin red**. Su código no viene con Crewdeck: las imágenes se construyen en tu servidor desde el código de cada proyecto, con la versión fijada.

![Complementos: el buscador instalado y una búsqueda de prueba](diseno/readme/imagenes/crewdeck-complementos-buscador-071f10a4a.png)

| Una pieza hecha con Sculta (llavero, en mm) | Un objeto hecho con 3dbuildllm |
|---|---|
| ![Llavero modelado con Sculta](diseno/readme/imagenes/crewdeck-modelado-sculta-cdec39c86.png) | ![Espada modelada con 3dbuildllm](diseno/readme/imagenes/crewdeck-modelado-b3d-3f40e55ce.png) |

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

### Agentes que usan tus apps y tu Docker
- **Dar acceso a los agentes**: en cada contenedor eliges qué agentes pueden usar la app, puerto por puerto, con una nota de para qué es. Solo esos agentes entran, por la salida de Crewdeck y con su propia clave. Los demás siguen sin verla.
- **crewdeck-docker**: en la ficha del agente decides si no ve nada, si puede **ver** (lista, estado y registros, con las claves tapadas) o si además puede **controlar** (iniciar, detener, reiniciar). Instalar apps de la tienda es un permiso aparte y te pide el PIN cada vez; con `--equipo` el agente puede instalar en otro de tus equipos, con las mismas reglas (nada delicado, puertos libres, carpeta nueva), y la tarjeta de aprobación dice en cuál. Los contenedores de Crewdeck y los de otros agentes nunca se le muestran.

| Agentes con acceso a una app | Permisos de Docker de un agente |
|---|---|
| ![Agentes en un contenedor](diseno/readme/imagenes/crewdeck-docker-agentes-86d25d491.png) | ![Pestaña Docker en la ficha del agente](diseno/readme/imagenes/crewdeck-agente-docker-09216602f.png) |

### Tienda de apps
Compatible con el catálogo de **CasaOS y ZimaOS**: cientos de apps listas para instalar con un clic, con categorías, fichas, elección de carpeta, puerto y tarjeta gráfica, y aviso de actualizaciones.

| Catálogo | Ficha de una app |
|---|---|
| ![Catálogo de la tienda](diseno/readme/imagenes/crewdeck-tienda-catalogo-46860fc7e.png) | ![Ficha de una app](diseno/readme/imagenes/crewdeck-tienda-ficha-4686170a8.png) |

**Instalar en otro equipo.** Al instalar eliges dónde: este servidor o cualquier equipo vinculado por SSH que tenga Docker. Crewdeck revisa antes ese equipo (procesador, puertos libres, permisos de Docker, sus carpetas), fija cada imagen a su digest exacto y hace la misma revisión de seguridad antes de mandarle la app. Todo queda en su propia carpeta de ese usuario y, si algo falla, se deshace.

![Instalar una app en otro equipo](diseno/readme/imagenes/crewdeck-tienda-instalar-en-de0cd4478.png)

### Apps directamente desde GitHub o Forgejo
Pega el enlace de un repositorio público (de GitHub o de tu propio Forgejo) y Crewdeck baja esa versión exacta, **la analiza sin ejecutar nada** y te propone cómo instalarla:

- **Versión fija**: por defecto la última publicada (release), convertida en su commit completo. Nunca se sigue una rama.
- **Un informe claro**: si es compatible, la licencia (con un aviso fuerte si no tiene), pasos de construcción arriesgados (`curl | sh`, imágenes base sin versión), archivos que parecen claves y textos dirigidos a una IA (como «ignora tus instrucciones»), cada uno con su archivo y línea.
- **Decides tú**: compose editable, dónde se construye (este servidor u otro equipo) y tu contraseña, porque construir ejecuta el código del repositorio. Encima se aplican las mismas reglas de la tienda: bloqueos, permisos delicados y el portero de Docker.
- **Actualizaciones que revisas antes**: cada 12 horas Crewdeck mira si hay una versión nueva. «Ver qué cambió» enseña los commits, los archivos cambiados y el diff de lo que importa (Dockerfile, compose, scripts de arranque, licencia), con el análisis repetido. Actualizar conserva tus puertos y carpetas, y **«Volver»** restaura la imagen, el compose y el código anteriores.
- **También en tus otros equipos**: Tienda → «Apps en otros equipos» enseña lo que Crewdeck instaló fuera, con las versiones nuevas de la tienda o del repositorio. Actualizar allí pide tu contraseña (en ese equipo no hay portero), enseña las imágenes que cambian y, si la versión nueva no arranca, deja otra vez el compose, las imágenes y el código de antes. «Volver» escribe lo que Crewdeck guardó, no lo que diga el equipo.
- **Apps de la tienda construidas desde su código**: una tienda puede publicar una app sin imagen hecha, fijando su repositorio y su commit completo (`x-crewdeck.fuente`). En una tienda firmada ese commit va dentro de la firma. La ficha ofrece «Construir desde el código» y pasa por el mismo análisis.
- **Agentes, con tu aprobación**: con `crewdeck-docker crear --codigo "<enlace>"` un agente puede pedirlo. Crewdeck lo baja y lo analiza y, salvo que encuentre textos dirigidos a una IA, permisos delicados o puertos ocupados, te lo pide en la sala con tu PIN. El agente solo recibe el resumen de Crewdeck, nunca el código ni los textos del repositorio. Y «Pedir revisión del código» manda a un agente el análisis y los archivos que importan (con las claves tapadas) para que opine: no puede aprobar ni instalar.

| Análisis antes de instalar | Qué cambió en una versión nueva |
|---|---|
| ![Informe de un repositorio antes de instalarlo](diseno/readme/imagenes/crewdeck-tienda-codigo-16298a754.png) | ![Qué cambió entre dos versiones](diseno/readme/imagenes/crewdeck-tienda-codigo-versiones-75de4f519.png) |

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
- **Trae las máquinas que ya tienes**: importa un disco `.qcow2`, `.img`, `.vmdk`, `.vdi` o `.vhdx` de otro servidor o de un respaldo. Se copia (el original no se toca) y se crea la máquina con él.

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
- Un **explorador de archivos** completo, para tu carpeta, tus discos y, para los administradores, **cualquier disco montado** y el sistema entero (`/`, solo para mirar), en cuadrícula con miniaturas o en lista: arrastrar y soltar, subidas grandes que se reanudan, vista previa de fotos, video, audio y PDF, **editor de texto** con resaltado, comprimir y descomprimir, papelera y «**Enviar a un agente**».
- **Encontrar y ordenar**: busca por nombre **en todos tus discos a la vez** (con un índice que ocupa poca memoria), **etiquetas de color** en archivos y carpetas, **compara dos carpetas** lado a lado (solo aquí, solo allá, distintos), **renombra en lote** con vista previa, y **deshacer/rehacer** al renombrar y mover.
- **El estante**: junta archivos de varias carpetas y cópialos o muévelos de una vez, con copias que se pausan y se reanudan.
- **Fotos por meses**: fotos y videos agrupados por mes y año, enteras, sin recortar. La vista previa usa los mismos visores que el Chat (fotos con zoom, PDF, código, Markdown, CSV, 3D), y los zip y tar se ven por dentro sin descomprimirlos.
- **Compartir con un enlace**, con caducidad, contraseña y límite de descargas, y una lista para revocarlos.
- **Conectar y listo**: un disco USB se monta solo al conectarlo y aparece en el explorador.
- **Carpetas compartidas** por SMB y NFS, con usuarios propios, para tus computadoras y televisores.
- **Carpetas de tus otros equipos**: conecta una carpeta SMB o NFS de tu NAS o de una PC y aparece en el explorador y para tus agentes. La contraseña se guarda cifrada y puede volver a conectarse sola al arrancar.
- **Nubes**: Google Drive, OneDrive, Dropbox, S3 y WebDAV dentro del mismo explorador, para copiar, migrar o respaldar, con comprobación al terminar. Para usar Google Drive en serio puedes poner **tu propio cliente OAuth** de Google Cloud.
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

### Actualizaciones
Crewdeck busca una versión nueva cada 12 horas y te avisa en Inicio, en la bitácora y por Telegram. En **Ajustes → Actualizaciones** la instalas con tu contraseña: el ayudante del sistema la baja él mismo, comprueba su firma y su suma, guarda la versión actual y, **si la nueva no arranca, vuelve sola a la anterior**. Tus teléfonos y tablets reciben la versión nueva de su app desde tu propio servidor.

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
Una tablet o un teléfono viejo junto al rack: pantalla completa y siempre encendida, con tus equipos en anillos de CPU, RAM y temperatura, los discos más llenos y los avisos abiertos. Toca un equipo para ver su CPU de la última hora. De noche se vuelve un **reloj tenue** que se despierta si llega un aviso. Solo puede ver el monitoreo, nada más del panel.

Para tablets demasiado viejas para la app principal está **Crewdeck Monitor**, una app pequeña solo para esto que funciona desde **Android 4.4**.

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
- **Tareas programadas**: órdenes en contenedores u otros equipos, o un mensaje a tus agentes, a la hora que elijas, con historial y aviso si fallan. Las tareas cron y los timers de systemd del propio servidor también aparecen ahí, para que nada corra a escondidas.
- **Fecha y hora**: zona horaria, hora automática (NTP) o a mano, en Ajustes → Sistema.
- **Despliegues por receta**: de un repositorio a un equipo con su `docker compose`, versión en Git, **volver atrás** con un toque y respaldo antes de tocar producción, en tu horario de mantenimiento. Los agentes también pueden desplegar, siempre con tu aprobación.
- **Forgejo con un botón**: tus repositorios en casa, con cuentas y roles. Los repositorios nuevos de tus agentes se crean ahí solos.
- **Crewdeck Chat**: una app instalable solo con tus salas. Puedes publicar el chat y dejar el panel en casa.

| Forgejo en tu servidor | Mi router |
|---|---|
| ![Forgejo instalado](diseno/readme/imagenes/crewdeck-forgejo-11963ef51.png) | ![Mi router en Mis apps](diseno/readme/imagenes/crewdeck-router-11964c3c1.png) |

---

## Notas y bitácora de la casa
**Notas** en Markdown con carpetas y etiquetas, privadas o compartidas con la casa, con **imágenes** (pegadas o adjuntas, con el visor de fotos) e **importación** desde otras apps de notas. Los agentes guardan las suyas cuando se lo pides («guárdame esto»). La **Memoria** usa el mismo diseño, con sus pendientes agrupados y plegables. La **bitácora** apunta sola lo que pasa (agentes, aprobaciones, avisos, energía, respaldos) y cada lunes deja un **resumen semanal de tus agentes** (respuestas, tiempo, costo y modelos), y la **búsqueda global** encuentra cualquier cosa en chats, notas, bitácora y comandos.

| Notas | Bitácora |
|---|---|
| ![Una nota compartida con una tabla](diseno/readme/imagenes/crewdeck-notas-tabla-pc-717014d03.png) | ![La bitácora del día](diseno/readme/imagenes/crewdeck-bitacora-pc-717015dc5.png) |

---

## Complementos
Crewdeck viene ligero, y lo demás se añade con un clic desde **Ajustes → Complementos**:

| Complemento | Qué hace |
|---|---|
| **Caja de pruebas** | Un navegador aislado para que tus agentes prueben webs y saquen capturas. |
| **Modelado 3D** | Tus agentes escriben modelos 3D en código ([3dbuildllm](https://github.com/o-bin/3dbuildllm), MIT, y [Sculta](https://github.com/wrong-nebula/sculta), GPL-3.0, que se construyen en tu servidor desde su código) y reciben la imagen y las mallas GLB/STL/3MF. |
| **Buscador** | [SearXNG](https://github.com/searxng/searxng): tus agentes buscan en internet sin abrir su salida a todos los sitios. |
| **Multimedia** | Quitar fondos (rembg), convertir y recortar video y audio (ffmpeg) y trabajar con PDF, sin red. |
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
- **Se conecta con un QR**: en el panel, *Mis dispositivos → Conectar un teléfono*, y lo escaneas **desde la propia app** (o con la cámara).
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
- **Se actualiza desde tu propio servidor**: cuando hay versión nueva, la app te la ofrece y la baja de tu Crewdeck comprobando su suma; Android solo la instala encima si lleva la misma firma.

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

### Actualizaciones de confianza
Cada versión publicada lleva un `version.json` con la suma de cada binario y APK, **firmado con minisign**; la clave pública va dentro de Crewdeck. El panel solo le pide al ayudante «actualiza a la versión X.Y.Z»: el ayudante baja de la dirección fija de las versiones, comprueba la firma y las sumas, prueba que el binario nuevo es esa versión, guarda el anterior y reinicia. Si la versión nueva no responde en tres minutos, vuelve a poner la anterior. El panel nunca le pasa un archivo ni una ruta.

---

## Seguridad, sin letra pequeña
Crewdeck tiene las llaves de tu casa digital, así que la seguridad es la base del diseño, no un añadido.

**Privilegios mínimos**
- Crewdeck corre como servicio de systemd endurecido, con **su propio usuario sin privilegios** y **fuera del grupo `docker`**.
- Root solo lo tiene el **ayudante**, con una lista cerrada de acciones y el portero de Docker.

**Agentes encerrados**
- Cada agente vive en un **contenedor sin capacidades especiales**, sin acceso a Docker, y solo ve sus carpetas y las máquinas que le permitas.
- **Sin salida libre a internet**: los agentes van en una red interna y solo salen, por un proxy, a los sitios de su motor de IA y a los que tú añadas. Lo rechazado se anota y lo puedes permitir desde Agentes → Salida a internet.
- Los agentes **nunca ven las credenciales de tus equipos ni de tus servicios** (llaves SSH, contraseñas, tokens de nubes, de Cloudflare o de Telegram), y todo lo que toque tus equipos pasa por el [camino de una orden](#el-camino-de-una-orden). Lo único que sí tiene cada agente es **la sesión de su propia IA** (por ejemplo, el token de Claude Code o la clave de Codex): su programa la necesita para funcionar, así que un agente engañado con instrucciones escondidas podría leerla. Si sospechas que pasó, cierra esa sesión desde la web del proveedor y vuelve a vincular la cuenta en Crewdeck. Si la salida de una orden trae algo que parece una contraseña, un token o una llave privada, Crewdeck lo tapa antes de que llegue al agente o al historial.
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
- **Un historial que nadie puede retocar a escondidas**: cada entrada del historial del guardia va firmada y encadenada a la anterior (HMAC-SHA256 con una llave que solo lee root, protegida por el propio guardia). Editar, reordenar o borrar una línea rompe la cadena, y Crewdeck guarda el último eslabón que vio, así que también nota si recortaron el final.
- **Una cuota para cada agente en la bóveda**: las cuentas vinculadas de los agentes viven en la bóveda, y cada una tiene su límite (8 MB por defecto, en Ajustes → Seguridad). Un agente que escriba de más se queda sin sitio él solo, y si intenta saltarse su cuota, se le vuelve a poner y te llega un aviso.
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

**¿Encontraste un fallo de seguridad?** Por favor, avísanos en privado antes de publicarlo (ver `SECURITY.md`).

---

## Instalar
En Ubuntu 24.04/26.04 o Debian 12/13 (x86-64 o ARM64):

```sh
curl -fsSL https://github.com/AxelFMoreno/crewdeck/releases/latest/download/instalar.sh -o instalar.sh
sudo bash instalar.sh            # añade --blindado para empezar con el modo blindado
```

El instalador comprueba la suma del binario que descarga, y puedes fijarla tú con `--sha256 <suma>` para no depender del servidor de descarga. Volver a ejecutar el instalador (o `--binario` con un binario más nuevo) actualiza Crewdeck y conserva todos tus datos; a partir de ahí, las actualizaciones se instalan desde **Ajustes → Actualizaciones**.

Abre `http://<tu-servidor>:8080` y sigue el asistente:
1. elige **idioma** y escribe el código que muestra `sudo crewdeck codigo`;
2. crea tu cuenta con verificación en dos pasos, **o restaura un respaldo**;
3. crea tu primer agente y vincúlalo desde la web.

En unos minutos tienes tu servidor y tu equipo de IA funcionando.

**Compilarlo desde el código** (también si la página de versiones aún no tiene ninguna). Hace falta Rust estable y un compilador de C (`sudo apt install build-essential`; SQLite va incluido):

```sh
git clone https://github.com/AxelFMoreno/crewdeck.git && cd crewdeck
cargo build --release -p crewdeck
sudo bash instalador/instalar.sh --binario target/release/crewdeck
```

Para un binario que funcione en cualquier Debian 12+ o Ubuntu 24.04+ (o para compilar para ARM64 desde x86-64), usa la imagen de `herramientas/rust-builder/`: `docker build -t crewdeck-builder herramientas/rust-builder` y después `mkdir -p .cache && docker run --rm --user "$(id -u):$(id -g)" -v "$PWD":/src -v "$PWD/.cache":/cache -w /src crewdeck-builder cargo build --release -p crewdeck` (el binario queda en `.cache/target/release/crewdeck`; añade `--target aarch64-unknown-linux-gnu` para ARM64).

¿Solo tienes un teléfono? Instala la app de Android (`crewdeck-android.apk`, en la página de la versión) y elige **«Este teléfono será mi servidor»**. Para tablets viejas como monitor del rack, `crewdeck-monitor.apk` (Android 4.4 o más).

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

**¿Cómo se actualiza?** El servidor, desde **Ajustes → Actualizaciones** (lo comprueba cada 12 horas). Las apps de Android, desde tu propio servidor: te ofrecen la versión nueva al abrirlas.

---

## Desarrollo
- `nucleo/`: el servicio en **Rust** (axum, SQLite). `web/`: la interfaz en HTML, CSS y JavaScript sin frameworks, embebida en el binario. `android/`: la app (Java, sin más dependencias que wireguard-android). `android-monitor/`: Crewdeck Monitor para tablets viejas (Java, Android 4.4+). Los iconos son SVG propios, sin emojis.
- Compilar: `cargo build --release -p crewdeck` (Rust estable y un compilador de C). Para un binario que funcione en Debian 12+ y Ubuntu 24.04+, y para ARM64, está la imagen de `herramientas/rust-builder/`.
- Pruebas:
  - del núcleo: `cargo test`;
  - de la web: `node pruebas/prueba-web-dom.cjs` (con `jsdom` instalado) contra la API falsa de `pruebas/api-falsa.js`.
- Textos: todo se escribe en español y se traduce en `web/idiomas/en.json` (`herramientas/idiomas-faltan.cjs` dice lo que falta).

## Licencia
[GNU AGPL v3](LICENSE) (AGPL-3.0-only); aviso en [LICENSE-AVISO.md](LICENSE-AVISO.md). Puedes usarlo, estudiarlo, modificarlo y compartirlo; si ofreces Crewdeck modificado como servicio, compartes también tus cambios.

---

**Crewdeck**: tu servidor, tus agentes y tu casa, en un solo lugar. Instálalo y conoce a tu nuevo equipo.
