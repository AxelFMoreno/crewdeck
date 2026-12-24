# Distancia entre _start y pokedata_workaround en el cargador (lo que el makefile de PRoot saca con readelf y awk).
#   cmake -DNM=… -DCARGADOR=… -DSALIDA=… -P loader-info.cmake
execute_process(COMMAND "${NM}" "${CARGADOR}" OUTPUT_VARIABLE simbolos RESULT_VARIABLE r)
if(NOT r EQUAL 0)
  message(FATAL_ERROR "No se pudieron leer los símbolos de ${CARGADOR}")
endif()
foreach(s _start pokedata_workaround)
  if(NOT simbolos MATCHES "([0-9a-fA-F]+) [A-Za-z] ${s}\n")
    message(FATAL_ERROR "Falta el símbolo ${s} en ${CARGADOR}")
  endif()
  set(v_${s} "0x${CMAKE_MATCH_1}")
endforeach()
math(EXPR d "${v_pokedata_workaround} - ${v__start}")
file(WRITE "${SALIDA}" "#include <unistd.h>\nconst ssize_t offset_to_pokedata_workaround = ${d};\n")
