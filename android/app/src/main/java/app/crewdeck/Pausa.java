package app.crewdeck;

/**
 * Cuándo hay que parar las apps de servidor para cuidar el teléfono. Sin nada de Android, para poder probarla con un
 * reloj y unas medidas inventadas.
 */
final class Pausa {
    static final long CALOR_MS = 120_000;
    private static final int MARGEN = 5;
    private boolean caliente;
    private long desde = -1;

    /** Motivo de la pausa o null. `hayRed` con `porWifi` en falso es estar con datos móviles. */
    String motivo(long ahora, int decimas, int maxima, boolean enchufado, boolean soloEnchufado, boolean hayRed, boolean porWifi, boolean soloWifi) {
        // En décimas: 44,9 °C aún no es llegar a 45.
        if (decimas < maxima * 10) desde = -1;
        else if (desde < 0) desde = ahora;
        if (desde >= 0 && ahora - desde >= CALOR_MS) caliente = true;
        if (decimas <= (maxima - MARGEN) * 10) caliente = false;
        if (caliente) return "El teléfono está a " + decimas / 10 + " °C: vuelve sola al bajar a " + (maxima - MARGEN) + " °C";
        if (soloEnchufado && !enchufado) return "El teléfono no está enchufado";
        // Sin ninguna red no gasta datos ni nadie la alcanza: no hace falta pararla.
        if (soloWifi && hayRed && !porWifi) return "El teléfono está fuera del wifi";
        return null;
    }
}
