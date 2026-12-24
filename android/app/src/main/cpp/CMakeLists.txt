# Motor de apps de servidor (fase 5, Android parte 2): PRoot y su cargador, como programas con nombre de biblioteca
# para que Android los instale en la carpeta de la que sí deja ejecutar. Ver LEEME.md.
cmake_minimum_required(VERSION 3.22)
project(crewdeck_motor C ASM)

set(P ${CMAKE_CURRENT_SOURCE_DIR}/proot)
set(GEN ${CMAKE_CURRENT_BINARY_DIR}/gen)
file(WRITE ${GEN}/build.h.nuevo "#ifndef BUILD_H\n#define BUILD_H\n#undef VERSION\n#define VERSION \"termux-3135229\"\n#define HAVE_PROCESS_VM\n#define HAVE_SECCOMP_FILTER\n#endif\n")
configure_file(${GEN}/build.h.nuevo ${GEN}/build.h COPYONLY)

if(ANDROID_ABI STREQUAL "arm64-v8a")
  set(DIRECCION 0x5400000000)      # LOADER_ADDRESS de proot/arch.h
elseif(ANDROID_ABI STREQUAL "x86_64")
  set(DIRECCION 0x600000000000)
else()
  message(FATAL_ERROR "Arquitectura sin motor: ${ANDROID_ABI}")
endif()

set(DEFS _FILE_OFFSET_BITS=64 _GNU_SOURCE)

# El cargador: sin biblioteca de C y en una dirección fija. Siempre con -O2 (en -O0 no está pensado para funcionar).
add_executable(proot-loader ${P}/loader/loader.c ${P}/loader/assembly.S)
target_compile_definitions(proot-loader PRIVATE ${DEFS})
target_include_directories(proot-loader PRIVATE ${P} ${GEN})
target_compile_options(proot-loader PRIVATE -O2 -fPIC -ffreestanding -fno-stack-protector -U_FORTIFY_SOURCE -fno-function-sections)
target_link_options(proot-loader PRIVATE -static -nostdlib
  -Wl,--build-id=none,-Ttext=${DIRECCION},--rosegment,-z,noexecstack,--no-gc-sections)

file(GLOB_RECURSE FUENTES CONFIGURE_DEPENDS ${P}/*.c)
list(REMOVE_ITEM FUENTES ${P}/loader/loader.c)
if(ANDROID_ABI STREQUAL "arm64-v8a")
  add_custom_command(OUTPUT ${GEN}/loader-info.c
    COMMAND ${CMAKE_COMMAND} -DNM=${CMAKE_NM} -DCARGADOR=$<TARGET_FILE:proot-loader> -DSALIDA=${GEN}/loader-info.c -P ${CMAKE_CURRENT_SOURCE_DIR}/loader-info.cmake
    DEPENDS proot-loader ${CMAKE_CURRENT_SOURCE_DIR}/loader-info.cmake VERBATIM)
  list(APPEND FUENTES ${GEN}/loader-info.c)
endif()

add_executable(proot ${FUENTES} ${CMAKE_CURRENT_SOURCE_DIR}/talloc/talloc.c)
# La ruta del cargador la da siempre la app con PROOT_LOADER; la de 32 bits no se lleva.
target_compile_definitions(proot PRIVATE ${DEFS} PROOT_UNBUNDLE_LOADER=\"/no-existe\")
target_include_directories(proot PRIVATE ${P} ${GEN} ${CMAKE_CURRENT_SOURCE_DIR}/talloc)
# Algún archivo del original usa strcmp, getenv… sin su cabecera, y el clang de ahora ya no lo admite.
target_compile_options(proot PRIVATE -O2 -w "SHELL:-include string.h" "SHELL:-include stdlib.h" "SHELL:-include stdio.h")
target_link_options(proot PRIVATE -Wl,-z,noexecstack)

foreach(t proot proot-loader)
  set_target_properties(${t} PROPERTIES OUTPUT_NAME lib${t}.so RUNTIME_OUTPUT_DIRECTORY ${CMAKE_LIBRARY_OUTPUT_DIRECTORY})
endforeach()
