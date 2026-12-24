package app.crewdeck;

/**
 * Cuándo se detiene el núcleo de Crewdeck Lite para cuidar el teléfono (PLAN-FASE5, parte 3, «Cuidar el teléfono»).
 * Es el segundo escalón: las apps de servidor se pausan antes (45 °C, `Pausa`), así el panel es lo último en caer.
 * Sin nada de Android, para poder probarla con un reloj y unas medidas inventadas.
 */
final class Cuidado {
    static final int CALOR = 480, VUELTA_CALOR = 430;     // décimas de °C
    static final int BATERIA_BAJA = 10, BATERIA_VUELTA = 20;
    static final long CALOR_MS = 120_000;
    private boolean caliente, sinBateria;
    private long desde = -1;

    /** Motivo para tener el núcleo detenido, o null si puede estar encendido. `nivel` negativo = sin dato. */
    String motivo(long ahora, int decimas, int nivel, boolean enchufado) {
        if (decimas < CALOR) desde = -1;
        else if (desde < 0) desde = ahora;
        if (desde >= 0 && ahora - desde >= CALOR_MS) caliente = true;
        if (decimas <= VUELTA_CALOR) caliente = false;
        if (nivel >= 0 && nivel < BATERIA_BAJA && !enchufado) sinBateria = true;
        if (enchufado || nivel >= BATERIA_VUELTA) sinBateria = false;
        if (caliente) return "El teléfono está a " + decimas / 10 + " °C: Crewdeck vuelve solo al bajar a " + VUELTA_CALOR / 10 + " °C";
        if (sinBateria) return "Queda " + nivel + " % de batería: Crewdeck vuelve al enchufarlo o al llegar al " + BATERIA_VUELTA + " %";
        return null;
    }
}
