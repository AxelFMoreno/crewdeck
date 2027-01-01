# Bibliotecas copiadas (sin CDN)

| Archivo | Paquete | Versión | Licencia |
|---|---|---|---|
| `xterm.js`, `xterm.css` | `@xterm/xterm` | 6.0.0 | MIT (`LICENSE-xterm`) |
| `addon-fit.js` | `@xterm/addon-fit` | 0.11.0 | MIT (`LICENSE-xterm-addon-fit`) |

Copiados tal cual de los paquetes de npm (`lib/` y `css/`). Se cargan solo al abrir una terminal.
| `novnc/core/`, `novnc/vendor/pako/` | noVNC | 1.6.0 | MPL-2.0 (`novnc/LICENSE.txt`; pako, MIT, `novnc/vendor/pako/LICENSE`) |

noVNC: copiados `core/` y `vendor/pako/` de la versión 1.6.0 (github.com/novnc/noVNC), sin cambios. Se cargan solo al abrir la pantalla de una máquina virtual.
| `model-viewer/model-viewer.min.js` | `@google/model-viewer` | (copia de la Sala) | BSD-3-Clause / Apache-2.0 (`model-viewer/LICENSE-model-viewer.txt`) |
| `pdfjs/pdf.min.mjs`, `pdfjs/pdf.worker.min.mjs`, `pdfjs/fuentes/` | `pdfjs-dist` (legacy/build y standard_fonts) | 4.10.38 | Apache-2.0 (`pdfjs/LICENSE-pdfjs.txt`; fuentes Foxit y Liberation con sus licencias en `fuentes/`) |

model-viewer y pdf.js: visores del chat (modelos 3D y documentos). Se cargan solo al aparecer un modelo o abrir un PDF.
