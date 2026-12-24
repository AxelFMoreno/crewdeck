# Código de terceros del motor de apps

Va compilado dentro del APK (`libproot.so` y `libproot-loader.so`), sin cambios sobre el original:

| Carpeta | Qué es | Versión | Licencia |
|---|---|---|---|
| `proot/` | [PRoot, rama de Termux](https://github.com/termux/proot), carpeta `src/` | `313522956f1b189a231ae26e06b345c323eb8f44` (2026-12-10) | GPL-2.0-or-later (`proot/COPYING`) |
| `talloc/` | [talloc](https://www.samba.org/ftp/talloc/), solo `talloc.c` y `talloc.h` | 2.4.3 | LGPL-3.0-or-later (`talloc/LICENSE`) |

Nuestro: `CMakeLists.txt` (hace lo mismo que el `GNUmakefile` de PRoot), `loader-info.cmake` y `talloc/replace.h`.
Para ponerlo al día: copiar `src/` del original, quitar `GNUmakefile`, `.check_*` y `loader/loader-info.awk`, y comparar la lista de archivos del makefile.
